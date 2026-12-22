//! Contract tests for the `/api/v1` surface.
//!
//! Phase 0 pins auth and bootstrap; the tracking slice pins the list, the
//! patch and the delete. Everything runs against the real router
//! (`mediatracker::build_router`) and a real Postgres from the shared harness,
//! with a `sessions` row inserted for a known token instead of the
//! `Extension(CurrentUser)` shortcut the HTML route tests use. That means the
//! auth middleware, the cookie parsing and the error envelope are all on the
//! path under test.
//!
//! What is pinned here, per endpoint: status code, `Content-Type`, the JSON
//! body (deserialized into the shared wire types, so a renamed or dropped field
//! fails the test), and `Set-Cookie` where auth changes state.

mod common;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use mediatracker::models::user::CreateUser;
use mediatracker::services::auth::hash_token;
use mediatracker::{RouterLimiters, build_router};
use mediatracker_api_types::{
    ApiErrorResponse, BootstrapResponse, CalendarResponse, ChapterToggleResponse, ChaptersResponse,
    EpisodeToggleResponse, EpisodesResponse, ForgotPasswordResponse, LoginRequest,
    ResetTokenResponse, SeasonEpisodesResponse, SeasonToggleResponse, SettingsResponse,
    StatsResponse, TelegramTestResponse, TmdbEpisodeToggleResponse, TrackingItemDto,
    TrackingListResponse, UserResponse, codes,
};
use serde::de::DeserializeOwned;
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "correct-horse-battery-staple";
/// The raw token the tests plant in `sessions`; only its sha256 is stored.
const TOKEN: &str = "0f0e0d0c-0b0a-4908-8706-050403020100";
/// A second session, for the ownership-scoping tests.
const TOKEN_B: &str = "1a2b3c4d-5e6f-4708-9a0b-1c2d3e4f5061";

fn router(ctx: &common::TestContext) -> Router {
    build_router(ctx.state.clone(), RouterLimiters::new(10))
}

async fn seed_user(ctx: &common::TestContext, username: &str) -> Uuid {
    let user = ctx
        .state
        .auth
        .register(&CreateUser {
            username: username.to_string(),
            email: format!("{username}@example.com"),
            password: PASSWORD.to_string(),
        })
        .await
        .expect("register the test user through the real service");
    user.id
}

async fn seed_session(ctx: &common::TestContext, user_id: Uuid, raw_token: &str) {
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, expires_at) \
         VALUES ($1, $2, NOW() + INTERVAL '30 days')",
    )
    .bind(user_id)
    .bind(hash_token(raw_token))
    .execute(&ctx.pool)
    .await
    .expect("insert a session with a known token");
}

fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("build a GET request")
}

fn get_with_cookie(uri: &str, raw_token: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .header(header::COOKIE, format!("session_id={raw_token}"))
        .body(Body::empty())
        .expect("build an authenticated GET request")
}

fn post_json(uri: &str, body: &impl serde::Serialize) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(body).expect("serialize the body"),
        ))
        .expect("build a JSON POST request")
}

fn with_cookie(request: Request<Body>, raw_token: &str) -> Request<Body> {
    let (mut parts, body) = request.into_parts();
    parts.headers.insert(
        header::COOKIE,
        format!("session_id={raw_token}")
            .parse()
            .expect("a valid Cookie header"),
    );
    Request::from_parts(parts, body)
}

fn patch_json(uri: &str, body: &impl serde::Serialize) -> Request<Body> {
    Request::builder()
        .method("PATCH")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(body).expect("serialize the body"),
        ))
        .expect("build a JSON PATCH request")
}

fn delete(uri: &str) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(uri)
        .body(Body::empty())
        .expect("build a DELETE request")
}

/// Insert a media row through SQL (the API has no create-media endpoint yet)
/// and return its id. `total` fills `episodes` for anime/series, `chapters`
/// for everything else, so a progress row has a total to render.
async fn seed_media(
    ctx: &common::TestContext,
    provider: &str,
    external_id: &str,
    media_type: &str,
    title: &str,
    total: Option<i32>,
) -> Uuid {
    let (episodes, chapters) = if matches!(media_type, "anime" | "series") {
        (total, None)
    } else {
        (None, total)
    };
    sqlx::query_scalar(
        "INSERT INTO media_items (provider, external_id, media_type, title, episodes, chapters) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(provider)
    .bind(external_id)
    .bind(media_type)
    .bind(title)
    .bind(episodes)
    .bind(chapters)
    .fetch_one(&ctx.pool)
    .await
    .expect("seed a media item")
}

async fn seed_entry(
    ctx: &common::TestContext,
    user_id: Uuid,
    media_id: Uuid,
    status: &str,
    progress: i32,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tracking_entries (user_id, media_id, status, progress) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(user_id)
    .bind(media_id)
    .bind(status)
    .bind(progress)
    .fetch_one(&ctx.pool)
    .await
    .expect("seed a tracking entry")
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "body is not the expected JSON ({e}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    fn error(&self) -> ApiErrorResponse {
        self.json()
    }

    fn content_type(&self) -> &str {
        self.headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
    }

    fn set_cookie(&self) -> &str {
        self.headers
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_else(|| panic!("expected a Set-Cookie header, got {:?}", self.headers))
    }

    /// A JSON API must never answer with a redirect: a client that follows one
    /// ends up with HTML and a `200`.
    fn assert_no_redirect(&self) {
        assert!(
            !self.headers.contains_key(header::LOCATION),
            "JSON endpoints must not redirect, got {:?}",
            self.headers
        );
    }
}

async fn send(app: &Router, request: Request<Body>) -> Reply {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the router returns a response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read the response body")
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

#[tokio::test]
async fn bootstrap_requires_a_session() {
    let ctx = common::TestContext::new().await;

    let reply = send(&router(&ctx), get("/api/v1/bootstrap")).await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    reply.assert_no_redirect();
    assert!(
        reply.content_type().starts_with("application/json"),
        "401 must be JSON, got {:?}",
        reply.content_type()
    );
    assert_eq!(reply.error().error.code, codes::UNAUTHORIZED);
}

#[tokio::test]
async fn bootstrap_returns_the_user_registries_and_counts() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "bootstrap-user").await;
    seed_session(&ctx, user_id, TOKEN).await;

    sqlx::query(
        "INSERT INTO media_items (provider, external_id, media_type, title) \
         VALUES ('api-test', 'bootstrap-anime', 'anime', 'Bootstrap Test')",
    )
    .execute(&ctx.pool)
    .await
    .expect("seed a media item");
    sqlx::query(
        "INSERT INTO tracking_entries (user_id, media_id, status) \
         SELECT $1, id, 'in_progress' FROM media_items \
         WHERE provider = 'api-test' AND external_id = 'bootstrap-anime'",
    )
    .bind(user_id)
    .execute(&ctx.pool)
    .await
    .expect("seed a tracking entry");

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/bootstrap", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let body: BootstrapResponse = reply.json();
    assert_eq!(body.user.id, user_id);
    assert_eq!(body.user.username, "bootstrap-user");
    assert_eq!(body.user.email, "bootstrap-user@example.com");
    assert_eq!(body.user.role, "user");
    assert_eq!(body.user.default_search_type, None);
    // The seeded entry is the only one, so a swapped counter would show here.
    assert_eq!(body.counts.in_progress, 1);
    assert_eq!(body.counts.completed, 0);
    assert_eq!(body.counts.planned, 0);
    assert_eq!(body.counts.dropped, 0);
    assert_eq!(body.counts.paused, 0);
    // Registry comes from the same lists the HTML pages render: plain keys, in
    // the order the pages show them.
    assert_eq!(
        body.media_types,
        vec![
            "anime",
            "manga",
            "manhwa",
            "manhua",
            "novel",
            "comic",
            "other-comics",
            "movie",
            "series",
            "dramas",
            "cartoons",
            "animated-movies",
            "game",
            "book",
        ]
    );
    assert_eq!(
        body.statuses,
        vec!["in_progress", "completed", "planned", "dropped", "paused"]
    );
    assert!(!body.features.admin);
    assert!(
        !body.features.telegram,
        "no bot token is configured in tests"
    );

    // The same body must still parse as the struct the client ships; an unset
    // `default_search_type` is omitted, so the client's `default` applies.
    let parsed: client_contract::Bootstrap = reply.json();
    assert_eq!(parsed.user.default_search_type, "");
    assert_eq!(parsed.media_types.len(), 14);
}

#[tokio::test]
async fn bootstrap_flags_an_admin_session() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "admin-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    sqlx::query("UPDATE users SET role = 'admin' WHERE id = $1")
        .bind(user_id)
        .execute(&ctx.pool)
        .await
        .expect("promote the test user");

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/bootstrap", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    let body: BootstrapResponse = reply.json();
    assert_eq!(body.user.role, "admin");
    assert!(
        body.features.admin,
        "admin role must unlock the admin panel"
    );
}

