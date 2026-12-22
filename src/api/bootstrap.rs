//! `GET /api/v1/bootstrap`: one response that covers a first paint.

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{BootstrapResponse, FeaturesDto, StatusCountsDto};

use super::dto;
use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;

pub async fn bootstrap(user: CurrentUser, State(state): State<AppState>) -> Response {
    let user_row = match state.auth.get_user_by_id(user.id).await {
        Ok(user_row) => user_row,
        Err(e) => return error::internal("api bootstrap: load user", e),
    };

    // Same counters every HTML page renders in the sidebar; the helper already
    // degrades to zeros instead of failing the request.
    let counts = crate::routes::home::get_sidebar_stats(&state, &user).await;

    Json(BootstrapResponse {
        user: dto::user_dto(&user_row),
        counts: StatusCountsDto {
            in_progress: counts.in_progress,
            completed: counts.completed,
            planned: counts.planned,
            dropped: counts.dropped,
            paused: counts.paused,
        },
        media_types: dto::media_type_keys(),
        statuses: dto::status_keys(),
        features: FeaturesDto {
            admin: dto::is_admin(&user.role),
            telegram: state.telegram.is_configured(),
        },
    })
    .into_response()
}
