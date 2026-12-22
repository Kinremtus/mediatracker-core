//! `GET /api/v1/media/{provider}/{external_id}?type=`: the media card.
//!
//! Read-only against local data: an existing `media_items` row. No live
//! provider fetch and no writes: a GET that talks to external providers and
//! writes chapter rows is a job, not a read.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{ApiError, ChapterCountsDto, MediaCardDto, codes};
use serde::Deserialize;

use super::{dto, error};
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::routes::progress::ProgressRow;

#[derive(Debug, Deserialize)]
pub struct MediaQuery {
    #[serde(rename = "type")]
    pub media_type: Option<String>,
}

pub async fn media_card(
    user: CurrentUser,
    State(state): State<AppState>,
    Path((provider, external_id)): Path<(String, String)>,
    params: Result<Query<MediaQuery>, QueryRejection>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(rejection) => {
            return error::response(
                rejection.status(),
                ApiError::new(codes::INVALID_QUERY, rejection.body_text()),
            );
        }
    };

    // `type` is required (no "movie" default). The stored row's own media_type
    // is authoritative once the row is found.
    let media_types = crate::routes::tracking::manual_media_types();
    let requested_type = params
        .media_type
        .as_deref()
        .map(str::trim)
        .unwrap_or_default();
    if !media_types.contains(&requested_type) {
        let mut fields = BTreeMap::new();
        fields.insert(
            "type".to_string(),
            "Required; one of the 14 media type keys".to_string(),
        );
        return error::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::with_fields(codes::VALIDATION, "Invalid media type", fields),
        );
    }

    let item = match super::find_local_media(&state, &provider, &external_id).await {
        Ok(Some(item)) => item,
        Ok(None) => {
            return error::response(
                StatusCode::NOT_FOUND,
                ApiError::new(codes::NOT_FOUND, "Media not found"),
            );
        }
        Err(e) => return error::internal("api media: find item", e),
    };

    let entry = match state
        .tracking
        .find_entry_by_media(user.id, &provider, &external_id)
        .await
    {
        Ok(Some((entry_id, _, _, _))) => {
            match state.tracking.get_entry_with_media(user.id, entry_id).await {
                Ok(Some(entry_with_media)) => Some(entry_with_media.entry),
                Ok(None) => None,
                Err(e) => return error::internal("api media: load entry", e),
            }
        }
        Ok(None) => None,
        Err(e) => return error::internal("api media: find entry", e),
    };

    // Row-based chapter counters and the effective total: saved chapter rows
    // raise a stale stored counter, while a manual count is ground truth.
    let chapter_type = crate::routes::media::is_chapter_type(&item.media_type);
    let (main_count, bonus_count) = if chapter_type {
        crate::routes::media::chapter_counts(&state.db, &provider, &external_id, &item.media_type)
            .await
    } else {
        (0, 0)
    };
    let manual = if main_count > 0 {
        crate::services::chapters::get_chapter_meta(&state.db, &provider, &external_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|(_, manual, _)| manual)
    } else {
        false
    };
    let total = crate::routes::media::effective_total_count(item.total_count(), main_count, manual);

    let (bonus_read, bonus_total) = if chapter_type {
        crate::services::chapters::bonus_progress(&state.db, user.id, &provider, &external_id)
            .await
            .unwrap_or((0, 0))
    } else {
        (0, 0)
    };

    let status_display = entry
        .as_ref()
        .map(|entry| entry.status.clone())
        .unwrap_or_else(|| "in_progress".to_string());
    let row = ProgressRow::compute(
        entry.as_ref().map(|entry| entry.id).unwrap_or_default(),
        &item.media_type,
        total,
        item.progress_unit_ru(),
        entry.as_ref().map(|entry| entry.progress),
        status_display,
    )
    .with_bonus(bonus_read, bonus_total);

    Json(MediaCardDto {
        media: dto::media_card_media_dto(&item),
        tracking: entry.as_ref().map(dto::tracking_entry_dto),
        progress: dto::progress_dto(&row, total),
        bonus: chapter_type.then(|| dto::bonus_dto(&row)),
        chapter_counts: chapter_type.then(|| ChapterCountsDto {
            main: i32::try_from(main_count).unwrap_or(i32::MAX),
            bonus: i32::try_from(bonus_count).unwrap_or(i32::MAX),
        }),
    })
    .into_response()
}
