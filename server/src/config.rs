//! Папка библиотеки: указатель `library.json`, маркер `.audify-library.json`
//! и горячая подмена корня (`Arc<ArcSwap<LibraryRoot>>`).
//!
//! `data_dir` и `library.db` всегда остаются на месте; переносится только
//! `media/` и `covers/` внутри выбираемого пользователем `library_dir`.
//! План: `doc/library-folder-plan.md` (§4–§5).

use std::path::{Component, PathBuf};
use std::sync::Arc;

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

/// Имя файла-указателя в `data_dir`.
pub const POINTER_FILE: &str = "library.json";
/// Имя маркера библиотеки внутри `library_dir`.
pub const MARKER_FILE: &str = ".audify-library.json";
/// Префикс staging-каталогов и временных имён переноса.
pub const STAGING_PREFIX: &str = ".audify-staging-";

/// Почему библиотека сейчас недоступна (§5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryProblem {
    NotFound,
    NotInitialized,
    ForeignLibrary,
    PermissionDenied,
}

impl LibraryProblem {
    pub fn as_str(self) -> &'static str {
        match self {
            LibraryProblem::NotFound => "not_found",
            LibraryProblem::NotInitialized => "not_initialized",
            LibraryProblem::ForeignLibrary => "foreign_library",
            LibraryProblem::PermissionDenied => "permission_denied",
        }
    }
}

/// Корень библиотеки: `library_dir` плюс производные пути и состояние.
#[derive(Debug, Clone)]
pub struct LibraryRoot {
    pub dir: PathBuf,
    pub media_dir: PathBuf,
    pub covers_dir: PathBuf,
    pub available: bool,
    pub problem: Option<LibraryProblem>,
}

impl LibraryRoot {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            media_dir: dir.join("media"),
            covers_dir: dir.join("covers"),
            dir,
            available: true,
            problem: None,
        }
    }

    pub fn unavailable(dir: impl Into<PathBuf>, problem: LibraryProblem) -> Self {
        Self { problem: Some(problem), available: false, ..Self::new(dir) }
    }
}

/// `data_dir/library.json` (§4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryPointer {
    pub version: u32,
    pub library_id: String,
    pub library_dir: String,
    pub updated_at: String,
    #[serde(default)]
    pub pending_cleanup: Vec<String>,
}

impl LibraryPointer {
    pub fn new(library_id: impl Into<String>, library_dir: impl AsRef<std::path::Path>) -> Self {
        Self {
            version: 1,
            library_id: library_id.into(),
            library_dir: library_dir.as_ref().display().to_string(),
            updated_at: crate::models::now_rfc3339(),
            pending_cleanup: Vec::new(),
        }
    }
}

/// `library_dir/.audify-library.json` (§4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryMarker {
    pub version: u32,
    pub id: String,
    pub created_at: String,
}

impl LibraryMarker {
    pub fn new(id: impl Into<String>) -> Self {
        Self { version: 1, id: id.into(), created_at: crate::models::now_rfc3339() }
    }
}

/// Читабельный текст проблемы для баннера UI.
pub fn problem_text(problem: LibraryProblem) -> &'static str {
    match problem {
        LibraryProblem::NotFound => "папка не найдена",
        LibraryProblem::NotInitialized => "папка не инициализирована",
        LibraryProblem::ForeignLibrary => "в папке чужая библиотека",
        LibraryProblem::PermissionDenied => "нет прав на запись",
    }
}

/// Новый идентификатор библиотеки: blake3 от времени/процесса/счётчика.
/// UUID-зависимость не вводится — id остаётся непрозрачной строкой.
pub fn generate_library_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let nonce = COUNTER.fetch_add(1, Ordering::Relaxed);
    let digest = blake3::hash(format!("{nanos}-{}-{nonce}", std::process::id()).as_bytes());
    digest.to_hex().to_string()
}

/// Читает маркер библиотеки из `dir`; `Ok(None)` — файла нет.
pub fn read_marker(dir: &std::path::Path) -> Result<Option<LibraryMarker>, AppError> {
    let path = dir.join(MARKER_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::Io(e)),
    };
    let marker: LibraryMarker = serde_json::from_slice(&bytes)
        .map_err(|e| AppError::invalid(format!("маркер библиотеки повреждён: {e}")))?;
    Ok(Some(marker))
}

/// Атомарная запись маркера: temp + fsync + rename (§4).
pub fn write_marker_atomic(dir: &std::path::Path, marker: &LibraryMarker) -> Result<(), AppError> {
    atomic_write_json(&dir.join(MARKER_FILE), marker)
}

