//! `GET /api/v1/stats`: the statistics page as raw data.
//!
//! Overview, raw activity days and per-title progress come straight from
//! `StatsService`; the handler only computes the percentage slice and totals.

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use chrono::Datelike;
use mediatracker_api_types::{
    ActivityDayDto, StatsOverviewDto, StatsResponse, StatusCountDto, TitleProgressDto,
};

use super::error;
use crate::app_state::AppState;
use crate::middleware::CurrentUser;

pub async fn stats(user: CurrentUser, State(state): State<AppState>) -> Response {
    let overview = match state.stats.get_overview(user.id).await {
        Ok(overview) => overview,
        Err(e) => return error::internal("api stats: overview", e),
    };
    let activity_by_day = match state.stats.get_activity_by_day(user.id).await {
        Ok(activity) => activity,
        Err(e) => return error::internal("api stats: activity", e),
    };
    let progress = match state.stats.get_title_progress(user.id).await {
        Ok(progress) => progress,
        Err(e) => return error::internal("api stats: progress", e),
    };

    let activity_total: i32 = activity_by_day.values().sum();
    let activity_year = chrono::Utc::now().year();

    let status_counts: Vec<StatusCountDto> = overview
        .status_counts
        .iter()
        .map(|slice| StatusCountDto {
            status: slice.status.clone(),
            count: slice.count,
            percentage: if overview.total_titles > 0 {
                (slice.count as f64 / overview.total_titles as f64 * 100.0) as i32
            } else {
                0
            },
        })
        .collect();

    let mut activity: Vec<ActivityDayDto> = activity_by_day
        .into_iter()
        .map(|(date, count)| ActivityDayDto { date, count })
        .collect();
    activity.sort_by_key(|day| day.date);

    Json(StatsResponse {
        overview: StatsOverviewDto {
            total_titles: overview.total_titles,
            completed_count: overview.completed_count,
            completion_rate: overview.completion_rate,
            top_category: overview.top_category,
            status_counts,
        },
        activity,
        activity_total,
        activity_year,
        progress: progress
            .into_iter()
            .map(|item| TitleProgressDto {
                id: item.id,
                title: item.title,
                progress: item.progress,
                episodes: item.episodes,
                status: item.status,
                percentage: item.percentage,
            })
            .collect(),
    })
    .into_response()
}
