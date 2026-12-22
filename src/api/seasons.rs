//! Series seasons and episode progress: season list, season episodes, watched
//! toggles. Reads stored rows only; no live metadata fetch.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{
    ApiError, SeasonDto, SeasonEpisodesResponse, SeasonToggleResponse, SeasonsResponse,
    SetWatchedRequest, TmdbEpisodeDto, TmdbEpisodeToggleResponse, codes,
};

use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::routes::tmdb_episodes::TmdbSeasonRowData;
use crate::services::tmdb_episodes;

fn season_dto(row: &TmdbSeasonRowData) -> SeasonDto {
    SeasonDto {
        season_number: row.season_number,
        name: row.name.clone(),
        episode_count: row.episode_count,
        watched_count: row.watched_count,
        all_watched: row.all_watched,
    }
}

fn episode_dto(episode: &tmdb_episodes::TmdbStoredEpisode) -> TmdbEpisodeDto {
    TmdbEpisodeDto {
        season_number: episode.season_number,
        episode_number: episode.episode_number,
        title: episode.title.clone(),
        overview: episode.overview.clone(),
        still_path: episode.still_path.clone(),
        air_date: episode.air_date,
        duration_minutes: episode.duration_minutes,
        watched: episode.watched,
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

fn provider_error(provider: &str) -> Option<Response> {
    (provider != "tmdb")
        .then(|| field_error("provider", "Seasons are available for provider=tmdb only"))
}

fn path_rejection(rejection: PathRejection) -> Response {
    error::response(
        rejection.status(),
        ApiError::new(codes::INVALID_PATH, rejection.body_text()),
    )
}

fn season_number_error() -> Response {
    field_error("season", "Must be a non-negative season number")
}

/// `GET /api/v1/media/tmdb/{external_id}/seasons`.
pub async fn list(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Response {
    let Path((provider, external_id)) = match path {
        Ok(path) => path,
        Err(rejection) => return path_rejection(rejection),
    };
    if let Some(response) = provider_error(&provider) {
        return response;
    }

    let rows =
        crate::routes::tmdb_episodes::build_season_rows_from_db(&state, &external_id, user.id)
            .await;

    Json(SeasonsResponse {
        items: rows.iter().map(season_dto).collect(),
    })
    .into_response()
}

/// `GET /api/v1/media/tmdb/{external_id}/seasons/{season}/episodes`.
pub async fn episodes(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String, String)>, PathRejection>,
) -> Response {
    let Path((provider, external_id, raw_season)) = match path {
        Ok(path) => path,
        Err(rejection) => return path_rejection(rejection),
    };
    if let Some(response) = provider_error(&provider) {
        return response;
    }
    let season: i32 = match raw_season.parse() {
        Ok(season) if season >= 0 => season,
        _ => return season_number_error(),
    };

    let items = load_episodes(&state, user.id, &external_id, season).await;

    Json(SeasonEpisodesResponse {
        season_number: season,
        total: items.len(),
        items: items.iter().map(episode_dto).collect(),
    })
    .into_response()
}

/// `POST /api/v1/media/tmdb/{external_id}/seasons/{season}/watched`.
pub async fn set_season_watched(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String, String)>, PathRejection>,
    payload: Result<Json<SetWatchedRequest>, JsonRejection>,
) -> Response {
    let Path((provider, external_id, raw_season)) = match path {
        Ok(path) => path,
        Err(rejection) => return path_rejection(rejection),
    };
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };
    if let Some(response) = provider_error(&provider) {
        return response;
    }
    let season: i32 = match raw_season.parse() {
        Ok(season) if season >= 0 => season,
        _ => return season_number_error(),
    };

    if let Err(e) =
        tmdb_episodes::set_season_watched(&state.db, user.id, &external_id, season, request.watched)
            .await
    {
        return error::internal("api seasons: set season watched", e);
    }

    let watched = total_watched(&state, user.id, &external_id).await;
    let progress = sync_progress(&state, user.id, &external_id, watched).await;
    let season_dto = season_state(&state, user.id, &external_id, season).await;

    Json(SeasonToggleResponse {
        season: season_dto,
        watched,
        progress,
    })
    .into_response()
}

