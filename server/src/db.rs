use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqliteSynchronous};

use crate::{config::AppPaths, error::AppError};

pub type DbPool = SqlitePool;

/// Opens (creating if needed) the library database and applies the migrations.
///
/// The bundled SQLite is used everywhere, so `PRAGMA journal_mode = WAL` and the
/// other tuning pragmas are safe to set unconditionally.
pub async fn create_pool(paths: &AppPaths) -> Result<DbPool, AppError> {
    if let Some(parent) = paths.db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let options = SqliteConnectOptions::new()
        .filename(&paths.db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10));

    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(6)
        .acquire_timeout(Duration::from_secs(15))
        .connect_with(options)
        .await?;

    sqlx::migrate!("../migrations").run(&pool).await?;

    Ok(pool)
}

/// A throwaway pool for tests: a fresh file in the temp dir, migrations applied.
pub async fn create_temp_pool(tag: &str) -> DbPool {
    let dir = std::env::temp_dir().join(format!(
        "audify-test-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let paths = AppPaths::build(dir);
    create_pool(&paths).await.expect("test pool")
}
