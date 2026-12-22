//! `GET/PATCH/DELETE /api/v1/tracking`.
//!
//! All three sit on the existing services: the list reuses the HTML list's
//! query, the patch reuses `TrackingService::update_entry` (including its
//! episode/chapter progress sync), and the delete reuses `delete_entry`.
//! The only new logic is contract-level validation the HTML forms never
//! needed: a JSON client gets 422 for an unknown status instead of a 500 from
//! the database CHECK.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use mediatracker_api_types::{
    AddToTrackingRequest, ApiError, ManualAddRequest, TrackingListResponse, TrackingPatch, codes,
};
use serde::Deserialize;
use uuid::Uuid;

use super::dto;
use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::models::media_item::CreateMediaItem;
use crate::models::tracking_entry::UpdateTracking;

#[derive(Debug, Deserialize)]
pub struct TrackingQuery {
    pub status: Option<String>,
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    pub q: Option<String>,
}

/// `GET /api/v1/tracking?status=&type=&q=`.
///
/// Ordered by `updated_at` descending, like the HTML list. No pagination in
/// this slice.
pub async fn list(
    user: CurrentUser,
    State(state): State<AppState>,
    params: Result<Query<TrackingQuery>, QueryRejection>,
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

    let status = match checked_filter(
        params.status.as_deref(),
        crate::routes::tracking::all_status_keys(),
    ) {
        Ok(status) => status,
        Err(()) => return field_error("status", "Unknown status key"),
    };

    let media_types = crate::routes::tracking::manual_media_types();
    let media_type = match checked_filter(params.media_type.as_deref(), &media_types) {
        Ok(media_type) => media_type,
        Err(()) => return field_error("type", "Unknown media type key"),
    };

    let query = params
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let entries = match state
        .tracking
        .get_user_entries(user.id, status, media_type, query)
        .await
    {
        Ok(entries) => entries,
        Err(e) => return error::internal("api tracking: list", e),
    };

    let items = entries
        .iter()
        .map(|entry| dto::tracking_item(entry, None))
        .collect();
    Json(TrackingListResponse { items }).into_response()
}

/// `POST /api/v1/tracking` → `201` (new) or `200` (status changed) with the
/// tracking item.
///
/// The body names the title, not the whole media payload: the row is resolved
/// from local data (an existing `media_items` row) and `422` when the declared
/// `media_type` disagrees with the stored one. Re-adding an already tracked
/// title updates its status; the status code tells the two cases apart.
pub async fn create(
    user: CurrentUser,
    State(state): State<AppState>,
    payload: Result<Json<AddToTrackingRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let mut fields = BTreeMap::new();
    let provider = request.provider.trim();
    let external_id = request.external_id.trim();
    let media_type = request.media_type.trim();
    if provider.is_empty() {
        fields.insert("provider".to_string(), "Required".to_string());
    }
    if external_id.is_empty() {
        fields.insert("external_id".to_string(), "Required".to_string());
    }
    if !crate::routes::tracking::manual_media_types().contains(&media_type) {
        fields.insert(
            "media_type".to_string(),
            "Unknown media type key".to_string(),
        );
    }
    let status = request.status.as_deref().unwrap_or("planned").trim();
    if !crate::routes::tracking::all_status_keys().contains(&status) {
        fields.insert(
            "status".to_string(),
            "Unknown status key; expected one of: in_progress, completed, planned, dropped, paused"
                .to_string(),
        );
    }
    if !fields.is_empty() {
        return error::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
        );
    }

    let item = match super::find_local_media(&state, provider, external_id).await {
        Ok(Some(item)) => item,
        Ok(None) => {
            return error::response(
                StatusCode::NOT_FOUND,
                ApiError::new(codes::NOT_FOUND, "Media not found"),
            );
        }
        Err(e) => return error::internal("api tracking: find media", e),
    };
    if item.media_type != media_type {
        return field_error(
            "media_type",
            "Does not match the stored media type of this title",
        );
    }

    let already_tracked = match state
        .tracking
        .find_entry_by_media(user.id, provider, external_id)
        .await
    {
        Ok(found) => found.is_some(),
        Err(e) => return error::internal("api tracking: check existing entry", e),
    };

    let entry = match state.tracking.add_to_list(user.id, &item, status).await {
        Ok(entry) => entry,
        Err(e) => return error::internal("api tracking: add to list", e),
    };

    let entry_with_media = match state.tracking.get_entry_with_media(user.id, entry.id).await {
        Ok(Some(entry)) => entry,
        Ok(None) => return error::internal("api tracking: reload created entry", "missing row"),
        Err(e) => return error::internal("api tracking: reload created entry", e),
    };
    let row =
        crate::routes::tracking::progress_row_with_bonus(&state, user.id, &entry_with_media).await;
    let body = dto::tracking_item(&entry_with_media, Some((row.bonus_read, row.bonus_total)));
    let status_code = if already_tracked {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    (status_code, Json(body)).into_response()
}

