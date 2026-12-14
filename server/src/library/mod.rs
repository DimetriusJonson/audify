//! Перенос папки библиотеки (план: `doc/library-folder-plan.md` §6).
//!
//! [`LibraryMoveManager`] ведёт задание в БД (`library_move_jobs`), копирует
//! `media/` и `covers/` во staging-каталог, проверяет копию, атомарно переключает
//! корень через [`AppPaths::switch_library`] и при желании удаляет старые файлы.
//! Отмена возможна до фазы `switching`; после обрыва процесса [`LibraryMoveManager::recover`]
//! восстанавливает однозначное состояние по указателю и staging.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;
use tracing::warn;

use crate::{
    config::{
        self, AppPaths, LibraryMarker, LibraryPointer, LibraryRoot, MARKER_FILE, STAGING_PREFIX,
        generate_library_id, read_pointer, write_marker_atomic, write_pointer_atomic,
    },
    db::DbPool,
    error::AppError,
    models::{LibraryMoveEvent, LibraryMoveJob, LibraryStatus, now_rfc3339},
};

/// Копирование потоковое, буфер 1 МиБ (§6.4).
const COPY_CHUNK: usize = 1024 * 1024;

/// SSE-кадры публикуются не чаще раза в 250 мс.
const PUBLISH_EVERY: Duration = Duration::from_millis(250);

/// Фазы, из которых отмена ещё разрешена (§6.8).
const CANCELABLE: [&str; 4] = ["queued", "preparing", "copying", "verifying"];

const JOB_COLUMNS: &str = "id, from_path, to_path, phase, active, total_files, copied_files, \
     total_bytes, copied_bytes, current_path, delete_source, verify_hashes, error, \
     started_at, finished_at";

fn job_sql(where_clause: &str) -> String {
    format!("SELECT {JOB_COLUMNS} FROM library_move_jobs {where_clause}")
}

/// Staging-каталог задания: `<target>/.audify-staging-<job_id>` (§6.4).
fn staging_dir(target: &Path, job_id: i64) -> PathBuf {
    target.join(format!("{}{job_id}", STAGING_PREFIX))
}

/// Один шаг обхода при «подготовке»: между пачками пишется прогресс,
/// публикуется SSE-кадр и проверяется флаг отмены.
const SCAN_BATCH: usize = 512;

