//! `GET/PATCH /api/v1/settings`, `POST /api/v1/settings/password`,
//! `POST /api/v1/settings/telegram`.
//!
//! All user-row writes go through `AuthService`, which also owns the password
//! hashing; the handlers add the validation the HTML forms do inline (length
//! rules, unique-constraint naming, field errors) and return the profile.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{
    ApiError, PasswordChangeRequest, SettingsPatch, SettingsResponse, TelegramSettingsRequest,
    TelegramTestResponse, codes,
};

use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::services::auth::UserProfile;

pub async fn get(user: CurrentUser, State(state): State<AppState>) -> Response {
    match state.auth.get_profile(user.id).await {
        Ok(Some(profile)) => Json(profile_response(profile)).into_response(),
        Ok(None) => error::internal("api settings: profile missing", "no users row"),
        Err(e) => error::internal("api settings: load profile", e),
    }
}

/// Partial update of `username`, `email`, `default_search_type`.
///
/// `default_search_type: ""` clears the selection (same convention as the
/// HTML settings form). A unique-constraint hit is reported on the field the
/// constraint names.
pub async fn patch(
    user: CurrentUser,
    State(state): State<AppState>,
    payload: Result<Json<SettingsPatch>, JsonRejection>,
) -> Response {
    let Json(patch) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let profile = match state.auth.get_profile(user.id).await {
        Ok(Some(profile)) => profile,
        Ok(None) => return error::internal("api settings: profile missing", "no users row"),
        Err(e) => return error::internal("api settings: load profile", e),
    };

    let mut fields = BTreeMap::new();

    let username = match &patch.username {
        Some(raw) => {
            let value = raw.trim();
            if value.is_empty() {
                fields.insert("username".to_string(), "Must not be empty".to_string());
            } else if value.chars().count() > 50 {
                fields.insert(
                    "username".to_string(),
                    "Must be at most 50 characters".to_string(),
                );
            }
            value.to_string()
        }
        None => profile.username.clone(),
    };

    let email = match &patch.email {
        Some(raw) => {
            let value = raw.trim();
            if value.is_empty() {
                fields.insert("email".to_string(), "Must not be empty".to_string());
            } else if !value.contains('@') || value.chars().count() > 255 {
                fields.insert(
                    "email".to_string(),
                    "Must look like an email address".to_string(),
                );
            }
            value.to_string()
        }
        None => profile.email.clone(),
    };

    let default_search_type = match &patch.default_search_type {
        Some(raw) => {
            let value = raw.trim();
            if value.is_empty() {
                None
            } else if crate::routes::tracking::manual_media_types().contains(&value) {
                Some(value.to_string())
            } else {
                fields.insert(
                    "default_search_type".to_string(),
                    "Unknown media type key".to_string(),
                );
                profile.default_search_type.clone()
            }
        }
        None => profile.default_search_type.clone(),
    };

    if !fields.is_empty() {
        return error::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
        );
    }

    if let Err(e) = state
        .auth
        .update_profile(user.id, &username, &email, default_search_type.as_deref())
        .await
    {
        if let Some(field) = unique_field(&e) {
            return field_error(field, "Already taken");
        }
        return error::internal("api settings: update profile", e);
    }

    match state.auth.get_profile(user.id).await {
        Ok(Some(profile)) => Json(profile_response(profile)).into_response(),
        Ok(None) => error::internal("api settings: profile missing", "no users row"),
        Err(e) => error::internal("api settings: reload profile", e),
    }
}