/// `POST /api/v1/tracking/manual`: add a hand-entered title.
///
/// `provider = "manual"`, `external_id` is a fresh UUID. Metrics that do not
/// belong to the chosen media type are dropped, the same rule the HTML form
/// applies; a duplicate (same media type and title) is `409 conflict` with the
/// existing identity in the message.
pub async fn create_manual(
    user: CurrentUser,
    State(state): State<AppState>,
    payload: Result<Json<ManualAddRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    let title = request.title.trim().to_string();
    let media_type = request.media_type.trim().to_string();
    let status = request
        .status
        .as_deref()
        .unwrap_or("planned")
        .trim()
        .to_string();

    let mut fields = BTreeMap::new();
    if title.is_empty() {
        fields.insert("title".to_string(), "Required".to_string());
    } else if title.chars().count() > 500 {
        fields.insert(
            "title".to_string(),
            "Must be at most 500 characters".to_string(),
        );
    }
    if !crate::routes::tracking::manual_media_types().contains(&media_type.as_str()) {
        fields.insert(
            "media_type".to_string(),
            "Unknown media type key".to_string(),
        );
    }
    if !crate::routes::tracking::all_status_keys().contains(&status.as_str()) {
        fields.insert(
            "status".to_string(),
            "Unknown status key; expected one of: in_progress, completed, planned, dropped, paused"
                .to_string(),
        );
    }
    for (name, value) in [
        ("year", request.year.map(i32::from)),
        ("episodes", request.episodes),
        ("chapters", request.chapters),
        ("volumes", request.volumes),
        ("pages", request.pages),
        ("runtime_minutes", request.runtime_minutes),
        ("playtime_hours", request.playtime_hours),
    ] {
        if matches!(value, Some(v) if v < 0) {
            fields.insert(name.to_string(), "Must not be negative".to_string());
        }
    }
    if !fields.is_empty() {
        return error::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
        );
    }

    match state.tracking.find_duplicate(&media_type, &title).await {
        Ok(Some((provider, external_id))) => {
            return error::response(
                StatusCode::CONFLICT,
                ApiError::new(
                    codes::CONFLICT,
                    format!(
                        "A title with this name and type already exists: {provider}/{external_id}"
                    ),
                ),
            );
        }
        Ok(None) => {}
        Err(e) => return error::internal("api tracking: manual duplicate check", e),
    }

    let metric = |value: Option<i32>, name: &str| {
        value.filter(|_| crate::routes::tracking::manual_metric_relevant(&media_type, name))
    };
    let media = CreateMediaItem {
        provider: "manual".to_string(),
        external_id: Uuid::new_v4().to_string(),
        media_type: media_type.clone(),
        title: title.clone(),
        description: request.description.filter(|s| !s.trim().is_empty()),
        poster_url: request.poster_url.filter(|s| !s.trim().is_empty()),
        year: request.year,
        episodes: metric(request.episodes, "episodes"),
        chapters: metric(request.chapters, "chapters"),
        volumes: metric(request.volumes, "volumes"),
        pages: metric(request.pages, "pages"),
        runtime_minutes: metric(request.runtime_minutes, "runtime_minutes"),
        playtime_hours: metric(request.playtime_hours, "playtime_hours"),
        ..Default::default()
    };

    let entry = match state.tracking.add_to_list(user.id, &media, &status).await {
        Ok(entry) => entry,
        Err(e) => return error::internal("api tracking: manual add", e),
    };

    let entry_with_media = match state.tracking.get_entry_with_media(user.id, entry.id).await {
        Ok(Some(entry)) => entry,
        Ok(None) => return error::internal("api tracking: reload manual entry", "missing row"),
        Err(e) => return error::internal("api tracking: reload manual entry", e),
    };
    let row =
        crate::routes::tracking::progress_row_with_bonus(&state, user.id, &entry_with_media).await;
    (
        StatusCode::CREATED,
        Json(dto::tracking_item(
            &entry_with_media,
            Some((row.bonus_read, row.bonus_total)),
        )),
    )
        .into_response()
}