fn remove_dir_best_effort(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Удаление дерева с одним повтором: файл может быть занят антивирусом/индексом.
async fn remove_dir_all_retry(path: &Path) -> bool {
    for attempt in 0..2 {
        if !path.is_dir() {
            return true;
        }
        if std::fs::remove_dir_all(path).is_ok() {
            return true;
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    false
}

fn is_dir_empty(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// События: отдельный поток от `/api/events`, формат `{ kind, job }` (§7.2)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct LibraryMoveEvents {
    tx: broadcast::Sender<LibraryMoveEvent>,
}

impl LibraryMoveEvents {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(64);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LibraryMoveEvent> {
        self.tx.subscribe()
    }

    fn publish(&self, event: LibraryMoveEvent) {
        // Пустой rx — норма; отставший rx просто теряет кадры.
        let _ = self.tx.send(event);
    }
}

impl Default for LibraryMoveEvents {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Менеджер переноса
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct LibraryMoveManager {
    pool: DbPool,
    paths: AppPaths,
    events: LibraryMoveEvents,
    /// Флаги отмены активных заданий (§6.8).
    cancels: Arc<Mutex<std::collections::HashMap<i64, Arc<AtomicBool>>>>,
    /// Защита от двух запусков в одном процессе (второй рубеж — уникальный
    /// индекс в БД).
    running: Arc<AtomicBool>,
}

impl LibraryMoveManager {
    pub fn new(pool: DbPool, paths: AppPaths) -> Self {
        Self {
            pool,
            paths,
            events: LibraryMoveEvents::new(),
            cancels: Arc::new(Mutex::new(std::collections::HashMap::new())),
            running: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn events(&self) -> &LibraryMoveEvents {
        &self.events
    }

    pub async fn active_job(&self) -> Result<Option<LibraryMoveJob>, AppError> {
        active_job(&self.pool).await
    }

    /// §6.3: валидация, создание задания и запуск фонового таска.
    pub async fn start(
        &self,
        target: &str,
        delete_source: bool,
        verify_hashes: bool,
    ) -> Result<LibraryMoveJob, AppError> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(AppError::library("library_busy", "перенос уже выполняется"));
        }

        match self.start_inner(target, delete_source, verify_hashes).await {
            Ok(job) => Ok(job),
            Err(e) => {
                self.running.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    async fn start_inner(
        &self,
        target: &str,
        delete_source: bool,
        verify_hashes: bool,
    ) -> Result<LibraryMoveJob, AppError> {
        // П.1: нет активного импорта, анализа, идентификации или переноса.
        let mut busy: Vec<&str> = Vec::new();
        if crate::repo::imports::active_job(&self.pool).await?.is_some() {
            busy.push("импорт");
        }
        if crate::repo::analysis::active_job(&self.pool).await?.is_some() {
            busy.push("анализ");
        }
        if crate::repo::identification::active_job(&self.pool).await?.is_some() {
            busy.push("идентификация");
        }
        if active_job(&self.pool).await?.is_some() {
            busy.push("перенос библиотеки");
        }
        if !busy.is_empty() {
            return Err(AppError::library(
                "library_busy",
                format!("сначала дождитесь окончания: {}", busy.join(", ")),
            ));
        }

        let current = self.paths.library_root().dir;
        let target_path = validate_target(target, &current, &self.paths.data_dir)?;

        let from = current.display().to_string();
        let to = target_path.display().to_string();
        let job = create_job(&self.pool, &from, &to, delete_source, verify_hashes).await?;

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels.lock().unwrap().insert(job.id, Arc::clone(&cancel));

        let this = self.clone();
        let target_for_task = target_path.clone();
        tokio::spawn(async move {
            this.run_job(job.id, target_for_task, cancel).await;
        });

        Ok(job)
    }

    /// Отмена задания (§6.8): разрешена в `queued/preparing/copying/verifying`.
    pub async fn cancel(&self, id: i64) -> Result<(), AppError> {
        let job = get_job(&self.pool, id).await?;
        if !CANCELABLE.contains(&job.phase.as_str()) {
            return Err(AppError::library(
                "library_busy",
                format!("фаза «{}» уже не отменяется", job.phase),
            ));
        }
        let flag =
            self.cancels.lock().unwrap().get(&id).map(Arc::clone).ok_or_else(|| {
                AppError::not_found(format!("задание переноса {id} не выполняется"))
            })?;
        flag.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Вызывается сервером на старте (§6.8): добить/откатить незавершённое
    /// задание и повторить отложенную очистку.
    pub async fn recover(&self) {
        retry_pending_cleanup(&self.paths).await;

        let Some(job) = active_job(&self.pool).await.unwrap_or(None) else {
            return;
        };
        let to = PathBuf::from(&job.to_path);
        let from = PathBuf::from(&job.from_path);

        let pointer = read_pointer(&self.paths.data_dir).ok().flatten();
        let pointer_points_here = pointer.as_ref().is_some_and(|p| Path::new(&p.library_dir) == to);

        if pointer_points_here {
            // Указатель записан — перенос фактически состоялся: завершить и почистить.
            remove_dir_best_effort(&staging_dir(&to, job.id));
            if job.delete_source {
                cleanup_old_root(&self.paths, &from).await;
            }
            finish_job(&self.pool, job.id, "done", None).await;
            self.publish(job.id).await;
            return;
        }

        // Указатель не записан: откат частичных переименований и чистка staging.
        restore_partial_renames(&job, &to, &self.paths.data_dir);
        remove_dir_best_effort(&staging_dir(&to, job.id));
        finish_job(&self.pool, job.id, "failed", Some("процесс прервался до завершения переноса"))
            .await;
        self.publish(job.id).await;
    }

    // -- выполнение -----------------------------------------------------------

    async fn run_job(self, job_id: i64, target: PathBuf, cancel: Arc<AtomicBool>) {
        let result = self.run_phases(job_id, &target, &cancel).await;

        self.running.store(false, Ordering::SeqCst);
        self.cancels.lock().unwrap().remove(&job_id);

        if let Err(e) = result {
            let canceled = cancel.load(Ordering::SeqCst);
            remove_dir_best_effort(&staging_dir(&target, job_id));
            if canceled {
                // Отмена: staging удалён, старая библиотека цела (§6.8).
                finish_job(&self.pool, job_id, "canceled", Some("отменено")).await;
            } else {
                warn!("перенос {job_id} провалился: {e}");
                finish_job(&self.pool, job_id, "failed", Some(&e.to_string())).await;
            }
        }
        self.publish(job_id).await;
    }

    async fn run_phases(
        &self,
        job_id: i64,
        target: &Path,
        cancel: &AtomicBool,
    ) -> Result<(), AppError> {
        let job = get_job(&self.pool, job_id).await?;
        let from = PathBuf::from(&job.from_path);
        let staging = staging_dir(target, job_id);

        // -- preparing ---------------------------------------------------------
        set_phase(&self.pool, job_id, "preparing").await?;
        self.publish(job_id).await;

        let (files, skipped_symlinks) = self.scan_source_live(job_id, &from, cancel).await?;
        let total_bytes: i64 = files.iter().map(|(_, size)| *size as i64).sum();
        set_totals(&self.pool, job_id, files.len() as i64, total_bytes).await?;

        // П.10: свободного места больше суммы размеров с запасом 5 %.
        let needed = total_bytes.saturating_mul(105) / 100;
        if let Ok(free) = fs2::available_space(target)
            && free < needed as u64
        {
            return Err(AppError::library(
                "not_enough_space",
                format!("на целевом диске {free} байт, нужно минимум {needed}"),
            ));
        }

        std::fs::create_dir_all(staging.join("media"))?;
        std::fs::create_dir_all(staging.join("covers"))?;

        // Отмена могла прийти во время скана; на пустой библиотеке пофайловые
        // проверки ниже не срабатывают, поэтому проверяем явно.
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::library("canceled", "отменено"));
        }

        // -- copying ------------------------------------------------------------
        set_phase(&self.pool, job_id, "copying").await?;
        self.publish(job_id).await;

        let mut copied_files: i64 = 0;
        let mut copied_bytes: i64 = 0;
        let mut last_publish = Instant::now();

        for (rel, size) in &files {
            if cancel.load(Ordering::SeqCst) {
                return Err(AppError::library("canceled", "отменено"));
            }
            let src = from.join(rel);
            let dst = staging.join(rel);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)?;
            }
            copy_file_stream(&src, &dst, cancel).await?;
            copied_files += 1;
            copied_bytes += *size as i64;

            update_progress(
                &self.pool,
                job_id,
                copied_files,
                copied_bytes,
                &rel.display().to_string(),
            )
            .await?;

            if last_publish.elapsed() >= PUBLISH_EVERY {
                last_publish = Instant::now();
                self.publish(job_id).await;
            }
        }
        if skipped_symlinks > 0 {
            tracing::info!("перенос {job_id}: пропущено symlink'ов: {skipped_symlinks}");
        }

        // -- verifying -----------------------------------------------------------
        set_phase(&self.pool, job_id, "verifying").await?;
        self.publish(job_id).await;

        for (rel, size) in &files {
            if cancel.load(Ordering::SeqCst) {
                return Err(AppError::library("canceled", "отменено"));
            }
            let dst = staging.join(rel);
            let dst_len = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
            if dst_len != *size {
                return Err(AppError::library(
                    "io_error",
                    format!("размер копии не совпал: {}", rel.display()),
                ));
            }
            if job.verify_hashes {
                let src_hash = blake3_stream(&from.join(rel)).await?;
                let dst_hash = blake3_stream(&dst).await?;
                if src_hash != dst_hash {
                    return Err(AppError::library(
                        "io_error",
                        format!("хеш не совпал: {}", rel.display()),
                    ));
                }
            }
        }

        // Пп.3–4: пути треков и обложек должны резолвиться в staging.
        let (missing_tracks, missing_covers) = count_missing(&self.pool, &staging).await?;
        if missing_tracks + missing_covers > 0 {
            tracing::info!(
                "перенос {job_id}: в источнике отсутствовало треков: {missing_tracks}, \
                 обложек: {missing_covers}"
            );
        }

        // П.5: маркер с текущим library_id в staging.
        let library_id = self.paths.library_id().unwrap_or_else(generate_library_id);
        write_marker_atomic(&staging, &LibraryMarker::new(library_id.clone()))?;

        // §6.8: отмена возможна до `switching`; на библиотеке без файлов
        // пофайловые проверки не срабатывают, поэтому проверяем ещё раз здесь.
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::library("canceled", "отменено"));
        }

        // -- switching -------------------------------------------------------------
        set_phase(&self.pool, job_id, "switching").await?;
        self.publish(job_id).await;

        // П.1/П.2 (CODE_REVIEW №3): возврат в `data_dir` — существующие
        // media/covers уезжают в `.audify-old-*` (`ensure_default_root` при
        // старте всегда создаёт `data_dir/media`, поэтому П.1 для `data_dir`
        // срабатывать не должен). Для любой другой цели media/covers в ней —
        // гонка, и цель отклоняется.
        let data_dir =
            dunce::canonicalize(&self.paths.data_dir).unwrap_or_else(|_| self.paths.data_dir.clone());
        let back_to_default = target == data_dir
            || dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf()) == data_dir;
        for name in ["media", "covers"] {
            let live = target.join(name);
            if !live.exists() {
                continue;
            }
            if back_to_default {
                let old = target.join(format!(".audify-old-{name}-{job_id}"));
                remove_dir_best_effort(&old);
                std::fs::rename(&live, &old)?;
            } else {
                return Err(AppError::library(
                    "target_not_empty",
                    format!("в целевой папке уже есть {name}"),
                ));
            }
        }

        // П.3: rename на одной ФС атомарен.
        std::fs::rename(staging.join("media"), target.join("media"))?;
        std::fs::rename(staging.join("covers"), target.join("covers"))?;

        // П.4: маркер на месте.
        let marker_dst = target.join(MARKER_FILE);
        if marker_dst.exists() {
            let _ = std::fs::remove_file(&marker_dst);
        }
        std::fs::rename(staging.join(MARKER_FILE), &marker_dst)?;

        // П.5: указатель — только после успешных rename. При ошибке staging не
        // трогаем, старая библиотека остаётся активной, задание падает.
        let pointer = LibraryPointer::new(library_id, target);
        write_pointer_atomic(&self.paths.data_dir, &pointer)?;

        // П.6: все клоны AppPaths сразу видят новый корень.
        self.paths.switch_library(LibraryRoot::new(target.to_path_buf()));
        self.publish(job_id).await;

        // -- cleanup ----------------------------------------------------------------
        set_phase(&self.pool, job_id, "cleanup").await?;
        self.publish(job_id).await;

        remove_dir_best_effort(&staging);
        for name in ["media", "covers"] {
            remove_dir_best_effort(&target.join(format!(".audify-old-{name}-{job_id}")));
        }

        if job.delete_source {
            cleanup_old_root(&self.paths, &from).await;
        }

        finish_job(&self.pool, job_id, "done", None).await;
        Ok(())
    }

    async fn publish(&self, job_id: i64) {
        if let Ok(job) = get_job(&self.pool, job_id).await {
            self.events.publish(LibraryMoveEvent::new(job));
        }
    }

    /// Обход `media/` и `covers/` с живым прогрессом фазы «подготовка» и
    /// поддержкой отмены (§6.4/§8.3). Обход идёт пачками по [`SCAN_BATCH`]
    /// записей: между пачками число найденных файлов пишется в задание
    /// (`total_files`/`total_bytes` — карточка показывает их как «Найдено»),
    /// публикуется SSE-кадр и проверяется флаг отмены — поэтому отмена на
    /// стадии «Подготовка…» срабатывает почти сразу, а карточка не висит
    /// на нуле.
    async fn scan_source_live(
        &self,
        job_id: i64,
        from: &Path,
        cancel: &AtomicBool,
    ) -> Result<(Vec<(PathBuf, u64)>, usize), AppError> {
        let mut files: Vec<(PathBuf, u64)> = Vec::new();
        let mut skipped_symlinks = 0usize;
        let mut scanned_bytes: i64 = 0;
        let mut last_path: Option<String> = None;

        for sub in ["media", "covers"] {
            let Some(walker) = scan_walker(from, sub) else { continue };
            let mut iter = walker.peekable();
            while iter.peek().is_some() {
                for _ in 0..SCAN_BATCH {
                    let entry = match iter.next() {
                        Some(Ok(entry)) => entry,
                        Some(Err(_)) => continue,
                        None => break,
                    };

                    // Symlink'и: не следуем, считаем в отчёте.
                    if entry.file_type().is_symlink() {
                        skipped_symlinks += 1;
                        continue;
                    }
                    if !entry.file_type().is_file() {
                        continue;
                    }

                    let Some((rel, size)) = scan_entry(entry.path(), from) else {
                        continue;
                    };
                    last_path = Some(rel.display().to_string());
                    scanned_bytes += size as i64;
                    files.push((rel, size));
                }

                if cancel.load(Ordering::SeqCst) {
                    return Err(AppError::library("canceled", "отменено"));
                }
                update_scan_progress(
                    &self.pool,
                    job_id,
                    files.len() as i64,
                    scanned_bytes,
                    last_path.as_deref(),
                )
                .await?;
                self.publish(job_id).await;
            }
        }

        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((files, skipped_symlinks))
    }
}

// ---------------------------------------------------------------------------
// Фазы: вспомогательные функции
// ---------------------------------------------------------------------------

/// Обход одного поддерева (`media` или `covers`, §6.4): без следования
/// symlink'ам и без спуска в staging-каталоги прошлых заданий и старые
/// артефакты.
fn scan_walker(
    from: &Path,
    sub: &str,
) -> Option<impl Iterator<Item = walkdir::Result<walkdir::DirEntry>>> {
    let root = from.join(sub);
    if !root.is_dir() {
        return None;
    }
    Some(walkdir::WalkDir::new(&root).follow_links(false).into_iter().filter_entry(|e| {
        // Поддерево staging/старых артефактов не обходим.
        if e.file_type().is_dir() {
            let name = e.file_name().to_string_lossy();
            return !(name.starts_with(STAGING_PREFIX) || name.starts_with(".audify-old-"));
        }
        true
    }))
}

/// Запись обхода: обычный файл с относительным путём и размером. Служебные
/// `.tmp`/`.part` отбрасываются (§6.4). Symlink'и и каталоги отсеивает
/// вызывающий.
fn scan_entry(path: &Path, from: &Path) -> Option<(PathBuf, u64)> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase());
    if let Some(name) = name
        && (name.ends_with(".tmp") || name.ends_with(".part"))
    {
        return None;
    }
    let rel = path.strip_prefix(from).ok()?.to_path_buf();
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Some((rel, size))
}