#[tokio::test]
async fn me_returns_the_session_owner() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "me-user").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/me", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let body: UserResponse = reply.json();
    assert_eq!(body.user.id, user_id);
    assert_eq!(body.user.username, "me-user");
}

#[tokio::test]
async fn me_with_an_unknown_token_is_401_json() {
    let ctx = common::TestContext::new().await;

    let reply = send(
        &router(&ctx),
        get_with_cookie("/api/v1/me", "not-a-real-session-token"),
    )
    .await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    reply.assert_no_redirect();
    assert_eq!(reply.error().error.code, codes::UNAUTHORIZED);
}

#[tokio::test]
async fn login_sets_the_html_cookie_and_returns_the_user() {
    let ctx = common::TestContext::new().await;
    seed_user(&ctx, "login-user").await;
    let app = router(&ctx);

    let reply = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "login-user".to_string(),
                password: PASSWORD.to_string(),
            },
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let body: UserResponse = reply.json();
    assert_eq!(body.user.username, "login-user");

    // Same attributes as the HTML login in `routes::auth::post_login`: a
    // browser must treat both cookies identically.
    let cookie = reply.set_cookie().to_string();
    assert!(cookie.starts_with("session_id="), "got {cookie}");
    assert!(cookie.contains("Path=/"), "got {cookie}");
    assert!(cookie.contains("HttpOnly"), "got {cookie}");
    assert!(cookie.contains("Secure"), "got {cookie}");
    assert!(cookie.contains("SameSite=Lax"), "got {cookie}");
    assert!(cookie.contains("Max-Age=2592000"), "got {cookie}");

    // The cookie the login handed out authenticates the next request.
    let token = cookie
        .split(';')
        .next()
        .and_then(|pair| pair.strip_prefix("session_id="))
        .expect("a session_id value in the cookie");
    let me = send(&app, get_with_cookie("/api/v1/me", token)).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json::<UserResponse>().user.username, "login-user");
}

#[tokio::test]
async fn login_rejects_a_wrong_password_without_a_cookie() {
    let ctx = common::TestContext::new().await;
    seed_user(&ctx, "wrong-pass-user").await;

    let reply = send(
        &router(&ctx),
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "wrong-pass-user".to_string(),
                password: "definitely-not-it".to_string(),
            },
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(
        !reply.headers.contains_key(header::SET_COOKIE),
        "a failed login must not set a session cookie"
    );
    let error = reply.error().error;
    assert_eq!(error.code, codes::INVALID_CREDENTIALS);
    // Non-enumerable: the message never says whether the user exists.
    assert_eq!(error.message, "Invalid credentials");
}

#[tokio::test]
async fn login_rejects_blank_credentials_with_field_errors() {
    let ctx = common::TestContext::new().await;

    let reply = send(
        &router(&ctx),
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "   ".to_string(),
                password: String::new(),
            },
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let error = reply.error().error;
    assert_eq!(error.code, codes::VALIDATION);
    let fields = error.fields.expect("422 must name the offending fields");
    assert!(fields.contains_key("username"), "got {fields:?}");
    assert!(fields.contains_key("password"), "got {fields:?}");
}

#[tokio::test]
async fn login_rejects_a_body_that_does_not_match_the_shape() {
    let ctx = common::TestContext::new().await;

    // `password` is missing, so serde rejects the body before any lookup.
    let reply = send(
        &router(&ctx),
        post_json(
            "/api/v1/auth/login",
            &serde_json::json!({ "username": "someone" }),
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply.error().error.code, codes::VALIDATION);
}

#[tokio::test]
async fn login_requires_a_json_content_type() {
    let ctx = common::TestContext::new().await;

    let reply = send(
        &router(&ctx),
        Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("username=a&password=b"))
            .expect("build a form POST request"),
    )
    .await;

    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(reply.error().error.code, codes::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn logout_returns_204_clears_the_cookie_and_kills_the_session() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "logout-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let reply = send(
        &app,
        with_cookie(post_json("/api/v1/auth/logout", &()), TOKEN),
    )
    .await;

    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    let cookie = reply.set_cookie();
    assert!(cookie.starts_with("session_id=;"), "got {cookie}");
    assert!(cookie.contains("Max-Age=0"), "got {cookie}");
    assert!(cookie.contains("HttpOnly"), "got {cookie}");

    // Clearing the cookie is not enough: the row must be gone server-side.
    let me = send(&app, get_with_cookie("/api/v1/me", TOKEN)).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn every_protected_api_endpoint_answers_401_without_a_redirect() {
    let ctx = common::TestContext::new().await;
    let app = router(&ctx);

    let requests = [
        get("/api/v1/bootstrap"),
        get("/api/v1/me"),
        Request::builder()
            .method("POST")
            .uri("/api/v1/auth/logout")
            .body(Body::empty())
            .expect("build a logout request"),
        get("/api/v1/tracking"),
        get("/api/v1/calendar"),
    ];

    for request in requests {
        let uri = request.uri().to_string();
        let method = request.method().clone();
        let reply = send(&app, request).await;
        assert_eq!(
            reply.status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} must be 401"
        );
        reply.assert_no_redirect();
        assert_eq!(reply.error().error.code, codes::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn unknown_api_paths_are_404_not_html_redirects() {
    let ctx = common::TestContext::new().await;

    let reply = send(&router(&ctx), get("/api/v1/does-not-exist")).await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    reply.assert_no_redirect();
}

fn spa_fixture_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mediatracker-spa-{label}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("pkg")).expect("create spa fixture dir");
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>MediaTracker SPA</title>",
    )
    .expect("write index fixture");
    std::fs::write(dir.join("pkg/app.js"), "console.log('ok');").expect("write js fixture");
    std::fs::write(dir.join("pkg/app.wasm"), b"\0asm\x01\0\0\0").expect("write wasm fixture");
    dir
}

