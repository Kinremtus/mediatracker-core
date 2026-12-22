//! `POST /api/v1/auth/login` and `POST /api/v1/auth/logout`.
//!
//! Auth flows reuse [`crate::services::auth::AuthService`] and
//! [`crate::services::password_reset::PasswordResetService`] over the JSON
//! envelope; the SPA calls them directly.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header::USER_AGENT};
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{
    ApiError, ForgotPasswordRequest, ForgotPasswordResponse, LoginRequest, RegisterRequest,
    ResetPasswordRequest, ResetTokenResponse, UserResponse, codes,
};
use serde::Deserialize;

use super::dto;
use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::models::user::CreateUser;
use crate::services::password_reset::ResetError;

/// Session lifetime (30 days).
const SESSION_MAX_AGE_SECS: &str = "2592000";

/// The `session_id` cookie: API auth and the SPA share one session source.
fn session_cookie(token: &str) -> String {
    format!(
        "session_id={token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={SESSION_MAX_AGE_SECS}"
    )
}

/// Clearing cookie for logout: same attributes, expired.
const CLEAR_SESSION_COOKIE: &str = "session_id=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0";

/// `POST /api/v1/auth/login` → `200 {"user":{...}}` + `Set-Cookie`.
///
/// `401` never says whether the username or the password was wrong; `422`
/// names the missing/empty fields.
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Response {
    let Json(payload) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    // Blank credentials are a field error, not a login attempt: reject before
    // spending an Argon2 verification on them.
    let mut fields = BTreeMap::new();
    if payload.username.trim().is_empty() {
        fields.insert("username".to_string(), "Required".to_string());
    }
    if payload.password.is_empty() {
        fields.insert("password".to_string(), "Required".to_string());
    }
    if !fields.is_empty() {
        return error::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::with_fields(
                codes::VALIDATION,
                "Username and password are required",
                fields,
            ),
        );
    }

    // Real client IP behind Cloudflare/Traefik for the per-address limit.
    let user_agent = headers
        .get(USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let ip = crate::utils::client_ip(&headers, None);

    let token = match state
        .auth
        .login(
            &payload.username,
            &payload.password,
            user_agent,
            ip.as_deref(),
        )
        .await
    {
        Ok(token) => token,
        Err(e) => {
            // Routine failure: the service also returns this for an unknown
            // user, which is what keeps the response non-enumerable.
            tracing::debug!(error = %e, "api login rejected");
            return error::response(
                StatusCode::UNAUTHORIZED,
                ApiError::new(codes::INVALID_CREDENTIALS, "Invalid credentials"),
            );
        }
    };

    // The service hands back the token only, so read the session it just
    // created and return the user from the same source of truth.
    let user = match state.auth.get_session(&token).await {
        Ok(session) => match state.auth.get_user_by_id(session.user_id).await {
            Ok(user) => user,
            Err(e) => return error::internal("api login: load user", e),
        },
        Err(e) => return error::internal("api login: read new session", e),
    };

    let mut response = Json(UserResponse {
        user: dto::user_dto(&user),
    })
    .into_response();
    crate::utils::set_set_cookie(&mut response, &session_cookie(&token));
    response
}

fn validation(fields: BTreeMap<String, String>) -> Response {
    error::response(
        StatusCode::UNPROCESSABLE_ENTITY,
        ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
    )
}

fn field_error(field: &str, message: &str) -> Response {
    let mut fields = BTreeMap::new();
    fields.insert(field.to_string(), message.to_string());
    validation(fields)
}

fn invalid_token() -> Response {
    error::response(
        StatusCode::BAD_REQUEST,
        ApiError::new(codes::INVALID_TOKEN, "Invalid or expired reset link"),
    )
}

/// Trim an email into `value` and record a field error when it is empty or
/// does not look like an address (same rule as `PATCH /settings`).
fn check_email(fields: &mut BTreeMap<String, String>, raw: &str) -> String {
    let email = raw.trim();
    if email.is_empty() {
        fields.insert("email".to_string(), "Required".to_string());
    } else if !email.contains('@') || email.chars().count() > 255 {
        fields.insert(
            "email".to_string(),
            "Must look like an email address".to_string(),
        );
    }
    email.to_string()
}

/// Whether `AuthService::register` failed because the username or email is
/// already taken: its own pre-check message, or a concurrent insert hitting
/// a unique constraint.
fn is_duplicate_account(error: &anyhow::Error) -> bool {
    if error.to_string().contains("already exists") {
        return true;
    }
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<sqlx::Error>(),
            Some(sqlx::Error::Database(db)) if db.is_unique_violation()
        )
    })
}

