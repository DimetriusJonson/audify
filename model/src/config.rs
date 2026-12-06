use std::path::PathBuf;

/// Where the library keeps its data: the SQLite file, the copied media and the covers.
///
/// Resolution order: `AUDIFY_DATA_DIR` (dev override), then the per-user config dir
/// (`~/.config/Audify` on Linux, `%APPDATA%\Audify` on Windows), then a local `.audify`
/// folder so the app still runs where no config dir exists.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub media_dir: PathBuf,
    pub covers_dir: PathBuf,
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

        Self::build(data_dir)
    }

    /// Creates the folder layout and returns the paths.
    pub fn build(data_dir: PathBuf) -> Self {
        let media_dir = data_dir.join("media");
        let covers_dir = data_dir.join("covers");

        // Best effort: a failure here surfaces later as a concrete io error with the path
        // in the message, which is more useful than failing silently at startup.
        let _ = std::fs::create_dir_all(&media_dir);
        let _ = std::fs::create_dir_all(covers_dir.join("albums"));
        let _ = std::fs::create_dir_all(covers_dir.join("artists"));

        Self { db_path: data_dir.join("library.db"), media_dir, covers_dir, data_dir }
    }
}