#[tokio::test]
async fn spa_hosting_serves_bundle_with_fallback_and_safe_paths() {
    let ctx = common::TestContext::new().await;
    let dir = spa_fixture_dir("serve");
    let mut state = ctx.state.clone();
    state.spa_dir = dir.clone();
    let app = build_router(state, RouterLimiters::new(10));

    let root = send(&app, get("/")).await;
    assert_eq!(root.status, StatusCode::OK);
    assert_eq!(root.content_type(), "text/html; charset=utf-8");
    assert!(String::from_utf8_lossy(&root.body).contains("MediaTracker SPA"));
    assert_eq!(
        root.headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let etag = root
        .headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("index has an ETag")
        .to_string();
    assert!(
        root.headers.contains_key(header::CONTENT_SECURITY_POLICY),
        "security headers cover the SPA fallback"
    );

    // Client-side routes fall back to index.html, query string or not.
    for uri in [
        "/tracking/manual",
        "/register?x=1",
        "/reset-password?token=abc",
    ] {
        let reply = send(&app, get(uri)).await;
        assert_eq!(reply.status, StatusCode::OK, "{uri}");
        assert!(
            String::from_utf8_lossy(&reply.body).contains("MediaTracker SPA"),
            "{uri}"
        );
    }

    // Real bundle files keep their MIME types and conditional revalidation.
    let js = send(&app, get("/pkg/app.js")).await;
    assert_eq!(js.status, StatusCode::OK);
    assert_eq!(js.content_type(), "text/javascript; charset=utf-8");
    assert_eq!(js.body, b"console.log('ok');");
    let wasm = send(&app, get("/pkg/app.wasm")).await;
    assert_eq!(wasm.status, StatusCode::OK);
    assert_eq!(wasm.content_type(), "application/wasm");
    assert_eq!(wasm.body, b"\0asm\x01\0\0\0");

    let head = send(
        &app,
        Request::builder()
            .method("HEAD")
            .uri("/pkg/app.js")
            .body(Body::empty())
            .expect("HEAD request"),
    )
    .await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    assert_eq!(
        head.headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some("18")
    );

    let cached = send(
        &app,
        Request::builder()
            .uri("/")
            .header(header::IF_NONE_MATCH, etag)
            .body(Body::empty())
            .expect("conditional request"),
    )
    .await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
    assert!(cached.body.is_empty());

    // Missing assets, traversal and non-GET stay errors, never index.html.
    let missing = send(&app, get("/pkg/missing.js")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(!String::from_utf8_lossy(&missing.body).contains("MediaTracker SPA"));

    for uri in ["/%2e%2e/Cargo.toml", "/pkg/%2e%2e/%2e%2e/Cargo.toml"] {
        let reply = send(&app, get(uri)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
    }

    let old_api = send(&app, get("/api/some-old-html-route")).await;
    assert_eq!(old_api.status, StatusCode::NOT_FOUND);
    assert_eq!(old_api.error().error.code, codes::NOT_FOUND);

    let post = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/tracking")
            .body(Body::empty())
            .expect("POST request"),
    )
    .await;
    assert_eq!(post.status, StatusCode::METHOD_NOT_ALLOWED);

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn spa_bundle_missing_answers_503_without_breaking_api() {
    let ctx = common::TestContext::new().await;
    let dir = std::env::temp_dir().join(format!("mediatracker-spa-empty-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create empty spa dir");
    let mut state = ctx.state.clone();
    state.spa_dir = dir.clone();
    let app = build_router(state, RouterLimiters::new(10));

    let root = send(&app, get("/")).await;
    assert_eq!(root.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(root.headers.contains_key(header::CONTENT_SECURITY_POLICY));

    let api = send(&app, get("/api/v1/me")).await;
    assert_eq!(api.status, StatusCode::UNAUTHORIZED);
    api.assert_no_redirect();
    let health = send(&app, get("/health")).await;
    assert_eq!(health.status, StatusCode::OK);

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn api_login_is_rate_limited_with_retry_after() {
    let ctx = common::TestContext::new().await;
    seed_user(&ctx, "limited-user").await;
    // One attempt per minute for this client address.
    let app = build_router(ctx.state.clone(), RouterLimiters::new(1));
    let attempt = || {
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "limited-user".to_string(),
                password: "definitely-not-it".to_string(),
            },
        )
    };

    let first = send(&app, attempt()).await;
    assert_eq!(first.status, StatusCode::UNAUTHORIZED);

    let second = send(&app, attempt()).await;
    assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        second.headers.contains_key(header::RETRY_AFTER),
        "429 must carry Retry-After"
    );
    assert_eq!(second.content_type(), "application/json");
    assert_eq!(second.error().error.code, codes::RATE_LIMITED);
}

#[tokio::test]
async fn bootstrap_matches_the_client_phase0_shape() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "client-shape-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    sqlx::query("UPDATE users SET default_search_type = 'movie' WHERE id = $1")
        .bind(user_id)
        .execute(&ctx.pool)
        .await
        .expect("set the header search type");

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/bootstrap", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    let parsed: client_contract::Bootstrap = reply.json();
    assert_eq!(parsed.user.username, "client-shape-user");
    assert_eq!(parsed.user.default_search_type, "movie");
    assert_eq!(parsed.user.role, "user");
    assert_eq!(
        parsed.user.email.as_deref(),
        Some("client-shape-user@example.com")
    );
    assert!(!parsed.user.id.is_empty());
    assert_eq!(parsed.counts.in_progress, 0);
    assert_eq!(parsed.counts.completed, 0);
    assert_eq!(parsed.counts.planned, 0);
    assert_eq!(parsed.counts.dropped, 0);
    assert!(parsed.media_types.contains(&"anime".to_string()));
    assert!(parsed.statuses.iter().any(|status| status == "paused"));
    assert!(!parsed.features.admin);
    assert!(!parsed.features.telegram);
}

/// Mirror of the Phase 0 response structs the client keeps in
/// `mediatracker-ui/client/ui/src/api.rs` (commit `e1ed187`).
///
/// The two repositories share the JSON contract, not a crate: the client is
/// proprietary, this one is AGPL, so neither may link the other. Duplicating
/// the shape here is the only way this test can prove the client still parses
/// what the server sends — if a field changes type or disappears, it fails
/// here before the client does.
mod client_contract {
    #[derive(serde::Deserialize)]
    pub struct Bootstrap {
        pub user: User,
        pub counts: Counts,
        pub media_types: Vec<String>,
        pub statuses: Vec<String>,
        pub features: Features,
    }

    #[derive(serde::Deserialize)]
    pub struct User {
        pub id: String,
        pub username: String,
        #[serde(default)]
        pub email: Option<String>,
        #[serde(default)]
        pub role: String,
        #[serde(default)]
        pub default_search_type: String,
    }

    #[derive(serde::Deserialize)]
    pub struct Counts {
        #[serde(default)]
        pub in_progress: i64,
        #[serde(default)]
        pub completed: i64,
        #[serde(default)]
        pub planned: i64,
        #[serde(default)]
        pub dropped: i64,
    }

    #[derive(serde::Deserialize)]
    pub struct Features {
        #[serde(default)]
        pub admin: bool,
        #[serde(default)]
        pub telegram: bool,
    }
}

// ---------------------------------------------------------------------------
// Tracking slice: list, patch, delete.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tracking_list_requires_a_session() {
    let ctx = common::TestContext::new().await;

    let reply = send(&router(&ctx), get("/api/v1/tracking")).await;

    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    reply.assert_no_redirect();
    assert_eq!(reply.error().error.code, codes::UNAUTHORIZED);
}

#[tokio::test]
async fn tracking_list_returns_media_progress_and_no_bonus_walk() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-list").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let anime = seed_media(&ctx, "manual", "anime-1", "anime", "Alpha", Some(12)).await;
    let older = seed_entry(&ctx, user_id, anime, "in_progress", 3).await;
    let manga = seed_media(&ctx, "manual", "manga-1", "manga", "Beta", Some(40)).await;
    let newer = seed_entry(&ctx, user_id, manga, "paused", 0).await;
    // Make the ordering deterministic: the list is updated_at DESC.
    sqlx::query("UPDATE tracking_entries SET updated_at = NOW() - INTERVAL '1 hour' WHERE id = $1")
        .bind(older)
        .execute(&ctx.pool)
        .await
        .expect("age one entry");

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/tracking", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let body: TrackingListResponse = reply.json();
    assert_eq!(body.items.len(), 2);
    assert_eq!(body.items[0].entry.id, newer, "updated_at DESC");
    assert_eq!(body.items[1].entry.id, older);

    let paused = &body.items[0];
    assert_eq!(paused.entry.status, "paused");
    assert_eq!(paused.entry.progress, 0);
    assert_eq!(paused.media.provider, "manual");
    assert_eq!(paused.media.external_id, "manga-1");
    assert_eq!(paused.media.media_type, "manga");
    assert_eq!(paused.media.title, "Beta");
    assert_eq!(paused.progress.value, 0);
    assert_eq!(paused.progress.total, Some(40));
    assert_eq!(paused.progress.unit, "гл.");
    assert!(paused.progress.can_increment);
    assert!(!paused.progress.can_decrement);
    assert!(
        paused.bonus.is_none(),
        "the list must not walk chapters per item"
    );

    let in_progress = &body.items[1];
    assert_eq!(in_progress.progress.value, 3);
    assert_eq!(in_progress.progress.total, Some(12));
    assert_eq!(in_progress.progress.unit, "эп.");
    assert!(in_progress.progress.can_decrement);
    assert!(in_progress.progress.can_increment);

    // Pin the wire names the client will parse.
    let raw: serde_json::Value = reply.json();
    let item = &raw["items"][1];
    assert!(item["entry"].get("created_at").is_some());
    assert!(item["entry"].get("updated_at").is_some());
    assert!(item["media"].get("genres").is_some());
    assert!(item["media"].get("poster_url").is_some());
    assert_eq!(item["bonus"], serde_json::Value::Null);
}

#[tokio::test]
async fn tracking_list_filters_by_status_type_and_query() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-filters").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let alpha = seed_media(&ctx, "manual", "alpha", "anime", "Alpha", Some(12)).await;
    seed_entry(&ctx, user_id, alpha, "in_progress", 1).await;
    let beta = seed_media(&ctx, "manual", "beta", "manga", "Beta", Some(20)).await;
    seed_entry(&ctx, user_id, beta, "paused", 0).await;
    let gamma = seed_media(&ctx, "manual", "gamma", "manga", "Gamma", Some(30)).await;
    seed_entry(&ctx, user_id, gamma, "paused", 5).await;

    let app = router(&ctx);
    let count = |reply: &Reply| reply.json::<TrackingListResponse>().items.len();

    let paused = send(
        &app,
        get_with_cookie("/api/v1/tracking?status=paused", TOKEN),
    )
    .await;
    assert_eq!(paused.status, StatusCode::OK);
    assert_eq!(count(&paused), 2);

    let manga = send(&app, get_with_cookie("/api/v1/tracking?type=manga", TOKEN)).await;
    assert_eq!(count(&manga), 2);

    let search = send(&app, get_with_cookie("/api/v1/tracking?q=bet", TOKEN)).await;
    assert_eq!(count(&search), 1);

    let combined = send(
        &app,
        get_with_cookie("/api/v1/tracking?status=paused&type=manga&q=amm", TOKEN),
    )
    .await;
    assert_eq!(count(&combined), 1);

    let bad_status = send(
        &app,
        get_with_cookie("/api/v1/tracking?status=watching", TOKEN),
    )
    .await;
    assert_eq!(bad_status.status, StatusCode::UNPROCESSABLE_ENTITY);
    let error = bad_status.error().error;
    assert_eq!(error.code, codes::VALIDATION);
    assert!(
        error
            .fields
            .is_some_and(|fields| fields.contains_key("status"))
    );

    let bad_type = send(&app, get_with_cookie("/api/v1/tracking?type=film", TOKEN)).await;
    assert_eq!(bad_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_type
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("type"))
    );
}