/// Change the password after proving the current one.
///
/// A wrong current password is `422 fields.current_password`, not `401`: the
/// client treats `401` as an expired session and would log the user out.
/// Every other session of this user is deleted; the current cookie stays.
pub async fn change_password(
    user: CurrentUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<PasswordChangeRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    if request.new_password.chars().count() < 6 {
        return field_error("new_password", "Must be at least 6 characters");
    }

    match state
        .auth
        .verify_password(user.id, &request.current_password)
        .await
    {
        Ok(true) => {}
        Ok(false) => return field_error("current_password", "Current password is incorrect"),
        Err(e) => return error::internal("api settings: verify password", e),
    }

    if let Err(e) = state
        .auth
        .set_password(user.id, &request.new_password)
        .await
    {
        return error::internal("api settings: set password", e);
    }

    if let Some(token) = crate::utils::session_cookie(&headers)
        && let Err(e) = state
            .auth
            .delete_other_sessions(user.id, &crate::services::auth::hash_token(&token))
            .await
    {
        tracing::warn!(error = %e, "api settings: failed to drop other sessions");
    }

    StatusCode::NO_CONTENT.into_response()
}

/// Save the Telegram chat id. `""` disables notifications; otherwise the id
/// must be numeric (Telegram group ids are negative).
pub async fn set_telegram(
    user: CurrentUser,
    State(state): State<AppState>,
    payload: Result<Json<TelegramSettingsRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let chat_id = request.chat_id.trim();
    if !chat_id.is_empty() {
        let digits = chat_id.strip_prefix('-').unwrap_or(chat_id);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return field_error("chat_id", "Must be a numeric chat id or empty");
        }
    }

    if let Err(e) = state.auth.set_telegram_chat_id(user.id, chat_id).await {
        return error::internal("api settings: set telegram chat id", e);
    }

    match state.auth.get_profile(user.id).await {
        Ok(Some(profile)) => Json(profile_response(profile)).into_response(),
        Ok(None) => error::internal("api settings: profile missing", "no users row"),
        Err(e) => error::internal("api settings: reload profile", e),
    }
}

/// Send a Telegram test message to the saved chat id.
///
/// `202 {"sent": true}` on success; `422 fields.chat_id` when no chat id is
/// configured; `502 upstream_error` when Telegram rejects the message (the
/// client should show the message, not treat it as its own bug).
pub async fn test_telegram(user: CurrentUser, State(state): State<AppState>) -> Response {
    let profile = match state.auth.get_profile(user.id).await {
        Ok(Some(profile)) => profile,
        Ok(None) => return error::internal("api settings: profile missing", "no users row"),
        Err(e) => return error::internal("api settings: load profile", e),
    };
    let Some(chat_id) = profile
        .telegram_chat_id
        .filter(|chat_id| !chat_id.trim().is_empty())
    else {
        return field_error("chat_id", "Set a Telegram chat id first");
    };

    match state.telegram.send_test_message(&chat_id).await {
        Ok(_) => (
            StatusCode::ACCEPTED,
            Json(TelegramTestResponse { sent: true }),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!(error = %e, "api settings: telegram test failed");
            error::response(
                StatusCode::BAD_GATEWAY,
                ApiError::new(
                    codes::UPSTREAM_ERROR,
                    "Telegram did not accept the test message",
                ),
            )
        }
    }
}

fn profile_response(profile: UserProfile) -> SettingsResponse {
    SettingsResponse {
        username: profile.username,
        email: profile.email,
        default_search_type: profile.default_search_type,
        telegram_chat_id: profile.telegram_chat_id,
        telegram_notifications_enabled: profile.telegram_notifications_enabled,
    }
}

fn field_error(field: &str, message: &str) -> Response {
    let mut fields = BTreeMap::new();
    fields.insert(field.to_string(), message.to_string());
    error::response(
        StatusCode::UNPROCESSABLE_ENTITY,
        ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
    )
}

/// The field a unique-constraint violation belongs to, `None` for other errors.
fn unique_field(error: &sqlx::Error) -> Option<&'static str> {
    let db = error.as_database_error()?;
    if db.code().as_deref() != Some("23505") {
        return None;
    }
    let constraint = db.constraint().unwrap_or_default();
    Some(if constraint.contains("email") {
        "email"
    } else {
        "username"
    })
}
