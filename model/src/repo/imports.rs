use crate::{db::DbPool, error::AppError, models::ImportJob};

const JOB_COLUMNS: &str = "id, source_path, status, total, processed, imported, skipped, failed, \
     current_file, error, started_at, finished_at";

pub async fn create_job(pool: &DbPool, source_path: &str) -> Result<ImportJob, AppError> {
    // `last_insert_rowid()` is connection-scoped, so INSERT and the read must
    // share one connection — with a pool, separate acquires may hit different ones.
    let mut tx = pool.begin().await?;
    let now = crate::models::now_rfc3339();
    sqlx::query(
        "INSERT INTO import_jobs (source_path, status, started_at) VALUES (?, 'queued', ?)",
    )
    .bind(source_path)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let id: i64 = sqlx::query_scalar("SELECT last_insert_rowid()").fetch_one(&mut *tx).await?;

    tx.commit().await?;

    get_job(pool, id).await
}

pub async fn get_job(pool: &DbPool, id: i64) -> Result<ImportJob, AppError> {
    sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {JOB_COLUMNS} FROM import_jobs WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("задача импорта {id}")))
}

pub async fn list_jobs(pool: &DbPool) -> Result<Vec<ImportJob>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {JOB_COLUMNS} FROM import_jobs ORDER BY id DESC LIMIT 50"
    )))
    .fetch_all(pool)
    .await?)
}

/// The first unfinished job, if any. The server refuses to start a second import
/// while one is running.
pub async fn active_job(pool: &DbPool) -> Result<Option<ImportJob>, AppError> {
    Ok(sqlx::query_as(crate::sqlsafe::safe(format!(
        "SELECT {JOB_COLUMNS} FROM import_jobs \
         WHERE status IN ('queued', 'running') ORDER BY id LIMIT 1"
    )))
    .fetch_optional(pool)
    .await?)
}

pub async fn set_status(pool: &DbPool, id: i64, status: &str) -> Result<(), AppError> {
    let finished = matches!(status, "done" | "failed" | "canceled");
    let sql = if finished {
        "UPDATE import_jobs SET status = ?, finished_at = ? WHERE id = ?"
    } else {
        "UPDATE import_jobs SET status = ? WHERE id = ?"
    };

    if finished {
        sqlx::query(sql)
            .bind(status)
            .bind(crate::models::now_rfc3339())
            .bind(id)
            .execute(pool)
            .await?;
    } else {
        sqlx::query(sql).bind(status).bind(id).execute(pool).await?;
    }
    Ok(())
}

pub async fn mark_running(pool: &DbPool, id: i64) -> Result<(), AppError> {
    sqlx::query("UPDATE import_jobs SET status = 'running', started_at = ? WHERE id = ?")
        .bind(crate::models::now_rfc3339())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Recomputes `total` from the current `processed/imported/skipped/failed` row and
/// updates `current_file` in one statement.
#[allow(clippy::too_many_arguments)]
pub async fn update_progress(
    pool: &DbPool,
    id: i64,
    total: i64,
    processed: i64,
    imported: i64,
    skipped: i64,
    failed: i64,
    current_file: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE import_jobs SET total = ?, processed = ?, imported = ?, skipped = ?, \
         failed = ?, current_file = ? WHERE id = ?",
    )
    .bind(total)
    .bind(processed)
    .bind(imported)
    .bind(skipped)
    .bind(failed)
    .bind(current_file)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn fail_job(pool: &DbPool, id: i64, message: &str) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE import_jobs SET status = 'failed', error = ?, finished_at = ? WHERE id = ?",
    )
    .bind(message)
    .bind(crate::models::now_rfc3339())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}