#[tokio::test]
async fn tracking_patch_updates_status_rating_and_progress() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-patch").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let anime = seed_media(&ctx, "manual", "patch-anime", "anime", "Patch Me", Some(12)).await;
    let entry_id = seed_entry(&ctx, user_id, anime, "in_progress", 2).await;

    let reply = send(
        &router(&ctx),
        with_cookie(
            patch_json(
                &format!("/api/v1/tracking/{entry_id}"),
                &serde_json::json!({"status": "completed", "rating": 9.5, "progress": 7}),
            ),
            TOKEN,
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    let item: mediatracker_api_types::TrackingItemDto = reply.json();
    assert_eq!(item.entry.status, "completed");
    assert_eq!(item.entry.rating, Some(9.5));
    assert_eq!(item.entry.progress, 7);
    assert_eq!(item.progress.value, 7);
    assert_eq!(item.progress.total, Some(12));
    let bonus = item.bonus.expect("PATCH computes the bonus counter");
    assert_eq!(bonus.total, 0);

    // Persisted, not just echoed.
    let list = send(&router(&ctx), get_with_cookie("/api/v1/tracking", TOKEN)).await;
    let body: TrackingListResponse = list.json();
    assert_eq!(body.items[0].entry.status, "completed");
    assert_eq!(body.items[0].entry.rating, Some(9.5));
    assert_eq!(body.items[0].entry.progress, 7);
}

#[tokio::test]
async fn tracking_patch_increments_from_the_current_value_and_clamps_at_zero() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-increment").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let anime = seed_media(&ctx, "manual", "inc-anime", "anime", "Increment", Some(12)).await;
    let entry_id = seed_entry(&ctx, user_id, anime, "in_progress", 2).await;
    let uri = format!("/api/v1/tracking/{entry_id}");
    let app = router(&ctx);

    let up = send(
        &app,
        with_cookie(
            patch_json(&uri, &serde_json::json!({"increment": 1})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(up.status, StatusCode::OK);
    assert_eq!(
        up.json::<mediatracker_api_types::TrackingItemDto>()
            .entry
            .progress,
        3
    );

    let down = send(
        &app,
        with_cookie(
            patch_json(&uri, &serde_json::json!({"increment": -10})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(down.status, StatusCode::OK);
    assert_eq!(
        down.json::<mediatracker_api_types::TrackingItemDto>()
            .entry
            .progress,
        0,
        "a large negative delta must clamp at zero, not go negative"
    );

    let absolute = send(
        &app,
        with_cookie(patch_json(&uri, &serde_json::json!({"progress": 5})), TOKEN),
    )
    .await;
    assert_eq!(absolute.status, StatusCode::OK);
    assert_eq!(
        absolute
            .json::<mediatracker_api_types::TrackingItemDto>()
            .entry
            .progress,
        5
    );
}

#[tokio::test]
async fn tracking_patch_rejects_an_unknown_status() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-bad-status").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let anime = seed_media(&ctx, "manual", "bad-anime", "anime", "Bad", Some(12)).await;
    let entry_id = seed_entry(&ctx, user_id, anime, "in_progress", 1).await;

    let reply = send(
        &router(&ctx),
        with_cookie(
            patch_json(
                &format!("/api/v1/tracking/{entry_id}"),
                &serde_json::json!({"status": "watching"}),
            ),
            TOKEN,
        ),
    )
    .await;

    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let error = reply.error().error;
    assert_eq!(error.code, codes::VALIDATION);
    assert!(
        error
            .fields
            .as_ref()
            .is_some_and(|fields| fields.contains_key("status")),
        "422 must name the status field"
    );

    let status: String = sqlx::query_scalar("SELECT status FROM tracking_entries WHERE id = $1")
        .bind(entry_id)
        .fetch_one(&ctx.pool)
        .await
        .expect("read the untouched status");
    assert_eq!(status, "in_progress");
}

#[tokio::test]
async fn tracking_patch_rejects_conflicting_or_empty_fields() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-conflicts").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let anime = seed_media(
        &ctx,
        "manual",
        "conflict-anime",
        "anime",
        "Conflict",
        Some(12),
    )
    .await;
    let entry_id = seed_entry(&ctx, user_id, anime, "in_progress", 1).await;
    let uri = format!("/api/v1/tracking/{entry_id}");
    let app = router(&ctx);

    let both = send(
        &app,
        with_cookie(
            patch_json(&uri, &serde_json::json!({"progress": 4, "increment": 1})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(both.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        both.error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("increment"))
    );

    let bonus_and_progress = send(
        &app,
        with_cookie(
            patch_json(
                &uri,
                &serde_json::json!({"progress": 4, "bonus_increment": 1}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bonus_and_progress.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bonus_and_progress
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("bonus_increment"))
    );

    // A bonus step must not swallow a status change silently.
    let bonus_and_status = send(
        &app,
        with_cookie(
            patch_json(
                &uri,
                &serde_json::json!({"bonus_increment": 1, "status": "completed"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bonus_and_status.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bonus_and_status
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("bonus_increment"))
    );

    let empty = send(
        &app,
        with_cookie(patch_json(&uri, &serde_json::json!({})), TOKEN),
    )
    .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty.error().error.code, codes::VALIDATION);
    assert!(empty.error().error.fields.is_none());
}

#[tokio::test]
async fn tracking_patch_and_delete_are_scoped_to_the_owner() {
    let ctx = common::TestContext::new().await;
    let owner = seed_user(&ctx, "tracking-owner").await;
    seed_session(&ctx, owner, TOKEN).await;
    let intruder = seed_user(&ctx, "tracking-intruder").await;
    seed_session(&ctx, intruder, TOKEN_B).await;

    let anime = seed_media(&ctx, "manual", "owned-anime", "anime", "Mine", Some(12)).await;
    let entry_id = seed_entry(&ctx, owner, anime, "in_progress", 1).await;
    let uri = format!("/api/v1/tracking/{entry_id}");
    let app = router(&ctx);

    let patch = send(
        &app,
        with_cookie(
            patch_json(&uri, &serde_json::json!({"status": "dropped"})),
            TOKEN_B,
        ),
    )
    .await;
    assert_eq!(patch.status, StatusCode::NOT_FOUND);

    let delete = send(&app, with_cookie(delete(&uri), TOKEN_B)).await;
    assert_eq!(delete.status, StatusCode::NOT_FOUND);

    let list = send(&app, get_with_cookie("/api/v1/tracking", TOKEN)).await;
    assert_eq!(list.json::<TrackingListResponse>().items.len(), 1);
}

#[tokio::test]
async fn tracking_delete_returns_204_and_removes_the_entry() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-delete").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let anime = seed_media(&ctx, "manual", "delete-anime", "anime", "Delete", Some(12)).await;
    let entry_id = seed_entry(&ctx, user_id, anime, "in_progress", 1).await;
    let uri = format!("/api/v1/tracking/{entry_id}");
    let app = router(&ctx);

    let reply = send(&app, with_cookie(delete(&uri), TOKEN)).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(reply.body.is_empty(), "204 carries no body");

    let list = send(&app, get_with_cookie("/api/v1/tracking", TOKEN)).await;
    assert_eq!(list.json::<TrackingListResponse>().items.len(), 0);

    let again = send(&app, with_cookie(delete(&uri), TOKEN)).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(again.error().error.code, codes::NOT_FOUND);

    let bootstrap = send(&app, get_with_cookie("/api/v1/bootstrap", TOKEN)).await;
    assert_eq!(bootstrap.json::<BootstrapResponse>().counts.in_progress, 0);
}

#[tokio::test]
async fn bootstrap_counts_include_paused() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "counts-paused").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let anime = seed_media(
        &ctx,
        "manual",
        "counts-anime",
        "anime",
        "Watching",
        Some(12),
    )
    .await;
    seed_entry(&ctx, user_id, anime, "in_progress", 1).await;
    let manga = seed_media(&ctx, "manual", "counts-manga", "manga", "Paused", Some(20)).await;
    seed_entry(&ctx, user_id, manga, "paused", 4).await;

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/bootstrap", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    let body: BootstrapResponse = reply.json();
    assert_eq!(body.counts.in_progress, 1);
    assert_eq!(body.counts.paused, 1, "paused must reach the client");
    assert_eq!(body.counts.completed, 0);
}

// ---------------------------------------------------------------------------
// Media card.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn media_card_requires_a_session_and_a_type() {
    let ctx = common::TestContext::new().await;
    let app = router(&ctx);

    let anonymous = send(&app, get("/api/v1/media/manual/x?type=anime")).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let user_id = seed_user(&ctx, "card-type").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let no_type = send(&app, get_with_cookie("/api/v1/media/manual/x", TOKEN)).await;
    assert_eq!(no_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        no_type
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("type"))
    );

    let bad_type = send(
        &app,
        get_with_cookie("/api/v1/media/manual/x?type=film", TOKEN),
    )
    .await;
    assert_eq!(bad_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_type
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("type"))
    );
}

#[tokio::test]
async fn media_card_returns_a_tracked_title_with_progress_and_tracking() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "card-tracked").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let media = seed_media(&ctx, "shikimori", "20", "anime", "Naruto", Some(220)).await;
    let entry_id = seed_entry(&ctx, user_id, media, "in_progress", 3).await;
    sqlx::query("UPDATE tracking_entries SET rating = 8.5 WHERE id = $1")
        .bind(entry_id)
        .execute(&ctx.pool)
        .await
        .expect("rate the entry");

    let reply = send(
        &router(&ctx),
        get_with_cookie("/api/v1/media/shikimori/20?type=anime", TOKEN),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let card: mediatracker_api_types::MediaCardDto = reply.json();
    assert_eq!(card.media.provider, "shikimori");
    assert_eq!(card.media.external_id, "20");
    assert_eq!(card.media.media_type, "anime");
    assert_eq!(card.media.title, "Naruto");
    assert_eq!(card.media.episodes, Some(220));

    let tracking = card.tracking.expect("the entry is tracked");
    assert_eq!(tracking.id, entry_id);
    assert_eq!(tracking.status, "in_progress");
    assert_eq!(tracking.progress, 3);
    assert_eq!(tracking.rating, Some(8.5));

    assert_eq!(card.progress.value, 3);
    assert_eq!(card.progress.total, Some(220));
    assert_eq!(card.progress.unit, "эп.");
    assert!(card.progress.has_progress);
    assert!(card.progress.can_increment);
    assert!(card.progress.can_decrement);
    assert!(card.bonus.is_none(), "anime has no bonus chapters");
    assert!(card.chapter_counts.is_none(), "anime is not chapter-based");
}

#[tokio::test]
async fn media_card_previews_an_untracked_local_item_and_404s_unknown() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "card-preview").await;
    seed_session(&ctx, user_id, TOKEN).await;

    seed_media(&ctx, "mangaupdates", "77", "manga", "Berserk", None).await;
    let app = router(&ctx);

    let reply = send(
        &app,
        get_with_cookie("/api/v1/media/mangaupdates/77?type=manga", TOKEN),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let card: mediatracker_api_types::MediaCardDto = reply.json();
    assert_eq!(card.media.title, "Berserk");
    assert_eq!(card.media.media_type, "manga");
    assert!(card.tracking.is_none(), "a preview is not tracked");
    assert_eq!(card.progress.value, 0);
    assert_eq!(card.progress.unit, "гл.");
    let bonus = card.bonus.expect("manga reports its bonus counter");
    assert_eq!(bonus.read, 0);
    assert_eq!(bonus.total, 0);
    let counts = card.chapter_counts.expect("manga reports chapter counts");
    assert_eq!(counts.main, 0);
    assert_eq!(counts.bonus, 0);

    let missing = send(
        &app,
        get_with_cookie("/api/v1/media/mangaupdates/999?type=manga", TOKEN),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.error().error.code, codes::NOT_FOUND);
}

#[tokio::test]
async fn media_card_totals_a_chapter_type_from_the_stored_row() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "card-manga").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let media = seed_media(&ctx, "manual", "manga-40", "manga", "Forty", Some(40)).await;
    seed_entry(&ctx, user_id, media, "in_progress", 0).await;

    let reply = send(
        &router(&ctx),
        get_with_cookie("/api/v1/media/manual/manga-40?type=manga", TOKEN),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    let card: mediatracker_api_types::MediaCardDto = reply.json();
    assert_eq!(card.progress.total, Some(40));
    assert_eq!(card.progress.unit, "гл.");
    assert!(card.progress.can_increment);
    assert!(!card.progress.can_decrement);
}

