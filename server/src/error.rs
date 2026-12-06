use axum::{
    Json,
    response::{IntoResponse, Response},
};
use http::StatusCode;
use model::error::AppError;

/// `application/problem+json` error body (RFC 9457 shape, minimal).
#[derive(serde::Serialize)]
struct ProblemBody {
    status: u16,
    code: &'static str,
    message: String,
}

/// Newtype around `AppError`: the orphan rules forbid implementing axum's
/// `IntoResponse` for the model's error type directly, so handlers return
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
