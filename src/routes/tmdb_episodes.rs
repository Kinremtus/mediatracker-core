//! Season rows built from stored episodes (`/media/{provider}/{id}/seasons`).

use uuid::Uuid;

use crate::app_state::AppState;

#[derive(Debug, Clone)]
pub struct TmdbSeasonRowData {
    pub season_number: i32,
    pub name: String,
    pub episode_count: i32,
    pub watched_count: i32,
    pub all_watched: bool,
}

pub(crate) fn season_name(season_number: i32) -> String {
    if season_number == 0 {
        "Спецматериалы".to_string()
    } else {
        format!("Сезон {}", season_number)
    }
}

pub(crate) async fn build_season_rows_from_db(
    state: &AppState,
    external_id: &str,
    user_id: Uuid,
) -> Vec<TmdbSeasonRowData> {
    let groups =
        crate::services::tmdb_episodes::get_season_group_counts(&state.db, external_id, user_id)
            .await
            .unwrap_or_else(|e| {
                tracing::error!(error = %e, "tmdb: failed to load season group counts");
                Vec::new()
            });

    let mut rows: Vec<TmdbSeasonRowData> = groups
        .into_iter()
        .filter(|(_, total, _)| *total > 0)
        .map(|(season_number, total, watched)| TmdbSeasonRowData {
            season_number,
            name: season_name(season_number),
            episode_count: total,
            watched_count: watched,
            all_watched: watched >= total,
        })
        .collect();

    rows.sort_by_key(|r| (r.season_number == 0, r.season_number));
    rows
}