/// Читает `data_dir/library.json`; `Ok(None)` — указателя нет или он битый
/// (битый JSON не роняет запуск: библиотека уходит в «недоступно», §5.3).
pub fn read_pointer(data_dir: &std::path::Path) -> Result<Option<LibraryPointer>, AppError> {
    let path = data_dir.join(POINTER_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::Io(e)),
    };
    match serde_json::from_slice::<LibraryPointer>(&bytes) {
        Ok(pointer) => Ok(Some(pointer)),
        Err(e) => {
            tracing::warn!("указатель библиотеки повреждён: {e}");
            Ok(None)
        }
    }
}

/// Атомарная запись указателя: temp-файл в `data_dir`, fsync, rename (§4).
pub fn write_pointer_atomic(
    data_dir: &std::path::Path,
    pointer: &LibraryPointer,
) -> Result<(), AppError> {
    atomic_write_json(&data_dir.join(POINTER_FILE), pointer)
}

fn atomic_write_json(path: &std::path::Path, value: &impl Serialize) -> Result<(), AppError> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| AppError::InvalidInput(format!("сериализация: {e}")))?;

    let mut file = std::fs::File::create(&tmp)?;
    use std::io::Write;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Где лежат данные приложения: БД всегда в `data_dir`, медиа и обложки —
/// в выбираемом `library_dir` (§2).
///
/// Порядок резолва: `AUDIFY_DATA_DIR` + `AUDIFY_LIBRARY_DIR` (dev), затем
/// `data_dir/library.json > library_dir`, затем `data_dir` (§5.3).
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    /// Общий корень: все клоны `AppPaths` видят переключение сразу (§5.1).
    library: Arc<ArcSwap<LibraryRoot>>,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let data_dir = std::env::var("AUDIFY_DATA_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                dirs::config_dir()
                    .map(|dir| dir.join("Audify"))
                    .or_else(|| std::env::current_dir().ok().map(|dir| dir.join(".audify")))
            })
            .unwrap_or_else(|| PathBuf::from(".audify"));

        // Dev-оверрайд корня библиотеки: не создаём папку, даже если её нет.
        let dev_dir = std::env::var("AUDIFY_LIBRARY_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        if let Some(dir) = dev_dir {
            let root = validate_library_dir(&dir, None);
            return Self::with_root(data_dir, root);
        }

        // Указатель на пользовательскую папку (§5.3, шаг 2).
        if let Ok(Some(pointer)) = read_pointer(&data_dir) {
            let dir = PathBuf::from(&pointer.library_dir);
            if dir.is_absolute() {
                let root = validate_library_dir(&dir, Some(&pointer.library_id));
                return Self::with_root(data_dir, root);
            }
        }

        // Значение по умолчанию: `data_dir` (§5.3, шаг 3).
        Self::build(data_dir)
    }

    /// Создаёт раскладку в `data_dir` (текущее поведение): `media/`,
    /// `covers/albums`, `covers/artists`, маркер с новым id.
    pub fn build(data_dir: PathBuf) -> Self {
        let root = ensure_default_root(&data_dir);
        Self::with_root(data_dir, root)
    }

    /// Как [`Self::build`], но корень библиотеки — отдельная папка.
    /// Используется тестами и dev-сценариями (§3).
    pub fn build_with_library(data_dir: PathBuf, library_dir: PathBuf) -> Self {
        let root = ensure_default_root(&library_dir);
        Self::with_root(data_dir, root)
    }

    fn with_root(data_dir: PathBuf, root: LibraryRoot) -> Self {
        // CODE_REVIEW №4: `data_dir` канонизируется один раз — сравнения с
        // ним в `validate_target`/`run_phases` получают каноническую форму,
        // даже если приложение запущено через симлинк на `data_dir`.
        let data_dir = dunce::canonicalize(&data_dir).unwrap_or(data_dir);
        let db_path = data_dir.join("library.db");
        Self { data_dir, db_path, library: Arc::new(ArcSwap::from_pointee(root)) }
    }

    /// Текущий корень (клон) — для отчётов и менеджеров.
    pub fn library_root(&self) -> LibraryRoot {
        (**self.library.load()).clone()
    }

    pub fn library_dir(&self) -> PathBuf {
        self.library.load().dir.clone()
    }

    pub fn media_dir(&self) -> PathBuf {
        self.library.load().media_dir.clone()
    }

    pub fn covers_dir(&self) -> PathBuf {
        self.library.load().covers_dir.clone()
    }

    pub fn library_available(&self) -> bool {
        self.library.load().available
    }

    /// Идентификатор текущей библиотеки: из маркера корня, иначе из указателя.
    pub fn library_id(&self) -> Option<String> {
        read_marker(&self.library.load().dir)
            .ok()
            .flatten()
            .map(|m| m.id)
            .or_else(|| read_pointer(&self.data_dir).ok().flatten().map(|p| p.library_id))
    }

    /// Резолвит относительный путь из БД (`media/...`, `covers/...`) и
    /// защищает от traversal (§5.2).
    pub fn resolve_rel(&self, rel: &str) -> Option<PathBuf> {
        if rel.is_empty() {
            return None;
        }
        let path = std::path::Path::new(rel);
        if path.is_absolute() {
            return None;
        }
        // `..` отклоняется лексически; `is_within` — страховка на диске.
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        let root = self.library.load();
        let candidate = root.dir.join(path);
        if crate::sanitize::is_within(&root.dir, &candidate) { Some(candidate) } else { None }
    }

    /// Атомарно подменяет корень: все клоны `AppPaths` видят новый путь (§5.1).
    pub fn switch_library(&self, root: LibraryRoot) {
        self.library.store(Arc::new(root));
    }

    /// Путь к `library.json` в `data_dir`.
    pub fn pointer_path(&self) -> PathBuf {
        self.data_dir.join(POINTER_FILE)
    }
}