/// Обход `media/` и `covers/` (§6.4): обычные файлы с относительным путём и
/// размером. Symlink'и пропускаются (в отчёт), служебные `.tmp`/`.part` и
/// staging-каталоги прошлых заданий — тоже.
///
/// Синхронный вариант: рабочий путь —
/// [`LibraryMoveManager::scan_source_live`], который пишет прогресс и
/// проверяет отмену.
#[cfg(test)]
fn scan_source(from: &Path) -> Result<(Vec<(PathBuf, u64)>, usize), AppError> {
    let mut files = Vec::new();
    let mut skipped_symlinks = 0usize;

    for sub in ["media", "covers"] {
        let Some(walker) = scan_walker(from, sub) else { continue };

        for entry in walker {
            let Ok(entry) = entry else { continue };

            // Symlink'и: не следуем, считаем в отчёте.
            if entry.file_type().is_symlink() {
                skipped_symlinks += 1;
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }

            if let Some(file) = scan_entry(entry.path(), from) {
                files.push(file);
            }
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, skipped_symlinks))
}

/// Копирование потоковое, буфер 1 МиБ; проверка флага отмены между чанками;
/// mtime сохраняется через std (ошибка — warning, не fatal) (§6.4).
async fn copy_file_stream(src: &Path, dst: &Path, cancel: &AtomicBool) -> Result<(), AppError> {
    let mut input = tokio::fs::File::open(src).await?;
    let mut output = tokio::fs::File::create(dst).await?;
    let mut buf = vec![0u8; COPY_CHUNK];

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::library("canceled", "отменено"));
        }
        let n = tokio::io::AsyncReadExt::read(&mut input, &mut buf).await?;
        if n == 0 {
            break;
        }
        tokio::io::AsyncWriteExt::write_all(&mut output, &buf[..n]).await?;
    }

    // mtime сохраняется через std (ошибка — warning, не fatal).
    if let Ok(mtime) = std::fs::metadata(src).and_then(|m| m.modified()) {
        let times = std::fs::FileTimes::new().set_modified(mtime);
        let result =
            std::fs::OpenOptions::new().write(true).open(dst).and_then(|f| f.set_times(times));
        if let Err(e) = result {
            tracing::warn!("mtime не сохранён для {}: {e}", dst.display());
        }
    }
    Ok(())
}

