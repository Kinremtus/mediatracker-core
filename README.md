# mediatracker-core

Self-hosted JSON API for tracking movies, TV series, anime, manga, manhwa,
manhua, novels, comics, games and books.

This repository is the server core only: authentication and sessions, the
personal tracking library, progress counters, PostgreSQL schema and migrations,
statistics, settings, and static hosting of a prebuilt browser SPA.

What it deliberately does **not** contain:

- browser SPA sources or UI code (only a staged bundle can be served);
- external metadata adapters, search providers, scrapers or ingest jobs;
- deployment manifests, secrets or infrastructure configuration.

Titles are created through manual add (`POST /api/v1/tracking/manual`).
Episode, chapter and calendar endpoints read only rows already stored in the
local database.

## Features

- Session auth with Argon2 password hashing and `HttpOnly; Secure; SameSite=Lax`
  cookies
- Registration, password change and one-time reset tokens
- Manual library add with per-media-type metrics
- Tracking statuses: `in_progress`, `completed`, `planned`, `dropped`, `paused`
- Progress, ratings, episode watched toggles, chapter read toggles, bonus
  chapter counters and season toggles
- Stats overview, activity log and per-title progress
- Telegram settings and optional password-reset delivery via Resend or Telegram
- PostgreSQL schema applied automatically at startup through `sqlx::migrate!`
- Prebuilt SPA hosting with `no-cache` + `ETag` validation and history fallback
- JSON `/api/v1` contract documented in
  [`docs/API-V1-CONTRACT.md`](docs/API-V1-CONTRACT.md)

## Tech stack

| Layer | Technology |
|-------|------------|
| Language | Rust 1.95, edition 2024 |
| HTTP | Axum 0.8 |
| Database | PostgreSQL 17 via SQLx 0.8 |
| Auth | Argon2, PostgreSQL sessions |
| API | `/api/v1` JSON, DTO crate in `crates/api-types` |
| Frontend hosting | Prebuilt SPA bundled in `SPA_DIR` |

## Run locally

Requirements: Rust toolchain and a reachable PostgreSQL 17 database.

```bash
cp .env.example .env   # set DATABASE_URL and any notification credentials
cargo run
```

The server listens on `HOST:PORT` (default `0.0.0.0:8080`), applies pending
migrations on startup and serves:

- `GET /health` - liveness JSON
- `GET /metrics` - Prometheus metrics
- `/api/v1/*` - JSON API
- `GET /` and SPA client routes - the staged bundle from `SPA_DIR`

### Environment variables

| Variable | Required | Default | Description |
|----------|----------|---------|-------------|
| `DATABASE_URL` | Yes | - | PostgreSQL connection string |
| `HOST` | No | - | Listen address |
| `PORT` | No | - | Listen port |
| `RUST_LOG` | No | `info` | Log filter |
| `APP_BASE_URL` | No | - | Public base URL used in password-reset links |
| `TELEGRAM_BOT_TOKEN` | No | - | Enables Telegram notifications and reset delivery |
| `RESEND_API_KEY` | No | - | Resend API key for password-reset email |
| `EMAIL_FROM` | No | - | Sender address for password-reset email |
| `SPA_DIR` | No | `spa` | Directory with `index.html` and `pkg/*` |
| `DATABASE_MAX_CONNECTIONS` | No | `10` | Pool size limit |
| `DATABASE_ACQUIRE_TIMEOUT` | No | `30` | Pool acquire timeout in seconds |
| `RATE_LIMIT_PER_MIN` | No | `10` | Per-IP limit for public auth endpoints |
| `BACKGROUND_LOOP_ENABLED` | No | `true` | Run periodic retention cleanup |
| `SERVE_HTTP` | No | `true` | Set `false` to run the cleanup loop without HTTP |

### Serving the SPA

The SPA is built outside this repository and its compiled bundle is placed in
`SPA_DIR`:

```
spa/
├── index.html
└── pkg/
    ├── *.js
    └── *.wasm
```

The directory contents are gitignored; only `spa/.gitkeep` is tracked. Files are
served with `Cache-Control: no-cache` and an `ETag` (`304` on `If-None-Match`).
Extension-less GET/HEAD paths fall back to `index.html`; missing files with an
extension and unknown `/api/*` paths stay `404` and never return HTML. If
`index.html` is missing the SPA routes answer `503` while `/api/v1` keeps
working.

## API contract

See [`docs/API-V1-CONTRACT.md`](docs/API-V1-CONTRACT.md) for every endpoint,
request and response shape, error envelope and status code. Wire types live in
`crates/api-types`.

## Project structure

```
src/
├── api/            # /api/v1 JSON handlers
├── middleware/     # session extraction, rate limit, security headers
├── models/         # DB row models and wire conversions
├── routes/         # health check and shared view/pure helpers
├── services/       # auth, tracking, chapters, episodes, seasons, stats, cleanup
├── app_state.rs    # shared state and pool construction
├── lib.rs          # router assembly and middleware order
├── main.rs         # config, background cleanup, HTTP server
└── spa.rs          # static SPA bundle hosting
crates/api-types/   # JSON DTOs shared with contract tests
migrations/         # SQL migrations (auto-applied on startup)
tests/              # contract + persistence + route tests
docs/               # API contract
spa/                # staged SPA bundle location (contents gitignored)
```

## Tests and checks

```bash
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Integration tests start a disposable PostgreSQL 17 container through
testcontainers, so Docker must be available.

## License

AGPL-3.0, see [`LICENSE`](LICENSE).