/// `PATCH /api/v1/tracking/{id}`.
///
/// `progress` and `increment` are mutually exclusive; `bonus_increment` is
/// exclusive with both, because the HTML path treats it as a separate action
/// and silently dropping the other fields would be a data-loss trap.
pub async fn patch(
    user: CurrentUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    payload: Result<Json<TrackingPatch>, JsonRejection>,
) -> Response {
    let Json(patch) = match payload {
        Ok(payload) => payload,
        Err(rejection) => return error::json_rejection(rejection),
    };

    if let Some(response) = validate_patch(&patch) {
        return response;
    }

    let entry_with_media = match state.tracking.get_entry_with_media(user.id, id).await {
        Ok(Some(entry)) => entry,
        Ok(None) => return not_found(),
        Err(e) => return error::internal("api tracking: load entry", e),
    };

    // Bonus chapters are a separate counter: step it and return the refreshed
    // row. `status`/`rating` never reach this branch (validation above).
    if let Some(delta) = patch.bonus_increment {
        if delta != 0
            && let Err(e) = crate::services::chapters::step_bonus_read(
                &state.db,
                user.id,
                &entry_with_media.media.provider,
                &entry_with_media.media.external_id,
                delta,
            )
            .await
        {
            return error::internal("api tracking: step bonus", e);
        }
        let row =
            crate::routes::tracking::progress_row_with_bonus(&state, user.id, &entry_with_media)
                .await;
        return Json(dto::tracking_item(
            &entry_with_media,
            Some((row.bonus_read, row.bonus_total)),
        ))
        .into_response();
    }

    let progress = match (patch.progress, patch.increment) {
        (Some(value), _) => Some(value),
        // Saturating: the client may send a huge delta, and an overflow panic
        // in debug would turn a bad request into a 500.
        (None, Some(delta)) => Some(entry_with_media.entry.progress.saturating_add(delta).max(0)),
        (None, None) => None,
    };

    let update = UpdateTracking {
        status: patch.status,
        rating: patch.rating,
        progress,
    };
    if let Err(e) = state.tracking.update_entry(id, user.id, &update).await {
        return error::internal("api tracking: update entry", e);
    }

    // Re-read instead of trusting the RETURNING row: `update_entry` also syncs
    // per-episode progress, and the card must show what the database has.
    let refreshed = match state.tracking.get_entry_with_media(user.id, id).await {
        Ok(Some(entry)) => entry,
        Ok(None) => return not_found(),
        Err(e) => return error::internal("api tracking: reload entry", e),
    };
    let row = crate::routes::tracking::progress_row_with_bonus(&state, user.id, &refreshed).await;
    Json(dto::tracking_item(
        &refreshed,
        Some((row.bonus_read, row.bonus_total)),
    ))
    .into_response()
}

/// `DELETE /api/v1/tracking/{id}` → `204`.
///
/// `delete_entry` is silent when nothing matched, so ownership is checked
/// first: a foreign or unknown id must be `404`, not a success.
pub async fn delete(
    user: CurrentUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Response {
    match state.tracking.get_entry_with_media(user.id, id).await {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(),
        Err(e) => return error::internal("api tracking: load entry", e),
    }

    if let Err(e) = state.tracking.delete_entry(id, user.id).await {
        return error::internal("api tracking: delete entry", e);
    }

    StatusCode::NO_CONTENT.into_response()
}

/// `Ok(Some(key))` for a registry key, `Ok(None)` for "all", `Err(())` for junk.
fn checked_filter<'a>(raw: Option<&'a str>, allowed: &[&str]) -> Result<Option<&'a str>, ()> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if allowed.contains(&value) => Ok(Some(value)),
        Some(_) => Err(()),
    }
}

fn validate_patch(patch: &TrackingPatch) -> Option<Response> {
    let mut fields = BTreeMap::new();

    if let Some(status) = &patch.status
        && !crate::routes::tracking::all_status_keys().contains(&status.as_str())
    {
        fields.insert(
            "status".to_string(),
            "Unknown status key; expected one of: in_progress, completed, planned, dropped, paused"
                .to_string(),
        );
    }
    if let Some(rating) = patch.rating
        && !(0.0..=10.0).contains(&rating)
    {
        fields.insert("rating".to_string(), "Must be between 0 and 10".to_string());
    }
    if let Some(progress) = patch.progress
        && progress < 0
    {
        fields.insert("progress".to_string(), "Must not be negative".to_string());
    }
    if patch.increment.is_some() && patch.progress.is_some() {
        fields.insert(
            "increment".to_string(),
            "Mutually exclusive with progress".to_string(),
        );
    }
    if patch.bonus_increment.is_some()
        && (patch.progress.is_some()
            || patch.increment.is_some()
            || patch.status.is_some()
            || patch.rating.is_some())
    {
        fields.insert(
            "bonus_increment".to_string(),
            "Must be the only field: bonus chapters are a separate counter and the other fields would be ignored".to_string(),
        );
    }

    if fields.is_empty() {
        let nothing_to_do = patch.status.is_none()
            && patch.rating.is_none()
            && patch.progress.is_none()
            && patch.increment.is_none()
            && patch.bonus_increment.is_none();
        if nothing_to_do {
            return Some(error::response(
                StatusCode::UNPROCESSABLE_ENTITY,
                ApiError::new(codes::VALIDATION, "No fields to update"),
            ));
        }
        return None;
    }

    Some(error::response(
        StatusCode::UNPROCESSABLE_ENTITY,
        ApiError::with_fields(codes::VALIDATION, "Invalid fields", fields),
    ))
}

fn field_error(field: &str, message: &str) -> Response {
    let mut fields = BTreeMap::new();
    fields.insert(field.to_string(), message.to_string());
    error::response(
        StatusCode::UNPROCESSABLE_ENTITY,
        ApiError::with_fields(codes::VALIDATION, "Invalid filter", fields),
    )
}

fn not_found() -> Response {
    error::response(
        StatusCode::NOT_FOUND,
        ApiError::new(codes::NOT_FOUND, "Tracking entry not found"),
    )
}
