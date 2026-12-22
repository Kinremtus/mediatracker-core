//! HTTP helpers that remain part of the server surface: health check and the
//! pure helpers `/api/v1` handlers reuse.

/// Liveness/readiness endpoint. `src/main.rs` wires this exact function at
/// `/health`, so tests exercise the same handler the server serves.
pub async fn health_check() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({"status": "ok"}))
}

pub mod home;
pub mod media;
pub mod progress;
pub mod tmdb_episodes;
pub mod tracking;
