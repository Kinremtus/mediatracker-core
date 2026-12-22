//! `GET /api/v1/calendar?year=&month=&family=`: the release calendar.
//!
//! Reuses `ReleaseScheduleService::get_calendar_month`, the same view the
//! HTML page renders; this handler only reshapes it into JSON. Reads stored
//! schedule rows only and never calls an external source.

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{Datelike, Utc};
use mediatracker_api_types::{
    ApiError, CalendarEventDto, CalendarResponse, CalendarTabDto, CalendarWeekDto, codes,
};
use serde::Deserialize;

use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;
use crate::models::schedule::{CalendarEvent, CalendarEventKind, CalendarMonthView};

#[derive(Debug, Deserialize)]
pub struct CalendarQuery {
    pub year: Option<i32>,
    pub month: Option<u32>,
    pub family: Option<String>,
}

pub async fn calendar(
    user: CurrentUser,
    State(state): State<AppState>,
    params: Result<Query<CalendarQuery>, QueryRejection>,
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

    let now = Utc::now();
    let year = params.year.unwrap_or_else(|| now.year());
    let month = params.month.unwrap_or_else(|| now.month());

    let mut fields = std::collections::BTreeMap::new();
    if !(1970..=2100).contains(&year) {
        fields.insert(
            "year".to_string(),
            "Must be between 1970 and 2100".to_string(),
        );
    }
    if !(1..=12).contains(&month) {
        fields.insert("month".to_string(), "Must be between 1 and 12".to_string());
    }
    let requested_family = params.family.unwrap_or_default();
    let family = requested_family.trim().to_string();
    if !family.is_empty() && crate::services::search_families::family(&family).is_none() {
        fields.insert("family".to_string(), "Unknown family key".to_string());
    }
    if !fields.is_empty() {
        return error::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::with_fields(codes::VALIDATION, "Invalid calendar parameters", fields),
        );
    }

    let view = state
        .release_schedule
        .get_calendar_month(user.id, year, month, &family)
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = %e, "api calendar: load month failed");
            CalendarMonthView::default()
        });

    let body = CalendarResponse {
        year,
        month,
        family,
        tabs: view
            .family_tabs
            .iter()
            .map(|tab| CalendarTabDto {
                key: tab.key.to_string(),
                label: tab.label.clone(),
                count: tab.count,
                active: tab.active,
            })
            .collect(),
        weeks: view
            .weeks
            .iter()
            .map(|week| CalendarWeekDto {
                label: week.label.clone(),
                events: week.events.iter().map(event_dto).collect(),
            })
            .collect(),
        year_section: view.year_section.iter().map(event_dto).collect(),
        year_section_title: view.year_section_title,
        is_empty: view.is_empty,
    };

    Json(body).into_response()
}

fn event_dto(event: &CalendarEvent) -> CalendarEventDto {
    let (kind, season_number, episode_number) = match event.kind {
        CalendarEventKind::Episode {
            season_number,
            episode_number,
        } => ("episode", Some(season_number), Some(episode_number)),
        CalendarEventKind::Premiere => ("premiere", None, None),
    };
    CalendarEventDto {
        provider: event.provider.clone(),
        external_id: event.external_id.clone(),
        media_type: event.media_type.clone(),
        title: event.title.clone(),
        poster_url: event.poster_url.clone(),
        date: event.date,
        kind: kind.to_string(),
        season_number,
        episode_number,
        label: event.label(),
        family: event.family.to_string(),
        is_past: event.is_past,
    }
}