/// Проверяет выбранный корень при старте (§5.3): для пользовательской папки
/// `create_dir_all` никогда не вызывается — иначе на несмонтированном диске
/// появится пустая папка на корневой ФС.
///
/// `pub`: вызывается ещё и из `build_status` (CODE_REVIEW №7) — статус
/// перепроверяет корень, чтобы вернувшийся диск снова стал `available`.
pub fn validate_library_dir(dir: &std::path::Path, expected_id: Option<&str>) -> LibraryRoot {
    let meta = match std::fs::metadata(dir) {
        Ok(meta) => meta,
        Err(_) => return LibraryRoot::unavailable(dir, LibraryProblem::NotFound),
    };
    if !meta.is_dir() {
        return LibraryRoot::unavailable(dir, LibraryProblem::NotFound);
    }

    // Права на запись: пробный файл (best effort — папка может быть read-only).
    let probe = dir.join(format!(".audify-probe-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
        }
        Err(_) => return LibraryRoot::unavailable(dir, LibraryProblem::PermissionDenied),
    }

    match read_marker(dir) {
        Ok(Some(marker)) => {
            if let Some(expected) = expected_id
                && marker.id != expected
            {
                return LibraryRoot::unavailable(dir, LibraryProblem::ForeignLibrary);
            }
            LibraryRoot::new(dir)
        }
        Ok(None) => {
            // Папка существует, маркера нет: инициализируем, только если пуста
            // или это `data_dir` (старая установка до фичи).
            let empty =
                std::fs::read_dir(dir).map(|mut entries| entries.next().is_none()).unwrap_or(false);
            if empty {
                match write_marker_atomic(dir, &LibraryMarker::new(generate_library_id())) {
                    Ok(()) => LibraryRoot::new(dir),
                    Err(_) => LibraryRoot::unavailable(dir, LibraryProblem::PermissionDenied),
                }
            } else {
                LibraryRoot::unavailable(dir, LibraryProblem::NotInitialized)
            }
        }
        Err(_) => LibraryRoot::unavailable(dir, LibraryProblem::NotInitialized),
    }
}

/// Раскладка по умолчанию внутри `data_dir`: создаётся всегда (текущее
/// поведение), маркер создаётся при отсутствии.
fn ensure_default_root(dir: &std::path::Path) -> LibraryRoot {
    let _ = std::fs::create_dir_all(dir.join("media"));
    let _ = std::fs::create_dir_all(dir.join("covers/albums"));
    let _ = std::fs::create_dir_all(dir.join("covers/artists"));

    // Маркер: существующий id переиспользуем, иначе генерируем новый.
    let id = read_marker(dir).ok().flatten().map(|m| m.id).unwrap_or_else(generate_library_id);
    if read_marker(dir).ok().flatten().is_none() {
        let _ = write_marker_atomic(dir, &LibraryMarker::new(id));
    }
    LibraryRoot::new(dir)
}
