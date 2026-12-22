//! `GET /api/v1/me` and `DELETE /api/v1/account`.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{ApiError, DeleteAccountRequest, UserResponse, codes};

use super::dto;
use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;

pub async fn me(user: CurrentUser, State(state): State<AppState>) -> Response {
    // `CurrentUser` carries identity but not the email, so read the row the
    // session points at instead of widening the HTML-facing struct.
    match state.auth.get_user_by_id(user.id).await {
        Ok(user_row) => Json(UserResponse {
            user: dto::user_dto(&user_row),
        })
        .into_response(),
        Err(e) => error::internal("api me: load user", e),
    }
}

/// `DELETE /api/v1/account` → `204` + cleared cookie.
///
/// The body must carry the current password: unlike a settings toggle this is
/// irreversible, and a stolen session alone must not be enough to wipe the
/// account. A wrong password is `422 fields.password` (not `401` - the client
/// would treat it as an expired session).
pub async fn delete(
    user: CurrentUser,
    State(state): State<AppState>,
    payload: Result<Json<DeleteAccountRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    match state.auth.verify_password(user.id, &request.password).await {
        Ok(true) => {}
        Ok(false) => {
            let mut fields = BTreeMap::new();
            fields.insert("password".to_string(), "Incorrect password".to_string());
            return error::response(
                StatusCode::UNPROCESSABLE_ENTITY,
                ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
            );
        }
        Err(e) => return error::internal("api account: verify password", e),
    }

    if let Err(e) = state.auth.delete_account(user.id).await {
        return error::internal("api account: delete", e);
    }

    let mut response = StatusCode::NO_CONTENT.into_response();
    crate::utils::set_set_cookie(
        &mut response,
        "session_id=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0",
    );
    response
}
