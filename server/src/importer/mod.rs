pub mod cover_preview;
pub mod covers;
pub mod event_bus;
pub mod scan;
pub mod tags;

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use covers::{folder_matches_album, pick_cover};
use event_bus::ImportEvents;
use scan::scan_tree;
use tags::{AudioMeta, read_audio_meta, sanitize_year};
use tracing::{info, warn};

use crate::config::AppPaths;
use crate::db::DbPool;
use crate::error::AppError;
use crate::models::{ImportEvent, ImportJob, now_rfc3339};
use crate::repo;
use crate::sanitize::{sanitize_component, unique_path};

/// Extensions the importer accepts. Exactly the codecs the analysis decoder
/// (symphonia, see `analysis::decode`) can actually process: importing
/// `opus`/`wma` would create tracks that are never analyzed and never explain
/// why (CODE_REVIEW №13).
const AUDIO_EXTS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "aac"];

/// Сколько нумерованных вариантов папки (`Legenda_2`, `Legenda_3`, …) пробует
/// [`ImportManager::dest_path`], прежде чем положить файл в корень `media/`.
const MAX_NUMBERED_DIRS: i32 = 100;

/// One album gallery image: the relative path to the original on disk and its
/// preview (if it could be generated).
type GalleryEntry = (String, Option<String>);

/// Extensions of sidecar images next to the audio files; they may be album artwork.
/// Public: the API layer validates user-picked cover files against the same list.
pub const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "gif", "tiff", "tif"];

const UNKNOWN_ARTIST: &str = "Неизвестный артист";
const SINGLES_ALBUM: &str = "Синглы";

/// Process-wide handle for starting/cancelling imports and subscribing to progress.
///
/// One hub is shared by the server and the importer tasks; cloning is cheap.
#[derive(Clone)]
pub struct ImportManager {
    pool: DbPool,
    paths: AppPaths,
    events: ImportEvents,
    cancels: Arc<Mutex<HashMap<i64, Arc<AtomicBool>>>>,
    analysis: Arc<crate::analysis::AnalysisManager>,
    identification: Arc<crate::identification::IdentificationManager>,
}

impl ImportManager {
    pub fn new(
        pool: DbPool,
        paths: AppPaths,
        analysis: Arc<crate::analysis::AnalysisManager>,
        identification: Arc<crate::identification::IdentificationManager>,
    ) -> Self {
        Self {
            pool,
            paths,
            events: ImportEvents::new(),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            analysis,
            identification,
        }
    }

    pub fn events(&self) -> &ImportEvents {
        &self.events
    }

    /// Starts an import in the background. Returns the freshly created job row.
    ///
    /// A second concurrent import is rejected: the library stays consistent and the
    /// progress UI has a single source of truth.
    pub async fn start(&self, source_path: &str) -> Result<ImportJob, AppError> {
        let source = Path::new(source_path);
        if !source.is_dir() {
            return Err(AppError::invalid(format!("папка не найдена: {}", source.display())));
        }
        // CODE_REVIEW №2: импорт не запускается поверх активного переноса
        // библиотеки — файлы физически переезжают во время копирования.
        if crate::library::active_job(&self.pool).await?.is_some() {
            return Err(AppError::library(
                "library_busy",
                "сначала дождитесь окончания переноса библиотеки",
            ));
        }
        if self.any_active().await? {
            return Err(AppError::invalid("импорт уже выполняется"));
        }

        let job = repo::imports::create_job(&self.pool, source_path).await?;

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels.lock().unwrap_or_else(|e| e.into_inner()).insert(job.id, cancel.clone());

        let manager = self.clone();
        let job_id = job.id;
        let source = source.to_path_buf();
        tokio::spawn(async move {
            manager.run_job(job_id, source, cancel).await;
        });

        Ok(job)
    }

    async fn any_active(&self) -> Result<bool, AppError> {
        Ok(repo::imports::active_job(&self.pool).await?.is_some())
    }