async fn blake3_stream(path: &Path) -> Result<String, AppError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; COPY_CHUNK];
    loop {
        let n = tokio::io::AsyncReadExt::read(&mut file, &mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Сколько `tracks.path` и путей обложек не резолвятся в `root` (§6.5 пп.3–4).
async fn count_missing(pool: &DbPool, root: &Path) -> Result<(i64, i64), AppError> {
    let tracks: Vec<(String,)> = sqlx::query_as("SELECT path FROM tracks").fetch_all(pool).await?;
    let missing_tracks = tracks.iter().filter(|(rel,)| !root.join(rel).exists()).count() as i64;

    let covers: Vec<(String,)> = sqlx::query_as(
        "SELECT cover_path FROM albums WHERE cover_path IS NOT NULL AND cover_path != '' \
         UNION ALL \
         SELECT cover_preview_path FROM albums \
         WHERE cover_preview_path IS NOT NULL AND cover_preview_path != '' \
         UNION ALL \
         SELECT image_path FROM artists WHERE image_path IS NOT NULL AND image_path != '' \
         UNION ALL \
         SELECT image_preview_path FROM artists \
         WHERE image_preview_path IS NOT NULL AND image_preview_path != '' \
         UNION ALL \
         SELECT path FROM album_images WHERE path IS NOT NULL AND path != '' \
         UNION ALL \
         SELECT preview_path FROM album_images \
         WHERE preview_path IS NOT NULL AND preview_path != ''",
    )
    .fetch_all(pool)
    .await?;
    let missing_covers = covers.iter().filter(|(rel,)| !root.join(rel).exists()).count() as i64;

    Ok((missing_tracks, missing_covers))
}

/// Удаляет только наши артефакты старого корня (§6.7). Никогда не трогает
/// `data_dir`, БД и посторонние файлы. При неудаче путь уходит в
/// `pending_cleanup` указателя — ретрай при следующем старте.
async fn cleanup_old_root(paths: &AppPaths, old: &Path) {
    let mut failed = false;
    for sub in ["media", "covers"] {
        let dir = old.join(sub);
        if dir.is_dir() && !remove_dir_all_retry(&dir).await {
            failed = true;
        }
    }
    let marker = old.join(MARKER_FILE);
    if marker.exists() {
        let _ = std::fs::remove_file(&marker);
    }

    // Пустая старая папка (и не data_dir) удаляется best effort.
    if old != paths.data_dir.as_path() && is_dir_empty(old) {
        let _ = std::fs::remove_dir(old);
    }

    if failed {
        if let Ok(Some(mut pointer)) = read_pointer(&paths.data_dir) {
            let path = old.display().to_string();
            if !pointer.pending_cleanup.contains(&path) {
                pointer.pending_cleanup.push(path);
                pointer.updated_at = now_rfc3339();
                let _ = write_pointer_atomic(&paths.data_dir, &pointer);
            }
        }
        warn!("старые файлы не удалены: {}", old.display());
    }
}

/// Повторяет очистку путей из `pending_cleanup` указателя (§6.7/§6.8).
async fn retry_pending_cleanup(paths: &AppPaths) {
    let Ok(Some(mut pointer)) = read_pointer(&paths.data_dir) else {
        return;
    };
    if pointer.pending_cleanup.is_empty() {
        return;
    }

    let mut remaining = Vec::new();
    for path in &pointer.pending_cleanup {
        let old = Path::new(path);
        let mut ok = true;
        for sub in ["media", "covers"] {
            let dir = old.join(sub);
            if dir.is_dir() && !remove_dir_all_retry(&dir).await {
                ok = false;
            }
        }
        let marker = old.join(MARKER_FILE);
        if marker.exists() {
            let _ = std::fs::remove_file(&marker);
        }
        if ok && old != paths.data_dir.as_path() && is_dir_empty(old) {
            let _ = std::fs::remove_dir(old);
        }
        if !ok {
            remaining.push(path.clone());
        }
    }

    pointer.pending_cleanup = remaining;
    pointer.updated_at = now_rfc3339();
    let _ = write_pointer_atomic(&paths.data_dir, &pointer);
}

/// Откат частичных переименований после обрыва на фазе `switching` (§6.8):
/// `.audify-old-*` возвращаются на место, копия staging удаляется.
fn restore_partial_renames(job: &LibraryMoveJob, to: &Path, data_dir: &Path) {
    for name in ["media", "covers"] {
        let old = to.join(format!(".audify-old-{name}-{}", job.id));
        let live = to.join(name);
        if old.is_dir() {
            // Оригинал был отодвинут в .audify-old-*: на его место.
            if live.exists() {
                let _ = std::fs::remove_dir_all(&live);
            }
            let _ = std::fs::rename(&old, &live);
        } else if live.is_dir() && to != data_dir {
            // Валидация запрещала существующие media/covers в цели (кроме
            // data_dir), значит это переименованная копия staging; оригинал
            // цел в `from_path`.
            let _ = std::fs::remove_dir_all(&live);
        }
        // else: цель == data_dir, оригинал на месте — не трогаем.
    }
}

// ---------------------------------------------------------------------------
// Валидация цели (§6.3, §7.3)
// ---------------------------------------------------------------------------

/// Абсолютный путь без NUL и `..`, канонизированный через `dunce`.
fn canonical_target(target: &str) -> Result<PathBuf, AppError> {
    if target.trim().is_empty() {
        return Err(AppError::library("target_not_empty", "пустой путь"));
    }
    if target.contains('\0') {
        return Err(AppError::library("target_not_empty", "путь содержит NUL"));
    }
    let path = Path::new(target);
    if !path.is_absolute() {
        return Err(AppError::library("target_not_empty", "нужен абсолютный путь"));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(AppError::library("target_not_empty", "путь не должен содержать `..`"));
    }
    // dunce — чтобы на Windows не получить `\\?\` (§6.3 п.4).
    Ok(dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

fn validate_target(target: &str, current: &Path, data_dir: &Path) -> Result<PathBuf, AppError> {
    let canonical = canonical_target(target)?;
    // CODE_REVIEW №4: `current` тоже канонизируем — сравнение «та же папка»
    // не должно ломаться на симлинках.
    let current = dunce::canonicalize(current).unwrap_or_else(|_| current.to_path_buf());

    // Пп.5–7: не та же папка, не вложена, не media/covers внутри текущей.
    if canonical == current {
        return Err(AppError::library(
            "same_location",
            "эта папка уже используется как библиотека",
        ));
    }
    if canonical.starts_with(&current) || current.starts_with(&canonical) {
        return Err(AppError::library(
            "same_location",
            "папки не должны быть вложены друг в друга",
        ));
    }
    if canonical == current.join("media") || canonical == current.join("covers") {
        return Err(AppError::library(
            "same_location",
            "нельзя выбрать media/ или covers/ как папку библиотеки",
        ));
    }

    // П.3: существует или может быть создан. `create_dir_all` для произвольного
    // пути запрещён (§5.2) — создаём только сам каталог, если родитель на месте.
    if !canonical.exists() {
        let parent_ok = canonical.parent().map(|p| p.is_dir()).unwrap_or(false);
        if !parent_ok {
            return Err(AppError::library("target_not_empty", "родительская папка не существует"));
        }
        std::fs::create_dir(&canonical).map_err(|e| {
            AppError::library("target_not_writable", format!("не удаётся создать папку: {e}"))
        })?;
    } else if !canonical.is_dir() {
        return Err(AppError::library("target_not_empty", "это не папка"));
    }

    // П.8: посторонние файлы отклоняются; скрытые допустимы. Разрешённое
    // исключение — возврат в `data_dir` (там лежат БД, указатель и логи).
    if canonical != data_dir {
        let mut foreign: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&canonical) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                foreign.push(name);
            }
        }
        if !foreign.is_empty() {
            foreign.sort();
            let preview: Vec<_> = foreign.iter().take(5).cloned().collect();
            return Err(AppError::library(
                "target_not_empty",
                format!("в папке есть посторонние файлы: {}", preview.join(", ")),
            ));
        }
    }

    // П.9: запись — пробный файл.
    let probe = canonical.join(format!(".audify-probe-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
        }
        Err(_) => {
            return Err(AppError::library("target_not_writable", "в папку нет прав на запись"));
        }
    }

    Ok(canonical)
}

// ---------------------------------------------------------------------------
// Подключение существующей библиотеки (§6.9)
// ---------------------------------------------------------------------------

/// `POST /api/library/attach`: без копирования. Проверяет маркер и `library_id`,
/// считает отсутствующие файлы; при `force = false` конфликт — ошибка, а не
/// тихая подмена.
pub async fn attach(
    paths: &AppPaths,
    pool: &DbPool,
    target: &str,
    force: bool,
) -> Result<(), AppError> {
    let canonical = canonical_target(target)?;
    if !canonical.is_dir() {
        return Err(AppError::library("target_not_empty", "папка не существует"));
    }

    // CODE_REVIEW №6: attach подменяет корень библиотеки, поэтому запрещён,
    // пока идёт перенос/импорт, и не может указывать на папку, пересекающуюся
    // с текущей библиотекой (те же правила, что у `validate_target`).
    if active_job(pool).await?.is_some() || crate::repo::imports::active_job(pool).await?.is_some()
    {
        return Err(AppError::library(
            "library_busy",
            "сначала дождитесь окончания текущей операции",
        ));
    }
    let current = paths.library_dir();
    let current = dunce::canonicalize(&current).unwrap_or(current);
    if canonical == current || canonical.starts_with(&current) || current.starts_with(&canonical) {
        return Err(AppError::library(
            "same_location",
            "папка пересекается с текущей библиотекой (вложенность)",
        ));
    }
    if canonical == current.join("media") || canonical == current.join("covers") {
        return Err(AppError::library(
            "same_location",
            "нельзя подключить media/ или covers/ как папку библиотеки",
        ));
    }

    // П.1: маркер и library_id.
    let marker = config::read_marker(&canonical)?.ok_or_else(|| {
        AppError::library("marker_mismatch", "в папке нет маркера библиотеки Audify")
    })?;

    if let Some(pointer) = read_pointer(&paths.data_dir).ok().flatten() {
        // П.5: id другой библиотеки — только с подтверждением.
        if pointer.library_id != marker.id && !force {
            return Err(AppError::library(
                "marker_mismatch",
                "это библиотека с другим идентификатором; подтвердите подключение",
            ));
        }
    }

    // Пп.2–4: сколько файлов не резолвится в цели.
    let (missing_tracks, missing_covers) = count_missing(pool, &canonical).await?;
    if !force && missing_tracks + missing_covers > 0 {
        return Err(AppError::library(
            "files_missing",
            format!(
                "часть файлов не найдена (треков: {missing_tracks}, обложек: {missing_covers}); \
                 подтвердите подключение"
            ),
        ));
    }

    // П.6: указатель + подмена корня. `pending_cleanup` старого указателя
    // сохраняем (CODE_REVIEW №6) — отложенная очистка не должна потеряться.
    let mut pointer = LibraryPointer::new(marker.id, &canonical);
    pointer.pending_cleanup =
        read_pointer(&paths.data_dir).ok().flatten().map(|p| p.pending_cleanup).unwrap_or_default();
    write_pointer_atomic(&paths.data_dir, &pointer)?;
    paths.switch_library(LibraryRoot::new(canonical));
    Ok(())
}

// ---------------------------------------------------------------------------
// Статус (§7.1)
// ---------------------------------------------------------------------------

pub async fn build_status(pool: &DbPool, paths: &AppPaths) -> Result<LibraryStatus, AppError> {
    let mut root = paths.library_root();

    // CODE_REVIEW №7: статус перепроверяет корень. Если он помечен
    // недоступным (диск отмонтовали), но снова на месте — `available`
    // становится true без перезапуска приложения.
    if !root.available {
        let expected = read_pointer(&paths.data_dir).ok().flatten().map(|p| p.library_id);
        let fresh = config::validate_library_dir(&root.dir, expected.as_deref());
        if fresh.available {
            paths.switch_library(fresh.clone());
        }
        root = fresh;
    }

    let track_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tracks").fetch_one(pool).await?;

    let (missing_tracks, total_bytes) = if root.available {
        let root_for_size = root.clone();
        let (missing, bytes) = tokio::join!(
            count_missing(pool, &root.dir),
            tokio::task::spawn_blocking(move || dir_size_sync(&root_for_size)),
        );
        (missing.map(|(t, _)| t).unwrap_or(0), bytes.unwrap_or(0))
    } else {
        (0, 0)
    };

    // Свободное место: первый существующий предок корня (диск может быть смонтирован
    // где-то выше, например `/mnt/music` вместо `/mnt/music/Audify`).
    let mut probe = root.dir.as_path();
    let mut free_bytes = 0u64;
    loop {
        if let Ok(free) = fs2::available_space(probe) {
            free_bytes = free;
            break;
        }
        match probe.parent() {
            Some(parent) => probe = parent,
            None => break,
        }
    }

    let pointer = read_pointer(&paths.data_dir).ok().flatten();
    let pending_cleanup = pointer.map(|p| p.pending_cleanup).unwrap_or_default();
    let active_move = active_job(pool).await?;

    let data_dir = dunce::canonicalize(&paths.data_dir).unwrap_or_else(|_| paths.data_dir.clone());
    let current = dunce::canonicalize(&root.dir).unwrap_or_else(|_| root.dir.clone());

    Ok(LibraryStatus {
        current: root.dir.display().to_string(),
        default: paths.data_dir.display().to_string(),
        is_default: current == data_dir,
        available: root.available,
        problem: root.problem.map(|p| p.as_str().to_owned()),
        library_id: paths.library_id(),
        track_count: track_count.0,
        missing_tracks,
        total_bytes,
        free_bytes,
        pending_cleanup,
        active_move,
    })
}

/// Суммарный размер `media/` + `covers/` (без асинхронщины — для spawn_blocking).
fn dir_size_sync(root: &LibraryRoot) -> u64 {
    let mut total = 0u64;
    for dir in [&root.media_dir, &root.covers_dir] {
        if !dir.is_dir() {
            continue;
        }
        for entry in walkdir::WalkDir::new(dir).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                total += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}

// ---------------------------------------------------------------------------
// Репозиторий заданий
// ---------------------------------------------------------------------------

async fn create_job(
    pool: &DbPool,
    from: &str,
    to: &str,
    delete_source: bool,
    verify_hashes: bool,
) -> Result<LibraryMoveJob, AppError> {
    // `last_insert_rowid()`.connection-scoped: INSERT и чтение — в одной транзакции.
    let mut tx = pool.begin().await?;
    if let Err(e) = sqlx::query(
        "INSERT INTO library_move_jobs (from_path, to_path, delete_source, verify_hashes) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(from)
    .bind(to)
    .bind(delete_source)
    .bind(verify_hashes)
    .execute(&mut *tx)
    .await
    {
        let _ = tx.rollback().await;
        // Частичный уникальный индекс: активный перенос уже есть.
        let msg = e.to_string();
        if msg.contains("library_move_jobs_active") {
            return Err(AppError::library("library_busy", "уже выполняется перенос библиотеки"));
        }
        return Err(AppError::Db(e));
    }

    let id: i64 = sqlx::query_scalar("SELECT last_insert_rowid()").fetch_one(&mut *tx).await?;
    tx.commit().await?;

    get_job(pool, id).await
}

/// Статус задания переноса по идентификатору (§7.2).
pub async fn get_job(pool: &DbPool, id: i64) -> Result<LibraryMoveJob, AppError> {
    sqlx::query_as(crate::sqlsafe::safe(job_sql("WHERE id = ?")))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found(format!("задание переноса {id}")))
}

/// Активное задание (`active IS NOT NULL`), если есть.
///
/// `pub(crate)`: менеджеры импорта/анализа/идентификации проверяют занятость
/// переноса перед стартом (CODE_REVIEW №2).
pub(crate) async fn active_job(pool: &DbPool) -> Result<Option<LibraryMoveJob>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(job_sql(
        "WHERE active IS NOT NULL ORDER BY id LIMIT 1",
    )))
    .fetch_optional(pool)
    .await?)
}

