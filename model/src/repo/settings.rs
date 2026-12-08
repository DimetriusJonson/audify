use std::collections::HashMap;

use sqlx::Row;

use crate::{db::DbPool, error::AppError};

pub async fn all(pool: &DbPool) -> Result<HashMap<String, String>, AppError> {
    let rows = sqlx::query("SELECT key, value FROM settings").fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let key: String = row.try_get("key").ok()?;
            let value: String = row.try_get("value").ok()?;
            Some((key, value))
        })
        .collect())
}

pub async fn get(pool: &DbPool, key: &str) -> Result<Option<String>, AppError> {
    let row = sqlx::query("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.try_get("value").unwrap_or_default()))
}

pub async fn set(pool: &DbPool, key: &str, value: &str) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete(pool: &DbPool, key: &str) -> Result<(), AppError> {
    sqlx::query("DELETE FROM settings WHERE key = ?")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_many(pool: &DbPool, values: &HashMap<String, String>) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    for (key, value) in values {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