    /// Sets the cancel flag; the running importer picks it up between files.
    pub async fn cancel(&self, job_id: i64) -> Result<(), AppError> {
        // Even before `run_job` starts reading the flag, marking the row lets the UI
        // stop showing progress immediately.
        let job = repo::imports::get_job(&self.pool, job_id).await?;
        if !job.is_active() {
            return Ok(());
        }
        if let Some(flag) = self.cancels.lock().unwrap_or_else(|e| e.into_inner()).get(&job_id) {
            flag.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn clear_cancel(&self, job_id: i64) {
        self.cancels.lock().unwrap_or_else(|e| e.into_inner()).remove(&job_id);
    }

    async fn run_job(&self, job_id: i64, source: PathBuf, cancel: Arc<AtomicBool>) {
        let outcome = self.run_job_inner(job_id, &source, &cancel).await;

        match outcome {
            Ok(()) => {
                let _ = repo::imports::set_status(&self.pool, job_id, "done").await;
                // Newly imported tracks are queued for background analysis;
                // `start` is a no-op when a job is already in flight.
                if let Err(e) = self.analysis.start("import", &[], false).await {
                    warn!("analysis start after import failed: {e}");
                }
                // Plan §9.3: kick identification without waiting for it.
                if let Err(e) = self
                    .identification
                    .start("import", &[], crate::identification::manager::StartOptions::default())
                    .await
                {
                    warn!("identification start after import failed: {e}");
                }
            }
            Err(message) => {
                warn!(job_id, "import failed: {message}");
                let _ = repo::imports::fail_job(&self.pool, job_id, &message).await;
            }
        }
        self.clear_cancel(job_id);
        self.broadcast(job_id).await;
    }

    async fn run_job_inner(
        &self,
        job_id: i64,
        source: &Path,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        repo::imports::mark_running(&self.pool, job_id).await.map_err(|e| e.to_string())?;
        self.broadcast(job_id).await;

        let scan = scan_tree(source, cancel).map_err(|e| e.to_string())?;
        let total = scan.audio.len() as i64;

        let mut processed: i64 = 0;
        let mut imported: i64 = 0;
        let mut skipped: i64 = 0;
        let mut failed: i64 = 0;

        for (index, entry) in scan.audio.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                repo::imports::set_status(&self.pool, job_id, "canceled")
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(());
            }

            let current = entry.path.display().to_string();
            let outcome = self.import_file(&entry.path, source, &scan.images).await;

            match outcome {
                FileOutcome::Imported => imported += 1,
                FileOutcome::Skipped => skipped += 1,
                FileOutcome::Failed(message) => {
                    failed += 1;
                    warn!(%message, file = %current, "import file failed");
                }
            }

            processed += 1;
            repo::imports::update_progress(
                &self.pool, job_id, total, processed, imported, skipped, failed, &current,
            )
            .await
            .map_err(|e| e.to_string())?;

            // One frame per file keeps SSE traffic sane even for 5k-file folders.
            if index % 5 == 0 || index + 1 == total as usize {
                self.broadcast(job_id).await;
            }
        }

        Ok(())
    }

    /// One file end-to-end: hash, tags, copy, DB transaction. A failure on a single
    /// file is counted, never fatal for the job. `root` is the import root the
    /// folder structure is mirrored from.
    async fn import_file(
        &self,
        source: &Path,
        root: &Path,
        images: &HashMap<PathBuf, Vec<PathBuf>>,
    ) -> FileOutcome {
        let file_hash = match tokio::fs::read(source).await {
            Ok(bytes) => {
                let hash = blake3::hash(&bytes).to_hex().to_string();
                match self.duplicate(&hash).await {
                    Ok(true) => return FileOutcome::Skipped,
                    Ok(false) => hash,
                    Err(e) => return FileOutcome::Failed(e.to_string()),
                }
            }
            Err(e) => return FileOutcome::Failed(e.to_string()),
        };

        match self.process_file(source, root, &file_hash, images).await {
            Ok(Some(_)) => {
                info!(file = %source.display(), "track imported");
                FileOutcome::Imported
            }
            Ok(None) => FileOutcome::Skipped,
            Err(e) => FileOutcome::Failed(e.to_string()),
        }
    }