/// `POST /api/v1/auth/register` → `201 {"user":{...}}` without a cookie.
///
/// The client goes to `/login` afterwards, so registration never creates a
/// session. Duplicates are a generic
/// `409 conflict`; blank or malformed fields are `422 fields`.
pub async fn register(
    State(state): State<AppState>,
    payload: Result<Json<RegisterRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let mut fields = BTreeMap::new();
    let username = request.username.trim().to_string();
    if username.is_empty() {
        fields.insert("username".to_string(), "Required".to_string());
    } else if username.chars().count() > 50 {
        fields.insert(
            "username".to_string(),
            "Must be at most 50 characters".to_string(),
        );
    }
    let email = check_email(&mut fields, &request.email);
    if request.password.is_empty() {
        fields.insert("password".to_string(), "Required".to_string());
    } else if request.password.chars().count() < 6 {
        fields.insert(
            "password".to_string(),
            "Must be at least 6 characters".to_string(),
        );
    }
    if !fields.is_empty() {
        return validation(fields);
    }

    let create_user = CreateUser {
        username,
        email,
        password: request.password,
    };
    match state.auth.register(&create_user).await {
        Ok(user) => (
            StatusCode::CREATED,
            Json(UserResponse {
                user: dto::user_dto(&user),
            }),
        )
            .into_response(),
        Err(e) if is_duplicate_account(&e) => error::response(
            StatusCode::CONFLICT,
            ApiError::new(codes::CONFLICT, "Username or email already exists"),
        ),
        Err(e) => error::internal("api auth: register", e),
    }
}

/// `POST /api/v1/auth/forgot-password` → `202 {"sent":true}`.
///
/// The answer is identical for an existing and an unknown email (anti-
/// enumeration). Without any delivery channel the service answers
/// `503 unavailable`; an empty/malformed email is `422`.
pub async fn forgot_password(
    State(state): State<AppState>,
    payload: Result<Json<ForgotPasswordRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let mut fields = BTreeMap::new();
    let email = check_email(&mut fields, &request.email);
    if !fields.is_empty() {
        return validation(fields);
    }

    if !state.password_reset.channels_available() {
        return error::response(
            StatusCode::SERVICE_UNAVAILABLE,
            ApiError::new(
                codes::UNAVAILABLE,
                "Password recovery is temporarily unavailable",
            ),
        );
    }

    if let Err(e) = state.password_reset.request_reset(&email).await {
        return error::internal("api auth: request password reset", e);
    }
    (
        StatusCode::ACCEPTED,
        Json(ForgotPasswordResponse { sent: true }),
    )
        .into_response()
}

/// Query string of `GET /api/v1/auth/reset-password`.
#[derive(Debug, Deserialize)]
pub struct ResetTokenQuery {
    #[serde(default)]
    pub token: String,
}

/// `GET /api/v1/auth/reset-password?token=...` → `200 {"valid":true}`.
///
/// Lets the reset screen reject an expired/used link before showing the form.
pub async fn validate_reset_token(
    State(state): State<AppState>,
    query: Result<Query<ResetTokenQuery>, QueryRejection>,
) -> Response {
    let Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => {
            return error::response(
                rejection.status(),
                ApiError::new(codes::INVALID_QUERY, rejection.body_text()),
            );
        }
    };
    let token = query.token.trim();
    if token.is_empty() {
        return field_error("token", "Required");
    }

    match state.password_reset.validate_token(token).await {
        Ok(_) => Json(ResetTokenResponse { valid: true }).into_response(),
        Err(ResetError::InvalidToken) => invalid_token(),
        Err(e) => error::internal("api auth: validate reset token", e),
    }
}

/// `POST /api/v1/auth/reset-password` → `204`.
///
/// The service re-checks the token, hashes the new password and wipes every
/// reset token and session of the user (single-use link, all devices signed
/// out). Field problems stay `422 fields`; a dead link is `400 invalid_token`.
pub async fn reset_password(
    State(state): State<AppState>,
    payload: Result<Json<ResetPasswordRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let mut fields = BTreeMap::new();
    let token = request.token.trim().to_string();
    if token.is_empty() {
        fields.insert("token".to_string(), "Required".to_string());
    }
    if request.password.is_empty() {
        fields.insert("password".to_string(), "Required".to_string());
    } else if request.password.chars().count() < 6 {
        fields.insert(
            "password".to_string(),
            "Must be at least 6 characters".to_string(),
        );
    }
    if request.confirm_password.is_empty() {
        fields.insert("confirm_password".to_string(), "Required".to_string());
    } else if request.password != request.confirm_password {
        fields.insert(
            "confirm_password".to_string(),
            "Passwords do not match".to_string(),
        );
    }
    if !fields.is_empty() {
        return validation(fields);
    }

    match state
        .password_reset
        .reset_password(&token, &request.password, &request.confirm_password)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(ResetError::InvalidToken) => invalid_token(),
        Err(ResetError::WeakPassword) => field_error("password", "Must be at least 6 characters"),
        Err(ResetError::PasswordMismatch) => {
            field_error("confirm_password", "Passwords do not match")
        }
        Err(e) => error::internal("api auth: reset password", e),
    }
}

/// `POST /api/v1/auth/logout` → `204` + cleared cookie.
///
/// Deletes the session server-side before clearing the cookie, so a captured
/// cookie cannot be replayed after logout.
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    _user: CurrentUser,
) -> Response {
    if let Some(token) = crate::utils::session_cookie(&headers)
        && let Err(e) = state.auth.logout(&token).await
    {
        tracing::warn!(error = %e, "api logout: failed to delete session");
    }

    let mut response = StatusCode::NO_CONTENT.into_response();
    crate::utils::set_set_cookie(&mut response, CLEAR_SESSION_COOKIE);
    response
}
