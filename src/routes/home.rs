//! Sidebar counters shared by `/api/v1/bootstrap`.

use serde::Serialize;

use crate::app_state::AppState;
use crate::middleware::CurrentUser;

#[derive(Serialize, Clone, Default)]
pub struct SidebarStats {
    pub in_progress: i32,
    pub completed: i32,
    pub planned: i32,
    pub dropped: i32,
    pub paused: i32,
    pub role: String,
}

/// Single source of truth for the sidebar counters: one query per status.
pub async fn get_sidebar_stats(state: &AppState, user: &CurrentUser) -> SidebarStats {
    let counts = state
        .tracking
        .get_status_counts(user.id)
        .await
        .unwrap_or_default();
    SidebarStats {
        in_progress: counts.in_progress,
        completed: counts.completed,
        planned: counts.planned,
        dropped: counts.dropped,
        paused: counts.paused,
        role: user.role.clone(),
    }
}