async fn set_phase(pool: &DbPool, id: i64, phase: &str) -> Result<(), AppError> {
    sqlx::query("UPDATE library_move_jobs SET phase = ? WHERE id = ?")
        .bind(phase)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

async fn set_totals(
    pool: &DbPool,
    id: i64,
    total_files: i64,
    total_bytes: i64,
) -> Result<(), AppError> {
    sqlx::query("UPDATE library_move_jobs SET total_files = ?, total_bytes = ? WHERE id = ?")
        .bind(total_files)
        .bind(total_bytes)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

async fn update_progress(
    pool: &DbPool,
    id: i64,
    copied_files: i64,
    copied_bytes: i64,
    current_path: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE library_move_jobs SET copied_files = ?, copied_bytes = ?, current_path = ? \
         WHERE id = ?",
    )
    .bind(copied_files)
    .bind(copied_bytes)
    .bind(current_path)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Прогресс фазы «подготовка»: число найденных файлов, их размер и последний
/// обработанный файл. `total_*` заполняются заблаговременно — до начала
/// копирования карточка показывает их как «Найдено», после — это финальные
/// итоги скана.
async fn update_scan_progress(
    pool: &DbPool,
    id: i64,
    scanned_files: i64,
    scanned_bytes: i64,
    current_path: Option<&str>,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE library_move_jobs SET total_files = ?, total_bytes = ?, current_path = ? \
         WHERE id = ?",
    )
    .bind(scanned_files)
    .bind(scanned_bytes)
    .bind(current_path)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Терминальное состояние: `active = NULL` (освобождает уникальный индекс) и
/// `finished_at` заполняется (§6.2).
async fn finish_job(pool: &DbPool, id: i64, phase: &str, error: Option<&str>) {
    let sql = "UPDATE library_move_jobs SET phase = ?, active = NULL, error = ?, finished_at = ? \
               WHERE id = ?";
    let result =
        sqlx::query(sql).bind(phase).bind(error).bind(now_rfc3339()).bind(id).execute(pool).await;
    if let Err(e) = result {
        warn!("не удалось завершить задание переноса {id}: {e}");
    }
}

// ---------------------------------------------------------------------------
// Тесты
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "audify-lib-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rejects_relative_and_dotdot_targets() {
        let base = temp_dir("rel");
        let err = validate_target("relative/path", &base, &base).unwrap_err();
        assert_eq!(err.code(), "target_not_empty");

        let err = validate_target(&format!("{}/../etc", base.display()), &base, &base).unwrap_err();
        assert_eq!(err.code(), "target_not_empty");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn rejects_same_and_nested() {
        let base = temp_dir("nest");
        let data = temp_dir("data");

        let err = validate_target(&base.display().to_string(), &base, &data).unwrap_err();
        assert_eq!(err.code(), "same_location");

        let inner = base.join("sub");
        std::fs::create_dir(&inner).unwrap();
        let err = validate_target(&inner.display().to_string(), &base, &data).unwrap_err();
        assert_eq!(err.code(), "same_location");

        std::fs::remove_dir_all(&base).ok();
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn rejects_foreign_files() {
        let base = temp_dir("foreign");
        let data = temp_dir("data2");
        std::fs::write(base.join("notes.txt"), b"x").unwrap();

        let err = validate_target(&base.display().to_string(), &data, &data).unwrap_err();
        assert_eq!(err.code(), "target_not_empty");

        std::fs::remove_dir_all(&base).ok();
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn hidden_files_are_allowed() {
        let base = temp_dir("hidden");
        let data = temp_dir("data2");
        std::fs::write(base.join(".DS_Store"), "x").unwrap();

        let ok = validate_target(&base.display().to_string(), &data, &data);
        assert!(ok.is_ok(), "{ok:?}");

        std::fs::remove_dir_all(&base).ok();
        std::fs::remove_dir_all(&data).ok();
    }

    #[cfg(unix)]
    #[test]
    fn scan_skips_symlinks_and_service_files() {
        let base = temp_dir("scan");
        std::fs::create_dir_all(base.join("media")).unwrap();
        std::fs::write(base.join("media/a.flac"), b"aaa").unwrap();
        std::fs::write(base.join("media/b.tmp"), b"x").unwrap();
        std::fs::write(base.join("media/c.part"), b"x").unwrap();
        std::os::unix::fs::symlink(base.join("media/a.flac"), base.join("media/link.flac")).ok();

        let (files, skipped) = scan_source(&base).unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].0.ends_with("a.flac"));
        assert_eq!(skipped, 1);

        std::fs::remove_dir_all(&base).ok();
    }
}
