//! JSON `/api/v1` surface — the only data API of the server.
//!
//! Handlers expose the services over one contract: a single error envelope,
//! `401` JSON responses (no redirects), `422` with field names, and `429` with
//! `Retry-After`. The browser SPA is served separately by [`crate::spa`].

pub mod account;
pub mod auth;
pub mod bootstrap;
pub mod calendar;
pub mod chapters;
mod dto;
pub mod episodes;
mod error;
pub mod media_card;
pub(crate) mod rate_limit;
pub mod seasons;
pub mod settings;
pub mod stats;
pub mod tracking;

pub(crate) use error::not_found;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;

use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::models::media_item::CreateMediaItem;

/// Resolve a title from local data only: a `media_items` row stored by a
/// manual add or by an earlier run. `None` means the server has never seen
/// this title; callers decide between 404 and an error.
pub(crate) async fn find_local_media(
    state: &AppState,
    provider: &str,
    external_id: &str,
) -> Result<Option<CreateMediaItem>, anyhow::Error> {
    if let Some(item) = state
        .tracking
        .find_media_item(provider, external_id)
        .await?
    {
        return Ok(Some(CreateMediaItem::from(item)));
    }
    Ok(None)
}

/// Authenticate `/api/v1` requests with the `session_id` cookie, rejecting
/// with `401` JSON on a missing/unknown/expired session.
///
/// A redirect would be worse than useless for a JSON client: `fetch` follows
/// it, receives HTML with `200 OK` and treats it as data.
pub async fn api_auth_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(token) = crate::utils::session_cookie(req.headers()) else {
        return error::unauthorized();
    };

    let session = match state.auth.get_session(&token).await {
        Ok(session) => session,
        Err(e) => {
            // Unknown or expired tokens are the routine unauthenticated path
            // (a client polling before login), so keep it at debug level.
            tracing::debug!(error = %e, "api: session rejected");
            return error::unauthorized();
        }
    };

    let user = match state.auth.get_user_by_id(session.user_id).await {
        Ok(user) => user,
        Err(e) => {
            tracing::warn!(error = %e, "api: session user lookup failed");
            return error::unauthorized();
        }
    };

    req.extensions_mut().insert(CurrentUser {
        id: user.id,
        username: user.username,
        role: user.role,
        default_search_type: user.default_search_type,
    });
    next.run(req).await
}
