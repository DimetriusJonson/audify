use axum::{
    Json,
    response::{IntoResponse, Response},
};
use http::StatusCode;
use thiserror::Error;

/// The single error type of the server layer. The API maps it to
/// `application/problem+json`; `status_code`/`code` keep that mapping in one place.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("база данных: {0}")]
    Db(#[from] sqlx::Error),

    #[error("миграции: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    #[error("файловая система: {0}")]
    Io(#[from] std::io::Error),

    #[error("медиафайл: {0}")]
    Media(#[from] lofty::error::FileParseError),

    #[error("анализ аудио: {0}")]
    Analysis(String),

    #[error("сеть: {0}")]
    Network(String),

    #[error("провайдер метаданных: {0}")]
    Provider(String),

    #[error("не найдено: {0}")]
    NotFound(String),

    #[error("неверный запрос: {0}")]
    InvalidInput(String),

    /// Библиотека/перенос: код из §6.3 плана `doc/library-folder-plan.md`.
    #[error("{message}")]
    Library { code: &'static str, message: String },
}

impl AppError {
    pub fn status_code(&self) -> u16 {
        match self {
            AppError::NotFound(_) => 404,
            AppError::InvalidInput(_) => 400,
            AppError::Media(_) | AppError::Analysis(_) => 422,
            AppError::Db(_) | AppError::Io(_) | AppError::Migrate(_) => 500,
            // Provider/network problems are infrastructure, not the client's fault.
            AppError::Network(_) | AppError::Provider(_) => 502,
            AppError::Library { code, .. } => library_status(code),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            AppError::NotFound(_) => "not_found",
            AppError::InvalidInput(_) => "invalid_input",
            AppError::Media(_) | AppError::Analysis(_) => "media_error",
            AppError::Db(_) => "database_error",
            AppError::Migrate(_) => "database_error",
            AppError::Io(_) => "io_error",
            AppError::Network(_) => "network_error",
            AppError::Provider(_) => "provider_error",
            AppError::Library { code, .. } => code,
        }
    }

    pub fn not_found(what: impl Into<String>) -> Self {
        AppError::NotFound(what.into())
    }

    pub fn invalid(what: impl Into<String>) -> Self {
        AppError::InvalidInput(what.into())
    }

    /// Ошибка переноса/библиотеки с кодом из §6.3.
    pub fn library(code: &'static str, message: impl Into<String>) -> Self {
        AppError::Library { code, message: message.into() }
    }
}

fn library_status(code: &str) -> u16 {
    match code {
        // Конфликты состояния: занятость, вложенность, непустая папка, чужой маркер.
        "library_busy" | "same_location" | "target_not_empty" | "marker_mismatch"
        | "not_enough_space" => 409,
        // Подключение библиотеки с отсутствующими файлами — только с подтверждением.
        "files_missing" => 409,
        // Целевая папка не записываема — это ошибка выбора, а не сервера.
        "target_not_writable" => 400,
        // Библиотека отключена/недоступна сейчас.
        "library_unavailable" => 503,
        _ => 500,
    }
}

/// `application/problem+json` error body (RFC 9457 shape, minimal).
#[derive(serde::Serialize)]
struct ProblemBody {
    status: u16,
    code: &'static str,
    message: String,
}

/// Newtype around `AppError`: the orphan rules forbid implementing axum's
/// `IntoResponse` for the error type directly, so handlers return
/// `Result<T, ApiError>` and `?` converts via `From`.
pub struct ApiError(AppError);

impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        ApiError(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let err = self.0;
        let status =
            StatusCode::from_u16(err.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body =
            ProblemBody { status: status.as_u16(), code: err.code(), message: err.to_string() };
        (status, Json(body)).into_response()
    }
}

/// Same problem+json body for errors that are not `AppError` (malformed JSON bodies,
/// extractor failures, range errors, ...).
pub fn problem(
    status: StatusCode,
    code: &'static str,
    message: impl std::fmt::Display,
) -> Response {
    let body = ProblemBody { status: status.as_u16(), code, message: message.to_string() };
    (status, Json(body)).into_response()
}

/// Maps a bare `AppError` to a response without the newtype (for handlers that
/// match on the result explicitly).
pub fn app_error_response(err: AppError) -> Response {
    ApiError(err).into_response()
}
