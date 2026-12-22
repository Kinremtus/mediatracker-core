use std::time::Duration;

/// Shared outbound HTTP client for notifications and mail delivery.
///
/// `connect_timeout` bounds TCP/TLS setup and `timeout` bounds the whole
/// request, so an unreachable third-party API cannot pin a worker forever.
pub fn http_client() -> reqwest::Client {
    match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("mediatracker/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(client) => client,
        Err(e) => {
            tracing::error!(error = %e, "failed to build HTTP client; using default");
            reqwest::Client::new()
        }
    }
}

/// Strip the URL from a reqwest error before it reaches a log line: outbound
/// URLs carry credentials (the Telegram bot token in the path).
pub fn url_free(error: reqwest::Error) -> reqwest::Error {
    error.without_url()
}