// ---------------------------------------------------------------------------
// Add to tracking, episodes, chapters.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tracking_create_adds_a_local_title_and_upserts_the_status() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-create").await;
    seed_session(&ctx, user_id, TOKEN).await;

    seed_media(&ctx, "shikimori", "20", "anime", "Naruto", Some(220)).await;
    let app = router(&ctx);

    let created = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking",
                &serde_json::json!({
                    "provider": "shikimori",
                    "external_id": "20",
                    "media_type": "anime",
                    "status": "in_progress"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let item: TrackingItemDto = created.json();
    assert_eq!(item.entry.status, "in_progress");
    assert_eq!(item.media.title, "Naruto");
    assert_eq!(item.progress.total, Some(220));

    // Re-adding an already tracked title updates the status (same as the HTML
    // form) and answers 200 instead of 201.
    let updated = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking",
                &serde_json::json!({
                    "provider": "shikimori",
                    "external_id": "20",
                    "media_type": "anime",
                    "status": "completed"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    assert_eq!(updated.json::<TrackingItemDto>().entry.status, "completed");

    let list = send(&app, get_with_cookie("/api/v1/tracking", TOKEN)).await;
    assert_eq!(list.json::<TrackingListResponse>().items.len(), 1);

    let bootstrap = send(&app, get_with_cookie("/api/v1/bootstrap", TOKEN)).await;
    let counts = bootstrap.json::<BootstrapResponse>().counts;
    assert_eq!(counts.completed, 1);
    assert_eq!(counts.in_progress, 0);
}

#[tokio::test]
async fn tracking_create_validates_fields_and_rejects_unknown_or_mismatched_titles() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tracking-create-bad").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    // Missing fields are rejected by serde before the handler runs: still 422
    // with the envelope, but without a `fields` map.
    let empty = send(
        &app,
        with_cookie(post_json("/api/v1/tracking", &serde_json::json!({})), TOKEN),
    )
    .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty.error().error.code, codes::VALIDATION);

    // Blank or unknown values are named in `fields`.
    let blank = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking",
                &serde_json::json!({"provider": " ", "external_id": " ", "media_type": " "}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = blank.error().error.fields.expect("422 names the fields");
    assert!(fields.contains_key("provider"));
    assert!(fields.contains_key("external_id"));
    assert!(fields.contains_key("media_type"));

    let bad_status = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking",
                &serde_json::json!({
                    "provider": "shikimori", "external_id": "20",
                    "media_type": "anime", "status": "watching"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bad_status.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_status
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("status"))
    );

    let unknown = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking",
                &serde_json::json!({
                    "provider": "shikimori", "external_id": "404",
                    "media_type": "anime"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    seed_media(&ctx, "shikimori", "21", "manga", "Wrong Type", None).await;
    let mismatch = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking",
                &serde_json::json!({
                    "provider": "shikimori", "external_id": "21",
                    "media_type": "anime"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(mismatch.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        mismatch
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("media_type"))
    );
}

#[tokio::test]
async fn chapters_list_and_read_toggle_follows_bulk_fill_and_syncs_progress() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "chapters").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let media = seed_media(&ctx, "manual", "manga-1", "manga", "Test Manga", Some(2)).await;
    seed_entry(&ctx, user_id, media, "in_progress", 0).await;
    sqlx::query(
        "INSERT INTO series_chapters (provider, external_id, chapter_number, title_en) \
         VALUES ('manual', 'manga-1', 100, 'First'), ('manual', 'manga-1', 200, 'Second')",
    )
    .execute(&ctx.pool)
    .await
    .expect("seed chapter rows");
    let app = router(&ctx);

    let list = send(
        &app,
        get_with_cookie("/api/v1/media/manual/manga-1/chapters", TOKEN),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK);
    let body: ChaptersResponse = list.json();
    assert_eq!(body.items.len(), 2);
    assert_eq!(body.main_total, 2);
    assert_eq!(body.bonus_total, 0);
    assert_eq!(body.read, 0);
    assert_eq!(body.progress, Some(0));
    assert_eq!(body.items[0].display, "1");
    assert_eq!(body.items[1].chapter_number, 200);
    assert_eq!(body.items[1].display, "2");
    assert!(!body.items[1].read);

    let marked = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/manual/manga-1/chapters/200/read",
                &serde_json::json!({"read": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK);
    let toggle: ChapterToggleResponse = marked.json();
    assert!(toggle.chapter.read);
    assert_eq!(toggle.read, 2);
    assert_eq!(toggle.progress, Some(2));

    // Bulk fill: reading chapter 2 marks chapter 1 too.
    let after = send(
        &app,
        get_with_cookie("/api/v1/media/manual/manga-1/chapters", TOKEN),
    )
    .await;
    let body: ChaptersResponse = after.json();
    assert!(body.items[0].read && body.items[1].read);
    assert_eq!(body.read, 2);
    assert_eq!(body.progress, Some(2));

    // Unreading chapter 1 clears everything at or above it.
    let cleared = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/manual/manga-1/chapters/100/read",
                &serde_json::json!({"read": false}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    let toggle: ChapterToggleResponse = cleared.json();
    assert!(!toggle.chapter.read);
    assert_eq!(toggle.read, 0);
    assert_eq!(toggle.progress, Some(0));

    let missing = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/manual/manga-1/chapters/nope/read",
                &serde_json::json!({"read": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        missing
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("number"))
    );
}

#[tokio::test]
async fn episodes_list_and_watched_toggle_sync_progress() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "episodes").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let media = seed_media(&ctx, "mal", "20", "anime", "Ep Anime", Some(3)).await;
    seed_entry(&ctx, user_id, media, "in_progress", 0).await;
    mediatracker::services::episodes::store_synthetic_episodes(&ctx.pool, 20, 3)
        .await
        .expect("seed synthetic episodes");
    let app = router(&ctx);

    let list = send(
        &app,
        get_with_cookie("/api/v1/media/mal/20/episodes", TOKEN),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK);
    let body: EpisodesResponse = list.json();
    assert_eq!(body.items.len(), 3);
    assert_eq!(body.total, 3);
    assert_eq!(body.watched, 0);
    assert_eq!(body.items[0].episode_number, 1);
    assert!(!body.items[0].watched);

    let marked = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/mal/20/episodes/2/watched",
                &serde_json::json!({"watched": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK);
    let toggle: EpisodeToggleResponse = marked.json();
    assert_eq!(toggle.episode.episode_number, 2);
    assert!(toggle.episode.watched);
    assert_eq!(toggle.watched, 2);
    assert_eq!(toggle.progress, Some(2));

    let after = send(
        &app,
        get_with_cookie("/api/v1/media/mal/20/episodes", TOKEN),
    )
    .await;
    let body: EpisodesResponse = after.json();
    assert_eq!(body.watched, 2);
    // Watching episode 2 bulk-fills 1..2, same as the HTML drawer.
    assert!(body.items[0].watched);
    assert!(body.items[1].watched);
    assert!(!body.items[2].watched);

    // Unwatching episode 1 clears 1..max.
    let cleared = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/mal/20/episodes/1/watched",
                &serde_json::json!({"watched": false}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    let toggle: EpisodeToggleResponse = cleared.json();
    assert_eq!(toggle.watched, 0);
    assert_eq!(toggle.progress, Some(0));

    let bad_number = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/mal/20/episodes/0/watched",
                &serde_json::json!({"watched": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bad_number.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_number
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("number"))
    );

    let no_catalog = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/manual/nope/episodes/1/watched",
                &serde_json::json!({"watched": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(no_catalog.status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Calendar, stats, settings.
// ---------------------------------------------------------------------------

async fn seed_release_schedule(ctx: &common::TestContext) {
    sqlx::query(
        "INSERT INTO release_schedule (provider, external_id, episode_number, air_date, title) \
         VALUES ('shikimori', 'api-calendar-test', 1, NOW(), 'Test Anime')",
    )
    .execute(&ctx.pool)
    .await
    .expect("seed a fresh release schedule row");
}

#[tokio::test]
async fn calendar_requires_a_session_and_validates_parameters() {
    let ctx = common::TestContext::new().await;
    let app = router(&ctx);

    let anonymous = send(&app, get("/api/v1/calendar")).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let user_id = seed_user(&ctx, "calendar-validate").await;
    seed_session(&ctx, user_id, TOKEN).await;

    let bad_month = send(
        &app,
        get_with_cookie("/api/v1/calendar?year=2026&month=13", TOKEN),
    )
    .await;
    assert_eq!(bad_month.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_month
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("month"))
    );

    let bad_year = send(&app, get_with_cookie("/api/v1/calendar?year=1800", TOKEN)).await;
    assert_eq!(bad_year.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_year
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("year"))
    );

    let bad_family = send(&app, get_with_cookie("/api/v1/calendar?family=nope", TOKEN)).await;
    assert_eq!(bad_family.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_family
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("family"))
    );
}

#[tokio::test]
async fn calendar_returns_a_month_from_the_schedule() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "calendar-month").await;
    seed_session(&ctx, user_id, TOKEN).await;
    seed_release_schedule(&ctx).await;

    let reply = send(
        &router(&ctx),
        get_with_cookie("/api/v1/calendar?year=2026&month=12&family=anime", TOKEN),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let body: CalendarResponse = reply.json();
    assert_eq!(body.year, 2026);
    assert_eq!(body.month, 12);
    assert_eq!(body.family, "anime");
    assert!(body.tabs.iter().any(|tab| tab.key == "anime" && tab.active));
    // The month may be empty in the test database, but the envelope is whole.
    assert!(body.weeks.iter().all(|week| !week.label.is_empty()));
}

#[tokio::test]
async fn stats_returns_overview_activity_and_progress() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "stats-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let anime = seed_media(
        &ctx,
        "manual",
        "stats-anime",
        "anime",
        "Stats Anime",
        Some(12),
    )
    .await;
    let entry_id = seed_entry(&ctx, user_id, anime, "in_progress", 3).await;
    sqlx::query("INSERT INTO activity_log (user_id, action, media_id) VALUES ($1, 'updated', $2)")
        .bind(user_id)
        .bind(anime)
        .execute(&ctx.pool)
        .await
        .expect("seed an activity row");

    let reply = send(&router(&ctx), get_with_cookie("/api/v1/stats", TOKEN)).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.content_type(), "application/json");
    let body: StatsResponse = reply.json();
    assert_eq!(body.overview.total_titles, 1);
    let slice = body
        .overview
        .status_counts
        .iter()
        .find(|slice| slice.status == "in_progress")
        .expect("in_progress slice");
    assert_eq!(slice.count, 1);
    assert_eq!(slice.percentage, 100);
    assert!(!body.activity.is_empty(), "the logged action must be a day");
    assert!(body.activity.iter().any(|day| day.count >= 1));
    assert!(body.activity_total >= 1);
    let progress = body
        .progress
        .iter()
        .find(|item| item.id == entry_id)
        .expect("the tracked title is in progress");
    assert_eq!(progress.title, "Stats Anime");
    assert_eq!(progress.progress, 3);
}

#[tokio::test]
async fn settings_get_and_patch_profile() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "settings-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let initial = send(&app, get_with_cookie("/api/v1/settings", TOKEN)).await;
    assert_eq!(initial.status, StatusCode::OK);
    let body: SettingsResponse = initial.json();
    assert_eq!(body.username, "settings-user");
    assert_eq!(body.email, "settings-user@example.com");
    assert_eq!(body.default_search_type, None);
    assert!(!body.telegram_notifications_enabled);

    let set_type = send(
        &app,
        with_cookie(
            patch_json(
                "/api/v1/settings",
                &serde_json::json!({"default_search_type": "movie"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(set_type.status, StatusCode::OK);
    assert_eq!(
        set_type.json::<SettingsResponse>().default_search_type,
        Some("movie".to_string())
    );

    let renamed = send(
        &app,
        with_cookie(
            patch_json(
                "/api/v1/settings",
                &serde_json::json!({"username": "renamed-user"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK);
    let body: SettingsResponse = renamed.json();
    assert_eq!(body.username, "renamed-user");
    assert_eq!(body.default_search_type, Some("movie".to_string()));

    let cleared = send(
        &app,
        with_cookie(
            patch_json(
                "/api/v1/settings",
                &serde_json::json!({"default_search_type": ""}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.json::<SettingsResponse>().default_search_type, None);

    let bad_type = send(
        &app,
        with_cookie(
            patch_json(
                "/api/v1/settings",
                &serde_json::json!({"default_search_type": "film"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bad_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_type
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("default_search_type"))
    );

    let blank_name = send(
        &app,
        with_cookie(
            patch_json("/api/v1/settings", &serde_json::json!({"username": "  "})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(blank_name.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        blank_name
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("username"))
    );

    let bad_email = send(
        &app,
        with_cookie(
            patch_json("/api/v1/settings", &serde_json::json!({"email": "no-at"})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bad_email.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_email
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("email"))
    );

    // A unique-constraint hit is named on the field.
    let other_id = seed_user(&ctx, "taken-name").await;
    let _ = other_id;
    let taken = send(
        &app,
        with_cookie(
            patch_json(
                "/api/v1/settings",
                &serde_json::json!({"username": "taken-name"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(taken.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        taken
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("username"))
    );
}

#[tokio::test]
async fn settings_password_change_rotates_hash_and_keeps_the_current_session() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "password-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let wrong_current = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/password",
                &serde_json::json!({
                    "current_password": "definitely-wrong",
                    "new_password": "new-password-123"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(wrong_current.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong_current
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("current_password"))
    );

    let too_short = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/password",
                &serde_json::json!({
                    "current_password": PASSWORD,
                    "new_password": "123"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(too_short.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        too_short
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("new_password"))
    );

    let changed = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/password",
                &serde_json::json!({
                    "current_password": PASSWORD,
                    "new_password": "new-password-123"
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);

    // The current session still works...
    let me = send(&app, get_with_cookie("/api/v1/me", TOKEN)).await;
    assert_eq!(me.status, StatusCode::OK);

    // ...the old password no longer logs in, the new one does.
    let old_login = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "password-user".to_string(),
                password: PASSWORD.to_string(),
            },
        ),
    )
    .await;
    assert_eq!(old_login.status, StatusCode::UNAUTHORIZED);

    let new_login = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "password-user".to_string(),
                password: "new-password-123".to_string(),
            },
        ),
    )
    .await;
    assert_eq!(new_login.status, StatusCode::OK);
}

#[tokio::test]
async fn settings_telegram_chat_id_saves_validates_and_clears() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "telegram-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let saved = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/telegram",
                &serde_json::json!({"chat_id": "123456"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let body: SettingsResponse = saved.json();
    assert_eq!(body.telegram_chat_id.as_deref(), Some("123456"));
    assert!(body.telegram_notifications_enabled);

    let group = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/telegram",
                &serde_json::json!({"chat_id": "-100777"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(group.status, StatusCode::OK);
    assert_eq!(
        group.json::<SettingsResponse>().telegram_chat_id.as_deref(),
        Some("-100777")
    );

    let junk = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/telegram",
                &serde_json::json!({"chat_id": "not-a-number"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(junk.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        junk.error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("chat_id"))
    );

    let cleared = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/telegram",
                &serde_json::json!({"chat_id": ""}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    let body: SettingsResponse = cleared.json();
    assert_eq!(body.telegram_chat_id, None);
    assert!(!body.telegram_notifications_enabled);
}

// ---------------------------------------------------------------------------
// Manual add, account delete, Telegram test, TMDB seasons.
// ---------------------------------------------------------------------------

fn delete_json(uri: &str, body: &impl serde::Serialize) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(body).expect("serialize the body"),
        ))
        .expect("build a JSON DELETE request")
}

#[tokio::test]
async fn manual_add_creates_a_title_drops_foreign_metrics_and_rejects_duplicates() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "manual-user").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let created = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking/manual",
                &serde_json::json!({
                    "title": "My Story", "media_type": "book", "status": "in_progress",
                    "pages": 320, "episodes": 12, "description": "Hand written",
                    "year": 2024
                }),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let item: TrackingItemDto = created.json();
    assert_eq!(item.media.provider, "manual");
    assert_eq!(item.media.media_type, "book");
    assert_eq!(item.media.title, "My Story");
    assert_eq!(item.media.pages, Some(320));
    assert_eq!(item.media.year, Some(2024));
    assert_eq!(
        item.media.episodes, None,
        "episodes are not a metric of a book"
    );
    assert_eq!(item.entry.status, "in_progress");

    let duplicate = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking/manual",
                &serde_json::json!({"title": "My Story", "media_type": "book"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT);
    assert_eq!(duplicate.error().error.code, codes::CONFLICT);

    let blank = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking/manual",
                &serde_json::json!({"title": "  ", "media_type": "book"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        blank
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("title"))
    );

    let bad_type = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking/manual",
                &serde_json::json!({"title": "X", "media_type": "film"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bad_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_type
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("media_type"))
    );

    let negative = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/tracking/manual",
                &serde_json::json!({"title": "Y", "media_type": "book", "pages": -1}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(negative.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        negative
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("pages"))
    );

    let list = send(&app, get_with_cookie("/api/v1/tracking", TOKEN)).await;
    assert_eq!(list.json::<TrackingListResponse>().items.len(), 1);
}

#[tokio::test]
async fn account_delete_requires_the_password_and_wipes_the_user() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "delete-me").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let wrong = send(
        &app,
        with_cookie(
            delete_json(
                "/api/v1/account",
                &serde_json::json!({"password": "definitely-wrong"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("password"))
    );
    let still_alive = send(&app, get_with_cookie("/api/v1/me", TOKEN)).await;
    assert_eq!(still_alive.status, StatusCode::OK);

    let deleted = send(
        &app,
        with_cookie(
            delete_json(
                "/api/v1/account",
                &serde_json::json!({"password": PASSWORD}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.set_cookie().contains("Max-Age=0"));

    let me = send(&app, get_with_cookie("/api/v1/me", TOKEN)).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);

    let login = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &LoginRequest {
                username: "delete-me".to_string(),
                password: PASSWORD.to_string(),
            },
        ),
    )
    .await;
    assert_eq!(login.status, StatusCode::UNAUTHORIZED);

    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&ctx.pool)
        .await
        .expect("count users");
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn telegram_test_requires_a_chat_id_and_accepts_when_configured() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "telegram-test").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let no_chat = send(
        &app,
        with_cookie(
            post_json("/api/v1/settings/telegram/test", &serde_json::json!({})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(no_chat.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        no_chat
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("chat_id"))
    );

    let saved = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/settings/telegram",
                &serde_json::json!({"chat_id": "123456"}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);

    // The test environment has no bot token: the notifier is a no-op and the
    // handler reports the accepted send without touching the network.
    let sent = send(
        &app,
        with_cookie(
            post_json("/api/v1/settings/telegram/test", &serde_json::json!({})),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(sent.status, StatusCode::ACCEPTED);
    let body: TelegramTestResponse = sent.json();
    assert!(body.sent);
}

async fn seed_tmdb_episodes(ctx: &common::TestContext, external_id: &str, season: i32) {
    for (episode_number, title, air_date, runtime) in [
        (1, "One", "2024-01-01", 50),
        (2, "Two", "2024-01-08", 50),
        (3, "Three", "2024-01-15", 50),
    ] {
        sqlx::query(
            "INSERT INTO tmdb_episodes                  (external_id, season_number, episode_number, title, air_date, duration_minutes)              VALUES ($1, $2, $3, $4, $5::date, $6)",
        )
        .bind(external_id)
        .bind(season)
        .bind(episode_number)
        .bind(title)
        .bind(air_date)
        .bind(runtime)
        .execute(&ctx.pool)
        .await
        .expect("seed tmdb episode");
    }
}

#[tokio::test]
async fn seasons_endpoints_validate_provider_and_path_numbers() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "seasons-validate").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = router(&ctx);

    let wrong_provider = send(
        &app,
        get_with_cookie("/api/v1/media/shikimori/20/seasons", TOKEN),
    )
    .await;
    assert_eq!(wrong_provider.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        wrong_provider
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("provider"))
    );

    let bad_season = send(
        &app,
        get_with_cookie("/api/v1/media/tmdb/1399/seasons/x/episodes", TOKEN),
    )
    .await;
    assert_eq!(bad_season.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_season
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("season"))
    );

    let bad_episode = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/tmdb/1399/seasons/1/episodes/0/watched",
                &serde_json::json!({"watched": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(bad_episode.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_episode
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("episode"))
    );
}

#[tokio::test]
async fn tmdb_season_and_episode_toggles_sync_progress() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "seasons-toggle").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let media = seed_media(&ctx, "tmdb", "1399", "series", "Test Show", Some(3)).await;
    seed_entry(&ctx, user_id, media, "in_progress", 0).await;
    seed_tmdb_episodes(&ctx, "1399", 1).await;
    let app = router(&ctx);

    let episodes = send(
        &app,
        get_with_cookie("/api/v1/media/tmdb/1399/seasons/1/episodes", TOKEN),
    )
    .await;
    assert_eq!(episodes.status, StatusCode::OK);
    let body: SeasonEpisodesResponse = episodes.json();
    assert_eq!(body.season_number, 1);
    assert_eq!(body.total, 3);
    assert_eq!(body.items[0].episode_number, 1);
    assert_eq!(body.items[0].title.as_deref(), Some("One"));
    assert!(!body.items[0].watched);

    let whole_season = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/tmdb/1399/seasons/1/watched",
                &serde_json::json!({"watched": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(whole_season.status, StatusCode::OK);
    let toggle: SeasonToggleResponse = whole_season.json();
    assert_eq!(toggle.season.episode_count, 3);
    assert_eq!(toggle.season.watched_count, 3);
    assert!(toggle.season.all_watched);
    assert_eq!(toggle.watched, 3);
    assert_eq!(toggle.progress, Some(3));

    // Unwatching episode 2 clears 2..max (the same bulk rule as the drawer).
    let single = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/tmdb/1399/seasons/1/episodes/2/watched",
                &serde_json::json!({"watched": false}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(single.status, StatusCode::OK);
    let toggle: TmdbEpisodeToggleResponse = single.json();
    assert_eq!(toggle.episode.episode_number, 2);
    assert!(!toggle.episode.watched);
    assert_eq!(toggle.season.watched_count, 1);
    assert_eq!(toggle.watched, 1);
    assert_eq!(toggle.progress, Some(1));
}

// ---------------------------------------------------------------------------
// Contract correction: TMDB episode watched=true bulk-fills, admin panel.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tmdb_episode_watched_true_bulk_fills_up_to_n() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "tmdb-bulk").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let media = seed_media(&ctx, "tmdb", "1399", "series", "Bulk Show", Some(3)).await;
    seed_entry(&ctx, user_id, media, "in_progress", 0).await;
    seed_tmdb_episodes(&ctx, "1399", 1).await;
    let app = router(&ctx);

    // watched=true for episode 2 marks episodes 1..2, not only episode 2.
    let reply = send(
        &app,
        with_cookie(
            post_json(
                "/api/v1/media/tmdb/1399/seasons/1/episodes/2/watched",
                &serde_json::json!({"watched": true}),
            ),
            TOKEN,
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let toggle: TmdbEpisodeToggleResponse = reply.json();
    assert!(toggle.episode.watched);
    assert_eq!(toggle.season.watched_count, 2);
    assert_eq!(toggle.watched, 2);
    assert_eq!(toggle.progress, Some(2));

    let episodes = send(
        &app,
        get_with_cookie("/api/v1/media/tmdb/1399/seasons/1/episodes", TOKEN),
    )
    .await;
    let body: SeasonEpisodesResponse = episodes.json();
    assert!(
        body.items[0].watched,
        "episode 1 is filled by the bulk rule"
    );
    assert!(body.items[1].watched);
    assert!(!body.items[2].watched);
}

#[tokio::test]
async fn auth_register_creates_an_account_validates_fields_and_rejects_duplicates() {
    let ctx = common::TestContext::new().await;
    let app = router(&ctx);

    let invalid = send(
        &app,
        post_json(
            "/api/v1/auth/register",
            &serde_json::json!({"username": "  ", "email": "not-an-email", "password": "123"}),
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = invalid.error().error.fields.expect("validation fields");
    assert!(fields.contains_key("username"), "{fields:?}");
    assert!(fields.contains_key("email"), "{fields:?}");
    assert!(fields.contains_key("password"), "{fields:?}");

    let created = send(
        &app,
        post_json(
            "/api/v1/auth/register",
            &serde_json::json!({
                "username": " fresh-user ",
                "email": " fresh@example.com ",
                "password": "secret123"
            }),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert!(
        !created.headers.contains_key(header::SET_COOKIE),
        "registration must not sign the user in"
    );
    let body: UserResponse = created.json();
    assert_eq!(body.user.username, "fresh-user");
    assert_eq!(body.user.email, "fresh@example.com");
    assert_eq!(body.user.role, "user");
    assert_eq!(body.user.default_search_type, None);

    let duplicate_name = send(
        &app,
        post_json(
            "/api/v1/auth/register",
            &serde_json::json!({"username": "fresh-user", "email": "other@example.com", "password": "secret123"}),
        ),
    )
    .await;
    assert_eq!(duplicate_name.status, StatusCode::CONFLICT);
    assert_eq!(duplicate_name.error().error.code, codes::CONFLICT);

    let duplicate_email = send(
        &app,
        post_json(
            "/api/v1/auth/register",
            &serde_json::json!({"username": "other-user", "email": "fresh@example.com", "password": "secret123"}),
        ),
    )
    .await;
    assert_eq!(duplicate_email.status, StatusCode::CONFLICT);
    assert_eq!(duplicate_email.error().error.code, codes::CONFLICT);

    let login = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &serde_json::json!({"username": "fresh-user", "password": "secret123"}),
        ),
    )
    .await;
    assert_eq!(login.status, StatusCode::OK);
}

#[tokio::test]
async fn auth_forgot_password_validates_email_and_requires_a_delivery_channel() {
    let ctx = common::TestContext::new().await;
    let app = router(&ctx);

    let empty = send(
        &app,
        post_json(
            "/api/v1/auth/forgot-password",
            &serde_json::json!({"email": " "}),
        ),
    )
    .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        empty
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("email"))
    );

    let unavailable = send(
        &app,
        post_json(
            "/api/v1/auth/forgot-password",
            &serde_json::json!({"email": "user@example.com"}),
        ),
    )
    .await;
    assert_eq!(unavailable.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unavailable.error().error.code, codes::UNAVAILABLE);

    // With a channel configured an unknown email still gets the uniform 202
    // and no token row is created for it.
    let state = ctx.app_state_with_email().await;
    let mail_app = build_router(state, RouterLimiters::new(10));
    let sent = send(
        &mail_app,
        post_json(
            "/api/v1/auth/forgot-password",
            &serde_json::json!({"email": "unknown@example.com"}),
        ),
    )
    .await;
    assert_eq!(sent.status, StatusCode::ACCEPTED);
    let body: ForgotPasswordResponse = sent.json();
    assert!(body.sent);
    let tokens: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM password_reset_tokens")
        .fetch_one(&ctx.pool)
        .await
        .expect("count reset tokens");
    assert_eq!(tokens, 0);
}

#[tokio::test]
async fn auth_reset_password_validates_token_and_fields_and_is_one_time() {
    let ctx = common::TestContext::new().await;
    let user_id = seed_user(&ctx, "reset-api").await;
    seed_session(&ctx, user_id, TOKEN).await;
    let app = build_router(ctx.state.clone(), RouterLimiters::new(100));

    let missing = send(&app, get("/api/v1/auth/reset-password")).await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        missing
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("token"))
    );

    let bad = send(&app, get("/api/v1/auth/reset-password?token=not-a-token")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.error().error.code, codes::INVALID_TOKEN);

    let token = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at) \
         VALUES ($1, $2, NOW() + INTERVAL '1 hour')",
    )
    .bind(user_id)
    .bind(hash_token(&token))
    .execute(&ctx.pool)
    .await
    .expect("seed a reset token");

    let valid = send(
        &app,
        get(&format!("/api/v1/auth/reset-password?token={token}")),
    )
    .await;
    assert_eq!(valid.status, StatusCode::OK);
    let body: ResetTokenResponse = valid.json();
    assert!(body.valid);

    let weak = send(
        &app,
        post_json(
            "/api/v1/auth/reset-password",
            &serde_json::json!({"token": token, "password": "123", "confirm_password": "123"}),
        ),
    )
    .await;
    assert_eq!(weak.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        weak.error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("password"))
    );

    let mismatch = send(
        &app,
        post_json(
            "/api/v1/auth/reset-password",
            &serde_json::json!({
                "token": token,
                "password": "newpass123",
                "confirm_password": "otherpass123"
            }),
        ),
    )
    .await;
    assert_eq!(mismatch.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        mismatch
            .error()
            .error
            .fields
            .is_some_and(|fields| fields.contains_key("confirm_password"))
    );

    let dead_token = send(
        &app,
        post_json(
            "/api/v1/auth/reset-password",
            &serde_json::json!({
                "token": "dead-token",
                "password": "newpass123",
                "confirm_password": "newpass123"
            }),
        ),
    )
    .await;
    assert_eq!(dead_token.status, StatusCode::BAD_REQUEST);
    assert_eq!(dead_token.error().error.code, codes::INVALID_TOKEN);

    let reset = send(
        &app,
        post_json(
            "/api/v1/auth/reset-password",
            &serde_json::json!({
                "token": token,
                "password": "newpass123",
                "confirm_password": "newpass123"
            }),
        ),
    )
    .await;
    assert_eq!(reset.status, StatusCode::NO_CONTENT);
    assert!(reset.body.is_empty());
    assert!(!reset.headers.contains_key(header::SET_COOKIE));

    // Existing session is invalidated, the link is single-use, the old
    // password no longer works and the new one does.
    let me = send(&app, get_with_cookie("/api/v1/me", TOKEN)).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);

    let reused = send(
        &app,
        get(&format!("/api/v1/auth/reset-password?token={token}")),
    )
    .await;
    assert_eq!(reused.status, StatusCode::BAD_REQUEST);
    assert_eq!(reused.error().error.code, codes::INVALID_TOKEN);

    let tokens: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM password_reset_tokens WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&ctx.pool)
            .await
            .expect("count remaining reset tokens");
    assert_eq!(tokens, 0);

    let old_login = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &serde_json::json!({"username": "reset-api", "password": PASSWORD}),
        ),
    )
    .await;
    assert_eq!(old_login.status, StatusCode::UNAUTHORIZED);

    let new_login = send(
        &app,
        post_json(
            "/api/v1/auth/login",
            &serde_json::json!({"username": "reset-api", "password": "newpass123"}),
        ),
    )
    .await;
    assert_eq!(new_login.status, StatusCode::OK);
}

#[tokio::test]
async fn auth_public_endpoints_share_the_rate_limit() {
    let ctx = common::TestContext::new().await;
    let app = build_router(ctx.state.clone(), RouterLimiters::new(1));

    let first = send(
        &app,
        post_json(
            "/api/v1/auth/register",
            &serde_json::json!({
                "username": "rate-user",
                "email": "rate@example.com",
                "password": "secret123"
            }),
        ),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED);

    let second = send(
        &app,
        post_json(
            "/api/v1/auth/forgot-password",
            &serde_json::json!({"email": "rate2@example.com"}),
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(second.headers.contains_key(header::RETRY_AFTER));
    assert_eq!(second.content_type(), "application/json");
    assert_eq!(second.error().error.code, codes::RATE_LIMITED);
}
