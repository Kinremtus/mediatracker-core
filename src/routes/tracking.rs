//! Media-type/status registries and the progress-row helper shared with
//! `/api/v1/tracking` and `/api/v1/bootstrap`.

use uuid::Uuid;

use crate::app_state::AppState;
use crate::models::tracking_entry::TrackingEntryWithMedia;
use crate::routes::progress::ProgressRow;

/// Canonical media-type registry: `(key, icon, label)`.
pub(crate) fn get_all_media_types() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("anime", "▶", "Аниме"),
        ("manga", "📚", "Манга"),
        ("manhwa", "📚", "Манхва"),
        ("manhua", "📚", "Маньхуа"),
        ("novel", "📝", "Новеллы"),
        ("comic", "🦸", "Комиксы"),
        ("other-comics", "📚", "Другие комиксы"),
        ("movie", "🎥", "Фильмы"),
        ("series", "📺", "Сериалы"),
        ("dramas", "🎬", "Дорамы"),
        ("cartoons", "📺", "Мультсериалы"),
        ("animated-movies", "🎞", "Мультфильмы"),
        ("game", "🎮", "Игры"),
        ("book", "📖", "Книги"),
    ]
}

/// Media types accepted by manual add — derived from the canonical list.
pub(crate) fn manual_media_types() -> Vec<&'static str> {
    get_all_media_types()
        .into_iter()
        .map(|(key, _, _)| key)
        .collect()
}

/// Tracking statuses in display order.
pub(crate) fn all_status_keys() -> &'static [&'static str] {
    &["in_progress", "completed", "planned", "dropped", "paused"]
}

/// Whether a manual metric belongs to a media type; other metrics are dropped
/// by `POST /api/v1/tracking/manual`, the same rule the HTML form applied.
pub(crate) fn manual_metric_relevant(media_type: &str, metric: &str) -> bool {
    let types: &[&str] = match metric {
        "episodes" => &["anime", "series", "cartoons", "animated-movies"],
        "chapters" | "volumes" => &[
            "manga",
            "manhwa",
            "manhua",
            "novel",
            "comic",
            "other-comics",
        ],
        "pages" => &["book"],
        "runtime_minutes" => &["movie", "dramas"],
        "playtime_hours" => &["game"],
        _ => return false,
    };
    types.contains(&media_type)
}

/// `ProgressRow` plus the separate bonus-chapter counter. `from_entry` is sync
/// (no DB); the bonus counts live in `series_chapters`, so resolve them here.
pub(crate) async fn progress_row_with_bonus(
    state: &AppState,
    user_id: Uuid,
    ewm: &TrackingEntryWithMedia,
) -> ProgressRow {
    let row = ProgressRow::from_entry(ewm);
    if !row.has_progress {
        return row;
    }
    let (read, total) = crate::services::chapters::bonus_progress(
        &state.db,
        user_id,
        &ewm.media.provider,
        &ewm.media.external_id,
    )
    .await
    .unwrap_or((0, 0));
    row.with_bonus(read, total)
}
