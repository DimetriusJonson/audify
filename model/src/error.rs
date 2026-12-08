use thiserror::Error;

/// The single error type crossing the model boundary. The server maps it to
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
        }
    }

    pub fn not_found(what: impl Into<String>) -> Self {
        AppError::NotFound(what.into())
    }

    pub fn invalid(what: impl Into<String>) -> Self {
        AppError::InvalidInput(what.into())
    }
}