    async fn duplicate(&self, file_hash: &str) -> Result<bool, AppError> {
        let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM tracks WHERE file_hash = ?")
            .bind(file_hash)
            .fetch_optional(&self.pool)
            .await?;
        Ok(existing.is_some())
    }

    async fn process_file(
        &self,
        source: &Path,
        root: &Path,
        file_hash: &str,
        images: &HashMap<PathBuf, Vec<PathBuf>>,
    ) -> Result<Option<i64>, AppError> {
        let bytes = std::fs::read(source)?;
        let meta = read_audio_meta(&bytes)?;

        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase)
            .unwrap_or_else(|| "bin".to_string());

        let artist_name = meta
            .artist
            .as_deref()
            .map(|a| sanitize_component(a, UNKNOWN_ARTIST, 120))
            .unwrap_or_else(|| UNKNOWN_ARTIST.to_string());
        let album_title = meta
            .album
            .as_deref()
            .map(|a| sanitize_component(a, SINGLES_ALBUM, 160))
            .unwrap_or_else(|| SINGLES_ALBUM.to_string());
        let track_title = meta
            .title
            .clone()
            .or_else(|| source.file_stem().and_then(|s| s.to_str()).map(String::from))
            .unwrap_or_else(|| "Без названия".to_string());

        let stem = sanitize_component(&track_title, "Без названия", 120);
        let track_no_prefix = meta.track_no.map(|n| format!("{:02} - ", n)).unwrap_or_default();
        let file_name = format!("{track_no_prefix}{stem}");
        let dest = self.dest_path(source, root, &file_name, &ext);

