//! The one error shape every `/api/v1` handler returns.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{ApiError, ApiErrorResponse, codes};

/// Render the shared envelope `{"error":{"code","message","fields"?}}`.
pub fn response(status: StatusCode, error: ApiError) -> Response {
    (status, Json(ApiErrorResponse::from(error))).into_response()
}

/// `401` for a missing, unknown or expired session.
pub fn unauthorized() -> Response {
    response(
        StatusCode::UNAUTHORIZED,
        ApiError::new(codes::UNAUTHORIZED, "Authentication required"),
    )
}

/// `404` for a path that exists under `/api/v1` nowhere.
///
/// Scoped by the `/api/v1` nest, so the SPA fallback never answers API paths.
pub async fn not_found() -> Response {
    response(
        StatusCode::NOT_FOUND,
        ApiError::new(codes::NOT_FOUND, "Unknown endpoint"),
    )
}

/// `500` that logs the cause and tells the client nothing about it.
pub fn internal(context: &str, error: impl std::fmt::Display) -> Response {
    tracing::error!(context, error = %error, "api internal error");
    response(
        StatusCode::INTERNAL_SERVER_ERROR,
        ApiError::new(codes::INTERNAL, "Internal server error"),
    )
}

/// Map axum's own body rejection onto the envelope.
///
/// axum already picked the status (`415` for a non-JSON content type, `422`
/// when the JSON does not match the declared struct, `400` for broken JSON);
/// this only renames the body into the shared contract.
pub fn json_rejection(rejection: JsonRejection) -> Response {
    let status = rejection.status();
    let code = match status {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => codes::UNSUPPORTED_MEDIA_TYPE,
        StatusCode::UNPROCESSABLE_ENTITY => codes::VALIDATION,
        _ => codes::INVALID_JSON,
    };
    response(status, ApiError::new(code, rejection.body_text()))
}
