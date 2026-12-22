//! `GET /api/v1/media/{provider}/{external_id}/chapters` and
//! `POST .../chapters/{number}/read`.
//!
//! Toggling keeps the bulk-fill semantics of the HTML drawer (`set_read`:
//! read N marks 1..N, unread N unmarks N..max) and syncs the high-water mark
//! onto the tracking entry when the user tracks the title.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{
    ApiError, ChapterToggleResponse, ChaptersResponse, SetReadRequest, codes,
};

use super::{dto, error};
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::services::chapters;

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

    let items = match chapters::get_chapters(&state.db, &provider, &external_id, user.id).await {
        Ok(items) => items,
        Err(e) => return error::internal("api chapters: list", e),
    };
    let read = chapters::count_read(&state.db, user.id, &provider, &external_id)
        .await
        .unwrap_or(0);
    let progress = current_progress(&state, user.id, &provider, &external_id).await;

    let main_total = items.iter().filter(|chapter| !chapter.is_bonus).count() as i32;
    let bonus_total = items.iter().filter(|chapter| chapter.is_bonus).count() as i32;

    Json(ChaptersResponse {
        items: items.iter().map(dto::chapter_dto).collect(),
        read,
        main_total,
        bonus_total,
        progress,
    })
    .into_response()
}

pub async fn set_read(
    user: CurrentUser,
    State(state): State<AppState>,
    path: Result<Path<(String, String, String)>, PathRejection>,
    payload: Result<Json<SetReadRequest>, JsonRejection>,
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

    // Negative numbers are bonus rows' storage keys; any integer is allowed.
    let number: i32 = match raw_number.parse() {
        Ok(number) => number,
        Err(_) => {
            return error::response(
                StatusCode::UNPROCESSABLE_ENTITY,
                ApiError::with_fields(
                    codes::VALIDATION,
                    "Invalid fields",
                    [("number".to_string(), "Must be a chapter number".to_string())]
                        .into_iter()
                        .collect(),
                ),
            );
        }
    };

    if let Err(e) = chapters::set_read(
        &state.db,
        user.id,
        &provider,
        &external_id,
        number,
        request.read,
    )
    .await
    {
        return error::internal("api chapters: set read", e);
    }

    let read = chapters::count_read(&state.db, user.id, &provider, &external_id)
        .await
        .unwrap_or(0);

    if let Ok(Some(media_id)) = chapters::lookup_media_id(&state.db, &provider, &external_id).await
        && let Err(e) =
            chapters::update_progress_from_read(&state.db, user.id, media_id, read).await
    {
        tracing::warn!(error = %e, "api chapters: progress sync failed");
    }

    let progress = current_progress(&state, user.id, &provider, &external_id).await;

    let chapter =
        match chapters::get_chapter(&state.db, &provider, &external_id, number, user.id).await {
            Ok(Some(chapter)) => dto::chapter_dto(&chapter),
            Ok(None) => {
                return error::response(
                    StatusCode::NOT_FOUND,
                    ApiError::new(codes::NOT_FOUND, "Chapter not found"),
                );
            }
            Err(e) => return error::internal("api chapters: reload chapter", e),
        };

    Json(ChapterToggleResponse {
        chapter,
        read,
        progress,
    })
    .into_response()
}

async fn current_progress(
    state: &AppState,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
) -> Option<i32> {
    state
        .tracking
        .find_entry_by_media(user_id, provider, external_id)
        .await
        .ok()
        .flatten()
        .map(|(_, _, progress, _)| progress)
}
