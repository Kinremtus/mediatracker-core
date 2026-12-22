pub mod api;
pub mod app_state;
pub mod config;
pub mod metrics;
pub mod middleware;
pub mod models;
pub mod routes;
pub mod services;
pub mod spa;
pub mod utils;

use std::time::Duration;

use axum::Router;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{get, post};

use crate::app_state::AppState;
use crate::middleware::rate_limit::RateLimiter;
use crate::middleware::security_headers::security_headers_middleware;
use crate::routes::health_check;

/// In-memory per-IP limiter the router needs.
///
/// It is per process, so the effective budget is `value * replicas`: the
/// number is read from the environment in `main.rs` rather than baked in here.
pub struct RouterLimiters {
    /// Brute-force budget for the `/api/v1/auth/*` flows.
    pub auth: RateLimiter,
}

impl RouterLimiters {
    pub fn new(auth_per_min: u32) -> Self {
        Self {
            auth: RateLimiter::new(auth_per_min, Duration::from_secs(60)),
        }
    }
}

/// Assemble the whole application router.
///
/// `main.rs` only builds dependencies and listens. Tests call this same
/// function, so the middleware order they exercise is the one production runs:
/// security headers → metrics → timeout → routes, with the auth middleware on
/// the protected trees and `/metrics` outside of all of it.
pub fn build_router(state: AppState, limiters: RouterLimiters) -> Router {
    let RouterLimiters { auth: auth_limiter } = limiters;

    // `/api/v1` is its own nested surface: public auth routes share the auth
    // limiter, the protected tree rejects with 401 JSON, and the 404 also
    // speaks JSON. Nesting keeps that fallback from leaking onto the SPA.
    let api_public_routes = Router::new()
        .route("/auth/login", post(api::auth::login))
        .route("/auth/register", post(api::auth::register))
        .route("/auth/forgot-password", post(api::auth::forgot_password))
        .route(
            "/auth/reset-password",
            get(api::auth::validate_reset_token).post(api::auth::reset_password),
        )
        .route_layer(from_fn_with_state(
            auth_limiter,
            api::rate_limit::api_rate_limit_middleware,
        ));

    let api_protected_routes = Router::new()
        .route("/bootstrap", get(api::bootstrap::bootstrap))
        .route("/auth/logout", post(api::auth::logout))
        .route("/me", get(api::account::me))
        .route("/calendar", get(api::calendar::calendar))
        .route("/stats", get(api::stats::stats))
        .route(
            "/settings",
            get(api::settings::get).patch(api::settings::patch),
        )
        .route("/settings/password", post(api::settings::change_password))
        .route("/settings/telegram", post(api::settings::set_telegram))
        .route(
            "/settings/telegram/test",
            post(api::settings::test_telegram),
        )
        .route("/account", axum::routing::delete(api::account::delete))
        .route("/tracking/manual", post(api::tracking::create_manual))
        .route(
            "/media/{provider}/{external_id}/seasons",
            get(api::seasons::list),
        )
        .route(
            "/media/{provider}/{external_id}/seasons/{season}/episodes",
            get(api::seasons::episodes),
        )
        .route(
            "/media/{provider}/{external_id}/seasons/{season}/watched",
            post(api::seasons::set_season_watched),
        )
        .route(
            "/media/{provider}/{external_id}/seasons/{season}/episodes/{episode}/watched",
            post(api::seasons::set_episode_watched),
        )
        .route(
            "/tracking",
            get(api::tracking::list).post(api::tracking::create),
        )
        .route(
            "/tracking/{id}",
            axum::routing::patch(api::tracking::patch).delete(api::tracking::delete),
        )
        .route(
            "/media/{provider}/{external_id}",
            get(api::media_card::media_card),
        )
        .route(
            "/media/{provider}/{external_id}/episodes",
            get(api::episodes::list),
        )
        .route(
            "/media/{provider}/{external_id}/episodes/{number}/watched",
            post(api::episodes::set_watched),
        )
        .route(
            "/media/{provider}/{external_id}/chapters",
            get(api::chapters::list),
        )
        .route(
            "/media/{provider}/{external_id}/chapters/{number}/read",
            post(api::chapters::set_read),
        )
        .route_layer(from_fn_with_state(state.clone(), api::api_auth_middleware));

    let api_routes = api_public_routes
        .merge(api_protected_routes)
        .fallback(api::not_found);

    // Metrics endpoint (without metrics middleware — recursive counting otherwise)
    let metrics_route = Router::new()
        .route("/metrics", get(metrics::metrics_handler))
        .with_state(state.metrics_handle.clone());

    let app = Router::new()
        .route("/health", get(health_check))
        .nest("/api/v1", api_routes)
        .fallback(crate::spa::serve)
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(90),
        ))
        .layer(from_fn(metrics::metrics_middleware))
        .layer(from_fn(security_headers_middleware))
        .with_state(state);

    // Combine: /metrics is not wrapped by the middleware layer
    Router::new().merge(metrics_route).merge(app)
}
