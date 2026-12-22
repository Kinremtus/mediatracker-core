//! `GET /api/v1/media/{provider}/{external_id}/episodes` and
//! `POST .../episodes/{number}/watched`.
//!
//! Episodes live under the MAL key (`provider = "mal"`, `mal_id`), whichever
//! provider the user added the anime with, so both handlers resolve the MAL id
//! first. The list reads stored rows and can synthesize untitled rows from the
//! card's episode count; it never calls an external source.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{
    ApiError, EpisodeToggleResponse, EpisodesResponse, SetWatchedRequest, codes,
};

use super::{dto, error};
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::services::episodes;

pub async fn list(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Response {
    let Path((provider, external_id)) = match path {
        Ok(path) => path,
        Err(rejection) => {
            return error::response(
                rejection.status(),
                ApiError::new(codes::INVALID_PATH, rejection.body_text()),
            );
        }
    };

    let mal_id =
        crate::routes::media::resolve_mal_id(None, &provider, &external_id, &state.db).await;

    let mut items = match mal_id {
        Some(id) => load(&state, user.id, &provider, &external_id, id).await,
        None => Vec::new(),
    };

    // Last resort: synthesize rows from the card's episode count.
    if items.is_empty()
        && let Some(id) = mal_id
    {
        let hint = state
            .tracking
            .find_media_item(&provider, &external_id)
            .await
            .ok()
            .flatten()
            .and_then(|media| media.episodes);
        if let Some(count) = crate::routes::media::synthetic_episode_count(mal_id, &provider, hint)
        {
            if let Err(e) = episodes::store_synthetic_episodes(&state.db, id, count).await {
                tracing::warn!(mal_id = id, count, error = %e, "api episodes: synthetic store failed");
            }
            items = load(&state, user.id, &provider, &external_id, id).await;
        }
    }

    let watched = match mal_id {
        Some(id) => episodes::count_watched(&state.db, user.id, &provider, &external_id, id)
            .await
            .unwrap_or(0),
        None => 0,
    };

    Json(EpisodesResponse {
        total: items.len(),
        items: items.iter().map(dto::episode_dto).collect(),
        watched,
    })
    .into_response()
}

pub async fn set_watched(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String, String)>, PathRejection>,
    payload: Result<Json<SetWatchedRequest>, JsonRejection>,
) -> Response {
    let Path((provider, external_id, raw_number)) = match path {
        Ok(path) => path,
        Err(rejection) => {
            return error::response(
                rejection.status(),
                ApiError::new(codes::INVALID_PATH, rejection.body_text()),
            );
        }
    };
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let number: i32 = match raw_number.parse() {
        Ok(number) if number > 0 => number,
        _ => {
            return error::response(
                StatusCode::UNPROCESSABLE_ENTITY,
                ApiError::with_fields(
                    codes::VALIDATION,
                    "Invalid fields",
                    [(
                        "number".to_string(),
                        "Must be a positive episode number".to_string(),
                    )]
                    .into_iter()
                    .collect(),
                ),
            );
        }
    };

    let Some(mal_id) =
        crate::routes::media::resolve_mal_id(None, &provider, &external_id, &state.db).await
    else {
        return error::response(
            StatusCode::NOT_FOUND,
            ApiError::new(codes::NOT_FOUND, "No episode catalog for this title"),
        );
    };

    if let Err(e) = episodes::set_watched(
        &state.db,
        user.id,
        &provider,
        &external_id,
        mal_id,
        number,
        request.watched,
    )
    .await
    {
        return error::internal("api episodes: set watched", e);
    }

    let watched = episodes::count_watched(&state.db, user.id, &provider, &external_id, mal_id)
        .await
        .unwrap_or(0);

    // Mirror the new high-water mark onto the tracking entry when there is one.
    let progress = sync_progress(&state, user.id, &provider, &external_id, watched).await;

    let episode =
        match episodes::get_episode(&state.db, mal_id, number, user.id, &provider, &external_id)
            .await
        {
            Ok(Some(episode)) => dto::episode_dto(&episode),
            Ok(None) => {
                return error::response(
                    StatusCode::NOT_FOUND,
                    ApiError::new(codes::NOT_FOUND, "Episode not found"),
                );
            }
            Err(e) => return error::internal("api episodes: reload episode", e),
        };

    Json(EpisodeToggleResponse {
        episode,
        watched,
        progress,
    })
    .into_response()
}

async fn load(
    state: &AppState,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
    mal_id: i64,
) -> Vec<episodes::StoredEpisode> {
    episodes::get_episodes(
        &state.db,
        "mal",
        &mal_id.to_string(),
        user_id,
        provider,
        external_id,
    )
    .await
    .unwrap_or_else(|e| {
        tracing::error!(error = %e, "api episodes: load failed");
        Vec::new()
    })
}

async fn sync_progress(
    state: &AppState,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
    watched: i32,
) -> Option<i32> {
    let media_id =
        match crate::services::chapters::lookup_media_id(&state.db, provider, external_id).await {
            Ok(Some(media_id)) => media_id,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!(error = %e, "api episodes: media lookup for progress failed");
                return None;
            }
        };
    match episodes::update_progress_from_watched(&state.db, user_id, media_id, watched).await {
        Ok(progress) => progress,
        Err(e) => {
            tracing::warn!(error = %e, "api episodes: progress sync failed");
            None
        }
    }
}
