//! Per-IP limiting for public auth/search API routes, with the JSON envelope
//! on `429` + `Retry-After`. The limiter itself is [`RateLimiter`].

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header::RETRY_AFTER};
use axum::middleware::Next;
use axum::response::Response;
use mediatracker_api_types::{ApiError, codes};

use crate::middleware::RateLimiter;

/// Reject over-limit requests with `429` + `Retry-After` + the JSON envelope.
pub async fn api_rate_limit_middleware(
    State(limiter): State<RateLimiter>,
    req: Request,
    next: Next,
) -> Response {
    // Same key derivation as the HTML limiter: `cf-connecting-ip`, then the
    // leftmost `x-forwarded-for`, else a single shared "unknown" bucket.
    let key = crate::utils::client_ip(req.headers(), None).unwrap_or_else(|| "unknown".to_string());

    if let Err(retry_after) = limiter.check(&key) {
        let secs = retry_after.as_secs().max(1);
        let mut response = super::error::response(
            StatusCode::TOO_MANY_REQUESTS,
            ApiError::new(codes::RATE_LIMITED, "Too many requests, retry later"),
        );
        if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
            response.headers_mut().insert(RETRY_AFTER, value);
        }
        return response;
    }

    next.run(req).await
}