/// `POST /api/v1/media/tmdb/{external_id}/seasons/{season}/episodes/{episode}/watched`.
pub async fn set_episode_watched(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String, String, String)>, PathRejection>,
    payload: Result<Json<SetWatchedRequest>, JsonRejection>,
) -> Response {
    let Path((provider, external_id, raw_season, raw_episode)) = match path {
        Ok(path) => path,
        Err(rejection) => return path_rejection(rejection),
    };
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };
    if let Some(response) = provider_error(&provider) {
        return response;
    }
    let season: i32 = match raw_season.parse() {
        Ok(season) if season >= 0 => season,
        _ => return season_number_error(),
    };
    let episode: i32 = match raw_episode.parse() {
        Ok(episode) if episode > 0 => episode,
        _ => return field_error("episode", "Must be a positive episode number"),
    };

    if let Err(e) = tmdb_episodes::set_watched(
        &state.db,
        user.id,
        &external_id,
        season,
        episode,
        request.watched,
    )
    .await
    {
        return error::internal("api seasons: set episode watched", e);
    }

    let watched = total_watched(&state, user.id, &external_id).await;
    let progress = sync_progress(&state, user.id, &external_id, watched).await;
    let season_dto = season_state(&state, user.id, &external_id, season).await;

    let items = load_episodes(&state, user.id, &external_id, season).await;
    let Some(found) = items.iter().find(|item| item.episode_number == episode) else {
        return error::response(
            StatusCode::NOT_FOUND,
            ApiError::new(codes::NOT_FOUND, "Episode not found"),
        );
    };

    Json(TmdbEpisodeToggleResponse {
        episode: episode_dto(found),
        season: season_dto,
        watched,
        progress,
    })
    .into_response()
}

async fn load_episodes(
    state: &AppState,
    user_id: uuid::Uuid,
    external_id: &str,
    season: i32,
) -> Vec<tmdb_episodes::TmdbStoredEpisode> {
    tmdb_episodes::get_episodes(&state.db, external_id, season, user_id)
        .await
        .unwrap_or_else(|e| {
            tracing::error!(external_id, season, error = %e, "api seasons: load episodes failed");
            Vec::new()
        })
}

async fn total_watched(state: &AppState, user_id: uuid::Uuid, external_id: &str) -> i32 {
    tmdb_episodes::get_total_watched_episodes(&state.db, user_id, external_id)
        .await
        .unwrap_or(0)
}

/// Mirror the new total onto the tracking entry when the series is tracked.
async fn sync_progress(
    state: &AppState,
    user_id: uuid::Uuid,
    external_id: &str,
    watched: i32,
) -> Option<i32> {
    let media_id =
        match crate::services::chapters::lookup_media_id(&state.db, "tmdb", external_id).await {
            Ok(Some(media_id)) => media_id,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!(external_id, error = %e, "api seasons: media lookup failed");
                return None;
            }
        };
    match tmdb_episodes::set_progress_direct(&state.db, user_id, media_id, watched).await {
        Ok(progress) => progress,
        Err(e) => {
            tracing::warn!(external_id, error = %e, "api seasons: progress sync failed");
            None
        }
    }
}

async fn season_state(
    state: &AppState,
    user_id: uuid::Uuid,
    external_id: &str,
    season: i32,
) -> SeasonDto {
    let (episode_count, watched_count) =
        tmdb_episodes::get_season_counts(&state.db, external_id, season, user_id)
            .await
            .unwrap_or((0, 0));
    SeasonDto {
        season_number: season,
        name: crate::routes::tmdb_episodes::season_name(season),
        episode_count,
        watched_count,
        all_watched: episode_count > 0 && watched_count >= episode_count,
    }
}