        std::fs::create_dir_all(dest.parent().ok_or_else(|| {
            AppError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("не удалось определить папку для {}", dest.display()),
            ))
        })?)?;
        if let Err(e) = std::fs::copy(source, &dest) {
            let _ = std::fs::remove_file(&dest);
            return Err(AppError::Io(e));
        }

        // Cover: sidecar images from a relevant folder first, else the embedded
        // picture. Every image of the chosen folder joins the album gallery.
        let folder = self.folder_images(source, &meta, images);
        let (mut cover, gallery) = match folder {
            Some((cover, gallery)) => (Some(cover), gallery),
            None => (None, Vec::new()),
        };
        if cover.is_none() {
            cover = self.write_cover(&meta, file_hash);
        }

        // Обложка трека: встроенная картинка самого файла, отдельным хранилищем
        // `covers/tracks/` (трек переживёт удаление альбома и галереи).
        let track_cover = store_track_cover(&self.paths, &meta);

        // Пути в БД — относительные корня библиотеки (`media/...`, `covers/...`).
        let rel_path = dest
            .strip_prefix(self.paths.library_dir())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| dest.to_string_lossy().to_string());

        let size_bytes = dest.metadata().ok().map(|m| m.len());

        // Plan §5.1: which fields the file lacks (before fallback names kick in).
        let file_stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let missing = meta.missing_fields(file_stem);

        let inserted = self
            .upsert_track(
                &meta,
                file_hash,
                &rel_path,
                size_bytes,
                &artist_name,
                &album_title,
                &track_title,
                cover,
                track_cover,
                &gallery,
                &missing,
            )
            .await?;

        if inserted.is_none() {
            // Lost a race against a parallel import: our copy is an orphan.
            let _ = std::fs::remove_file(&dest);
        }

        Ok(inserted)
    }

    /// Куда лёг файл в библиотеке: путь источника воспроизводится внутри
    /// `media/` вместе с именем корня импорта (`/engima/albom/1.mp3` →
    /// `media/engima/albom/1.mp3`), каждое имя папки санируется. Если папку
    /// под именем источника создать нельзя (она занята, например, файлом с тем
    /// же именем), имени добавляется счётчик: `Legenda_2`, `Legenda_3`, …;
    /// только если не удалось ни один вариант, файл кладётся в корень `media/`.
    fn dest_path(&self, source: &Path, root: &Path, file_name: &str, ext: &str) -> PathBuf {
        let media = self.paths.media_dir();

        // Корень импорта — первая папка в `media/`: зеркалим путь относительно
        // его родителя. У корня ФС родителя нет, у одиночного относительного
        // пути он пуст — в обоих случаях базой остаётся сам корень.
        let base = root.parent().unwrap_or(root);

        let mut rel: Vec<String> = Vec::new();
        if let Some(r) = source.parent().and_then(|dir| dir.strip_prefix(base).ok()) {
            for comp in r.components() {
                // После `strip_prefix` здесь бывают только `Normal`; любые
                // другие компонент (`..`, префикс диска) молча пропускаются.
                if let Component::Normal(name) = comp {
                    rel.push(sanitize_component(&name.to_string_lossy(), "_", 120));
                }
            }
        }
        if rel.is_empty() {
            return unique_path(&media, file_name, ext);
        }

        let mut dir = media.clone();
        for name in &rel {
            dir.push(name);
            if dir.is_dir() || std::fs::create_dir(&dir).is_ok() {
                continue;
            }

            // Компонент не создаётся под этим именем: перебираем нумерованные
            // варианты (`Legenda_2`, …) — существующую папку переиспользуем,
            // новую создаём, и продолжаем цепочку уже под ней.
            let numbered = (2..=MAX_NUMBERED_DIRS).find_map(|n| {
                let mut candidate = dir.clone();
                candidate.pop();
                candidate.push(format!("{name}_{n}"));
                if candidate.is_dir() {
                    return Some(candidate);
                }
                std::fs::create_dir(&candidate).ok().map(|_| candidate)
            });

            match numbered {
                Some(candidate) => dir = candidate,
                // Крайний случай: корень `media/` — файл не теряется.
                None => {
                    dir = media.clone();
                    break;
                }
            }
        }

        unique_path(&dir, file_name, ext)
    }

    /// The album artwork lives in the folder that holds the track's images: the
    /// track's own folder when its name points at the album, otherwise the parent
    /// folder — a multi-disc edition keeps all of its artwork in its root
    /// ("... (2CD)" with CD1/CD2 subfolders), and its name is not checked.
    /// Additionally, images from the folders sitting at the same level as the
    /// audio file itself (`2000 - Himmelfahrt/Covers/Front.jpg` next to
    /// `2000 - Himmelfahrt/01. ….mp3`) join the candidates — the own-folder
    /// images keep priority, `front.*` still wins over everything.
    /// Every image of the combined list is imported into the album gallery;
    /// the picked one (`front.*` → square → first) doubles as the album cover.
    /// Returns the cover path plus the paths of all gallery images.
    fn folder_images(
        &self,
        source: &Path,
        meta: &AudioMeta,
        images: &HashMap<PathBuf, Vec<PathBuf>>,
    ) -> Option<(cover_preview::StoredCover, Vec<GalleryEntry>)> {
        let album = meta.album.as_deref()?;
        let dir = source.parent()?;

        // Картинки папок на одном уровне с аудиофайлом (его подпапок).
        let siblings = sibling_folder_images(dir, images);

        let own = images.get(dir);
        let folder_matches = dir
            .file_name()
            .map(|name| folder_matches_album(&name.to_string_lossy(), album))
            .unwrap_or(false);

        // Своя папка, если её имя указывает на альбом и в ней есть картинки.
        if folder_matches {
            if let Some(own) = own {
                let mut all = own.clone();
                all.extend(siblings);
                return self.store_images(&all);
            }
            if !siblings.is_empty() {
                return self.store_images(&siblings);
            }
        }

        // Иначе — родительская папка (multi-disc) + папки уровня аудиофайла;
        // если и её нет, картинки уровня аудиофайла остаются единственным
        // источником.
        let parent = images.get(dir.parent()?);
        let mut all = parent.cloned().unwrap_or_default();
        all.extend(siblings);
        if all.is_empty() {
            return None;
        }
        self.store_images(&all)
    }

    /// Stores every image of one folder under `covers/albums/` (each with its own
    /// preview) and returns the cover (original + preview) plus the gallery
    /// entries — `(original_rel, preview_rel)` — in scan order.
    fn store_images(
        &self,
        sidecars: &[PathBuf],
    ) -> Option<(cover_preview::StoredCover, Vec<GalleryEntry>)> {
        let cover = pick_cover(sidecars)?;
        let mut stored_cover = None;
        let mut gallery = Vec::with_capacity(sidecars.len());
        for image in sidecars {
            let bytes = match std::fs::read(image) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let name = blake3::hash(&bytes).to_hex().to_string();
            let ext = image.extension().and_then(|e| e.to_str()).map(str::to_lowercase);
            // Every gallery image gets a preview of its own (best effort): the
            // slider serves the small derivative, the lightbox the original.
            let Some(stored) = cover_preview::store_cover_and_preview(
                &self.paths.covers_dir(),
                "albums",
                &name,
                ext.as_deref(),
                &bytes,
            ) else {
                continue;
            };
            let cover_preview::StoredCover { original_rel, preview_rel } = stored;
            if image == &cover {
                stored_cover = Some(cover_preview::StoredCover {
                    original_rel: original_rel.clone(),
                    preview_rel: preview_rel.clone(),
                });
            }
            gallery.push((original_rel, preview_rel));
        }

        Some((stored_cover?, gallery))
    }

    /// Extracts the first embedded picture into `covers/albums/` together with
    /// its preview; returns their paths relative to the data dir.
    fn write_cover(&self, meta: &AudioMeta, file_hash: &str) -> Option<cover_preview::StoredCover> {
        let picture = meta.picture.as_ref()?;
        cover_preview::store_cover_and_preview(
            &self.paths.covers_dir(),
            "albums",
            file_hash,
            picture.mime_ext.as_deref(),
            &picture.data,
        )
    }


    /// artist → album → track → gallery images in one transaction; `None` when the
    /// track already exists, otherwise the new track id (queued for analysis and
    /// identification).
    #[allow(clippy::too_many_arguments)]
    async fn upsert_track(
        &self,
        meta: &AudioMeta,
        file_hash: &str,
        rel_path: &str,
        size_bytes: Option<u64>,
        artist_name: &str,
        album_title: &str,
        track_title: &str,
        cover: Option<cover_preview::StoredCover>,
        track_cover: Option<cover_preview::StoredCover>,
        gallery: &[GalleryEntry],
        missing: &[crate::identification::merge::MissingField],
    ) -> Result<Option<i64>, AppError> {
        let mut tx = self.pool.begin().await?;

        let artist_id: i64 = {
            let row = sqlx::query(
                "INSERT INTO artists (name, genre, created_at) VALUES (?, ?, ?) \
                 ON CONFLICT(name) DO UPDATE SET name = excluded.name \
                 RETURNING id",
            )
            .bind(artist_name)
            .bind(meta.genre.as_deref())
            .bind(now_rfc3339())
            .fetch_one(&mut *tx)
            .await?;
            sqlx::Row::try_get(&row, "id")?
        };

        let year = sanitize_year(meta.year);
        let album_id: i64 = {
            let row = sqlx::query(
                "INSERT INTO albums (artist_id, title, year, genre, cover_path, cover_preview_path, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(artist_id, title) DO UPDATE SET \
                   year = COALESCE(albums.year, excluded.year), \
                   genre = COALESCE(albums.genre, excluded.genre), \
                   cover_path = COALESCE(albums.cover_path, excluded.cover_path), \
                   cover_preview_path = COALESCE(albums.cover_preview_path, excluded.cover_preview_path) \
                 RETURNING id",
            )
            .bind(artist_id)
            .bind(album_title)
            .bind(year)
            .bind(meta.genre.as_deref())
            .bind(cover.as_ref().map(|c| c.original_rel.as_str()))
            .bind(cover.as_ref().and_then(|c| c.preview_rel.as_deref()))
            .bind(now_rfc3339())
            .fetch_one(&mut *tx)
            .await?;
            sqlx::Row::try_get(&row, "id")?
        };

        // Обложка артиста из первого альбома: при импорте артисты создаются без
        // изображения; если у артиста его ещё нет, обложка этого альбома
        // копируется ему (существующая обложка никогда не затирается).
        self.adopt_album_cover(&mut tx, artist_id, album_id).await?;

        let codec = meta.codec.clone();
        let bitrate = meta.bitrate.map(|b| b as i32);
        let sample_rate = meta.sample_rate.map(|s| s as i32);
        let channels = meta.channels.map(|c| c as i32);
        let track_no = meta.track_no.map(|t| t as i32);
        let disc_no = meta.disc_no.map(|d| d as i32);

        let row = sqlx::query(
            "INSERT INTO tracks (album_id, artist_id, title, track_no, disc_no, duration_ms, \
             path, file_hash, size_bytes, codec, bitrate, sample_rate, channels, \
             cover_path, cover_preview_path, added_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(file_hash) DO NOTHING \
             RETURNING id",
        )
        .bind(album_id)
        .bind(artist_id)
        .bind(track_title)
        .bind(track_no)
        .bind(disc_no)
        .bind(meta.duration_ms.max(0))
        .bind(rel_path)
        .bind(file_hash)
        .bind(size_bytes.map(|s| s as i64))
        .bind(codec)
        .bind(bitrate)
        .bind(sample_rate)
        .bind(channels)
        .bind(track_cover.as_ref().map(|c| c.original_rel.as_str()))
        .bind(track_cover.as_ref().and_then(|c| c.preview_rel.as_deref()))
        .bind(now_rfc3339())
        .fetch_optional(&mut *tx)
        .await?;

        let Some(track_id) = row.map(|r| sqlx::Row::try_get::<i64, _>(&r, "id")).transpose()?
        else {
            tx.rollback().await?;
            return Ok(None);
        };

        // Queue the track for background analysis in the same transaction.
        sqlx::query(
            "INSERT INTO track_analysis (track_id, status, version) VALUES (?, 'pending', 0)",
        )
        .bind(track_id)
        .execute(&mut *tx)
        .await?;

        // Plan §9.3: queue for identification with the detected missing fields.
        sqlx::query(
            "INSERT INTO track_identification (track_id, status, version, missing_fields) \
             VALUES (?, 'pending', 0, ?)",
        )
        .bind(track_id)
        .bind(crate::identification::merge::missing_to_json(missing))
        .execute(&mut *tx)
        .await?;

        // Album gallery: every sidecar image of the folder, in scan order.
        for (position, (rel, preview)) in gallery.iter().enumerate() {
            sqlx::query(
                "INSERT OR IGNORE INTO album_images (album_id, path, preview_path, position) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(album_id)
            .bind(rel)
            .bind(preview)
            .bind(position as i64)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(Some(track_id))
    }

    /// Если у артиста ещё нет обложки, ставит ему обложку альбома: байты
    /// копируются в `covers/artists/` (content-addressed имя, своё превью),
    /// поэтому обложка артиста остаётся целой и после удаления альбома — файл
    /// обложки альбома удаляется вместе с ним. Сбой чтения/записи только
    /// логируется и никогда не ломает импорт.
    async fn adopt_album_cover(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::sqlite::Sqlite>,
        artist_id: i64,
        album_id: i64,
    ) -> Result<(), AppError> {
        let row: (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT artists.image_path, albums.cover_path \
             FROM artists JOIN albums ON albums.id = ? \
             WHERE artists.id = ?",
        )
        .bind(album_id)
        .bind(artist_id)
        .fetch_one(&mut **tx)
        .await?;

        let (None, Some(cover_rel)) = (row.0, row.1) else {
            return Ok(()); // у артиста уже есть обложка или у альбома её ещё нет
        };

        let Some(source) = self.paths.resolve_rel(&cover_rel) else {
            return Ok(());
        };
        let bytes = match std::fs::read(&source) {
            Ok(bytes) => bytes,
            Err(e) => {
                warn!(error = %e, cover = %cover_rel, "обложка альбома недоступна для обложки артиста");
                return Ok(());
            }
        };

        // То же content-addressed имя, что у оригинала: повторный импорт не
        // создаёт дубликат файла, а тот же байт всегда мапится в тот же файл.
        let name = blake3::hash(&bytes).to_hex().to_string();
        let ext = Path::new(&cover_rel).extension().and_then(|e| e.to_str()).map(str::to_lowercase);
        let Some(stored) = cover_preview::store_cover_and_preview(
            &self.paths.covers_dir(),
            "artists",
            &name,
            ext.as_deref(),
            &bytes,
        ) else {
            warn!(artist_id, cover = %cover_rel, "не удалось сохранить обложку артиста из альбома");
            return Ok(());
        };

        // `AND image_path IS NULL`: если обложку успели установить параллельно,
        // не затираем её.
        sqlx::query(
            "UPDATE artists SET image_path = ?, image_preview_path = ? \
             WHERE id = ? AND image_path IS NULL",
        )
        .bind(&stored.original_rel)
        .bind(stored.preview_rel.as_deref())
        .bind(artist_id)
        .execute(&mut **tx)
        .await?;

        Ok(())
    }

    async fn broadcast(&self, job_id: i64) {
        let Ok(job) = repo::imports::get_job(&self.pool, job_id).await else {
            return;
        };
        self.events.publish(ImportEvent { job });
    }
}

pub(crate) enum FileOutcome {
    Imported,
    Skipped,
    Failed(String),
}

pub fn media_path_for(paths: &AppPaths, rel_path: &str) -> Option<PathBuf> {
    paths.resolve_rel(rel_path)
}

/// Сохраняет встроенную картинку трека в `covers/tracks/` вместе с превью.
/// Имя файла — blake3-хэш байтов картинки (content-addressed): треки одной
/// обложки (целый альбом с одинаковым APIC) занимают на диске один файл.
/// `None`, если у файла нет встроенной картинки или запись не удалась.
fn store_track_cover(paths: &AppPaths, meta: &AudioMeta) -> Option<cover_preview::StoredCover> {
    let picture = meta.picture.as_ref()?;
    let name = blake3::hash(&picture.data).to_hex().to_string();
    cover_preview::store_cover_and_preview(
        &paths.covers_dir(),
        "tracks",
        &name,
        picture.mime_ext.as_deref(),
        &picture.data,
    )
}

/// Картинки прямых подпапок `dir` — папок на одном уровне с аудиофайлом
/// (`2000 - Himmelfahrt/Covers/Front.jpg` рядом с `2000 - Himmelfahrt/01. ….mp3`).
/// Порядок детерминированный: обход по имени папки, внутри — по имени файла.
fn sibling_folder_images(dir: &Path, images: &HashMap<PathBuf, Vec<PathBuf>>) -> Vec<PathBuf> {
    let mut dirs: Vec<&PathBuf> = images.keys().filter(|d| d.parent() == Some(dir)).collect();
    dirs.sort_unstable();
    dirs.into_iter().flat_map(|d| &images[d]).cloned().collect()
}

