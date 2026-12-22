use axum::{
    Router,
    body::Body,
    http::{
        HeaderName, Request, StatusCode,
        header::{
            CONTENT_SECURITY_POLICY, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
        },
    },
    middleware::from_fn,
    routing::get,
};
use mediatracker::middleware::security_headers::{
    CONTENT_SECURITY_POLICY_VALUE, security_headers_middleware,
};
use tower::ServiceExt;

async fn ok() -> &'static str {
    "ok"
}

/// Every response must carry the security headers that used to come from
/// `nginx.conf` (which is not used in k3s).
#[tokio::test]
async fn security_headers_are_present() {
    let app = Router::new()
        .route("/", get(ok))
        .layer(from_fn(security_headers_middleware));

    let response = app
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(
        headers.get(CONTENT_SECURITY_POLICY).unwrap(),
        CONTENT_SECURITY_POLICY_VALUE
    );
    assert_eq!(headers.get(X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff");
    assert_eq!(headers.get(X_FRAME_OPTIONS).unwrap(), "DENY");
    assert_eq!(
        headers.get(REFERRER_POLICY).unwrap(),
        "strict-origin-when-cross-origin"
    );
    assert!(
        headers.contains_key(HeaderName::from_static("permissions-policy")),
        "Permissions-Policy must be present"
    );
}
