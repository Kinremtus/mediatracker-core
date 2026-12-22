use mediatracker::RouterLimiters;
use mediatracker::app_state::{AppState, build_pool};
use mediatracker::build_router;
use mediatracker::config::Config;
use mediatracker::services::cleanup;
use tokio_util::sync::CancellationToken;
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = Config::from_env()?;
    info!("Starting MediaTracker on {}:{}", config.host, config.port);

    let telegram_bot_token = std::env::var("TELEGRAM_BOT_TOKEN").unwrap_or_default();
    let resend_api_key = std::env::var("RESEND_API_KEY").unwrap_or_default();
    let email_from = std::env::var("EMAIL_FROM").unwrap_or_default();
    let app_base_url = std::env::var("APP_BASE_URL").unwrap_or_default();
    // Built SPA bundle (index.html + pkg/*); default matches the image layout.
    let spa_dir = std::env::var("SPA_DIR").unwrap_or_else(|_| "spa".to_string());

    let db = build_pool(&config.database_url).await?;
    let state = AppState::from_pool(
        db,
        &telegram_bot_token,
        &resend_api_key,
        &email_from,
        &app_base_url,
        &spa_dir,
    )
    .await?;
    info!("Database connected and migrations applied");

    let rate_limit_per_min: u32 = std::env::var("RATE_LIMIT_PER_MIN")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(10);

    // Retention sweeps for unbounded tables (sessions, reset tokens,
    // notification log, old calendar rows). One process should run this in
    // production: web replicas set BACKGROUND_LOOP_ENABLED=false.
    let cancel = CancellationToken::new();
    let cleanup_enabled = std::env::var("BACKGROUND_LOOP_ENABLED")
        .map(|v| v != "false" && v != "0")
        .unwrap_or(true);
    if cleanup_enabled {
        let cleanup_cancel = cancel.clone();
        let cleanup_db = state.db.clone();
        tokio::spawn(async move {
            cleanup::run_cleanup_loop(cleanup_db, cleanup_cancel).await;
        });
    } else {
        info!("BACKGROUND_LOOP_ENABLED=false: background cleanup disabled in this process");
    }

    let app = build_router(state, RouterLimiters::new(rate_limit_per_min));

    let serve_http = std::env::var("SERVE_HTTP")
        .map(|v| !matches!(v.trim(), "false" | "0" | "no"))
        .unwrap_or(true);

    if !serve_http {
        info!("SERVE_HTTP=false: HTTP server disabled; running background worker only");
        wait_for_shutdown().await;
        cancel.cancel();
        return Ok(());
    }

    let listener =
        tokio::net::TcpListener::bind(format!("{}:{}", config.host, config.port)).await?;
    info!("Server listening on {}:{}", config.host, config.port);
    let cancel_on_shutdown = cancel.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            wait_for_shutdown().await;
            cancel_on_shutdown.cancel();
        })
        .await?;

    Ok(())
}

/// Resolve when the process receives SIGTERM (k8s) or Ctrl-C.
async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await.ok();
}
