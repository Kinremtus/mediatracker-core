//! Wire types shared by the server and the contract tests of `/api/v1`.
//!
//! Nothing here touches the database, the router or any service: these are
//! plain serde structs that name the JSON shapes once instead of in every
//! handler and test. The private client lives in another repository and
//! mirrors these shapes from the HTTP contract, it does not import this crate.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Stable, machine-readable error codes.
///
/// Clients branch on these strings, so they are part of the contract: never
/// reuse a code for a different meaning, add a new one instead.
pub mod codes {
    /// No `session_id` cookie, or the session is unknown/expired.
    pub const UNAUTHORIZED: &str = "unauthorized";
    /// Wrong username or password. The message never says which one.
    pub const INVALID_CREDENTIALS: &str = "invalid_credentials";
    /// Fields failed validation; `fields` names the offending ones.
    pub const VALIDATION: &str = "validation";
    /// The body could not be parsed as the declared JSON shape.
    pub const INVALID_JSON: &str = "invalid_json";
    /// The query string does not match the endpoint's parameters.
    pub const INVALID_QUERY: &str = "invalid_query";
    /// A path segment has the wrong shape (for example, a non-numeric id).
    pub const INVALID_PATH: &str = "invalid_path";
    /// The request conflicts with existing data (duplicate manual title).
    pub const CONFLICT: &str = "conflict";
    /// A third-party service (TMDB, Telegram, ...) failed to answer.
    pub const UPSTREAM_ERROR: &str = "upstream_error";
    /// The account is authenticated but its role may not call this endpoint.
    pub const FORBIDDEN: &str = "forbidden";
    /// Password recovery has no configured delivery channel (email/Telegram).
    pub const UNAVAILABLE: &str = "unavailable";
    /// A password-reset link is unknown, expired or already used.
    pub const INVALID_TOKEN: &str = "invalid_token";
    /// `Content-Type: application/json` was not sent.
    pub const UNSUPPORTED_MEDIA_TYPE: &str = "unsupported_media_type";
    /// Over the per-IP limit; `Retry-After` carries the wait in seconds.
    pub const RATE_LIMITED: &str = "rate_limited";
    /// No handler is mounted at this `/api/v1` path.
    pub const NOT_FOUND: &str = "not_found";
    /// Server-side failure. The detail stays in the server log.
    pub const INTERNAL: &str = "internal";
}

/// The single error envelope of `/api/v1`: `{"error":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorResponse {
    pub error: ApiError,
}

/// Body of the error envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    /// One of [`codes`].
    pub code: String,
    /// Human-readable text; safe to show but not meant for branching.
    pub message: String,
    /// Field name to problem description, present only for validation errors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<BTreeMap<String, String>>,
}

impl ApiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            fields: None,
        }
    }

    pub fn with_fields(
        code: impl Into<String>,
        message: impl Into<String>,
        fields: BTreeMap<String, String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            fields: Some(fields),
        }
    }
}

impl From<ApiError> for ApiErrorResponse {
    fn from(error: ApiError) -> Self {
        Self { error }
    }
}

/// The signed-in user as `/api/v1` exposes it. Never carries the password hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDto {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    /// `user`, `admin` or `moderator`.
    pub role: String,
    /// Media type preselected in the search selector; the field is absent when
    /// the user has never picked one, so a client must default it itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_search_type: Option<String>,
}

/// Sidebar counters, one per tracked status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCountsDto {
    pub in_progress: i32,
    pub completed: i32,
    pub planned: i32,
    pub dropped: i32,
    pub paused: i32,
}

/// What the server can actually do, so the client can hide dead controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeaturesDto {
    /// The user may open the admin panel (`admin` or `moderator`).
    pub admin: bool,
    /// A Telegram bot token is configured, so Telegram settings can work.
    pub telegram: bool,
}

/// `GET /api/v1/bootstrap`: everything a first paint needs, in one round trip.
///
/// The two registries are plain key lists in the order the pages render them.
/// Icons and Russian labels stay server-side: the client is a canvas UI with
/// its own presentation, and a key is the stable part of the contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapResponse {
    pub user: UserDto,
    pub counts: StatusCountsDto,
    /// Every media type key, in registry order (`anime` first).
    pub media_types: Vec<String>,
    /// Every tracking status key, in registry order (`in_progress` first).
    pub statuses: Vec<String>,
    pub features: FeaturesDto,
}

/// `POST /api/v1/auth/login` body.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

/// `POST /api/v1/auth/register` body. Deliberately no `Debug`: it carries the
/// password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub password: String,
}

/// `POST /api/v1/auth/forgot-password` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

/// `POST /api/v1/auth/reset-password` body. Deliberately no `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
    pub confirm_password: String,
}

/// `GET /api/v1/auth/reset-password?token=` response (`200`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetTokenResponse {
    pub valid: bool,
}

/// `POST /api/v1/auth/forgot-password` response (`202`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgotPasswordResponse {
    pub sent: bool,
}

/// `POST /api/v1/auth/login` and `GET /api/v1/me` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserResponse {
    pub user: UserDto,
}

/// One tracked entry, as the list returns it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackingEntryDto {
    pub id: Uuid,
    pub status: String,
    pub rating: Option<f64>,
    pub progress: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The media a tracking card is drawn from: enough to paint poster, title,
/// score and progress without a second request. Heavy fields (description,
/// people, tags) belong to the media card endpoint, not the grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaSlimDto {
    pub provider: String,
    pub external_id: String,
    pub media_type: String,
    pub title: String,
    pub title_english: Option<String>,
    pub title_native: Option<String>,
    pub title_russian: Option<String>,
    pub poster_url: Option<String>,
    /// Release status from the provider (`ongoing`, `released`, ...).
    pub media_status: Option<String>,
    pub score: Option<f64>,
    pub format_type: Option<String>,
    pub year: Option<i16>,
    pub episodes: Option<i32>,
    pub chapters: Option<i32>,
    pub volumes: Option<i32>,
    pub pages: Option<i32>,
    pub runtime_minutes: Option<i32>,
    pub playtime_hours: Option<i32>,
    pub genres: Vec<String>,
}

/// Main progress row: what the card draws and whether `+`/`−` apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressDto {
    pub value: i32,
    /// `None` when the media type has no known total.
    pub total: Option<i32>,
    /// Localised unit: `эп.`, `гл.`, `стр.`, `ч.`, `мин.`, `ед.`.
    pub unit: String,
    /// `false` for media types without step-by-step progress (movies).
    pub has_progress: bool,
    pub can_increment: bool,
    pub can_decrement: bool,
}

/// Bonus-chapter counter. Only endpoints that can afford the chapter walk fill
/// it; a `None` next to the progress means "not computed here", not "zero".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BonusProgressDto {
    pub read: i32,
    pub total: i32,
    pub can_increment: bool,
    pub can_decrement: bool,
}

/// One item of `GET /api/v1/tracking` and the body of `PATCH` responses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackingItemDto {
    pub entry: TrackingEntryDto,
    pub media: MediaSlimDto,
    pub progress: ProgressDto,
    /// `Some` on `PATCH` (one entry, chapter walk is affordable); `None` in the
    /// list, where walking every entry's chapters would be an N+1.
    pub bonus: Option<BonusProgressDto>,
}

/// `GET /api/v1/tracking` body. No pagination in this slice; the list is
/// ordered by `updated_at` descending.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackingListResponse {
    pub items: Vec<TrackingItemDto>,
}

/// `PATCH /api/v1/tracking/{id}` body.
///
/// `progress` and `increment` are mutually exclusive; `bonus_increment` is
/// exclusive with both. `status` and `rating` combine with either.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackingPatch {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub progress: Option<i32>,
    #[serde(default)]
    pub increment: Option<i32>,
    #[serde(default)]
    pub bonus_increment: Option<i32>,
}

/// Chapter counters read from the chapter tables (not the stored badge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterCountsDto {
    /// Highest main chapter number / 100; split parts count as one chapter.
    pub main: i32,
    /// Number of bonus chapters.
    pub bonus: i32,
}

/// The full media card for `GET /api/v1/media/{provider}/{external_id}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaCardDto {
    pub media: MediaCardMediaDto,
    /// `None` when the user does not track this title yet.
    pub tracking: Option<TrackingEntryDto>,
    /// Same progress block a tracking item carries; for an untracked preview
    /// `value` is 0 and the `+` bound still reflects the total.
    pub progress: ProgressDto,
    /// Bonus-chapter counter; present for chapter-based media types only.
    pub bonus: Option<BonusProgressDto>,
    /// Row-based chapter counters; present for chapter-based media types only.
    pub chapter_counts: Option<ChapterCountsDto>,
}

/// Everything the media card displays, read from local data only (no live
/// provider fetch, no official-source resolve or enrich — those are jobs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaCardMediaDto {
    pub provider: String,
    pub external_id: String,
    pub media_type: String,
    pub title: String,
    pub title_english: Option<String>,
    pub title_native: Option<String>,
    pub title_russian: Option<String>,
    pub poster_url: Option<String>,
    pub media_status: Option<String>,
    pub score: Option<f64>,
    pub format_type: Option<String>,
    pub year: Option<i16>,
    /// Provider-declared counts. `progress.total` may be higher when the
    /// chapter tables know more (official sources raise the badge).
    pub episodes: Option<i32>,
    pub chapters: Option<i32>,
    pub volumes: Option<i32>,
    pub pages: Option<i32>,
    pub runtime_minutes: Option<i32>,
    pub playtime_hours: Option<i32>,
    pub genres: Vec<String>,
    pub themes: Vec<String>,
    pub description: Option<String>,
    pub authors: Vec<String>,
    pub artists: Vec<String>,
    pub studios: Vec<String>,
    pub publishers: Vec<String>,
    pub aired_from: Option<chrono::NaiveDate>,
    pub aired_to: Option<chrono::NaiveDate>,
    pub premiered_season: Option<String>,
    pub premiered_year: Option<i16>,
    pub broadcast: Option<String>,
    pub source: Option<String>,
    pub duration: Option<String>,
    pub completed: Option<bool>,
    pub licensed: Option<bool>,
    pub mal_id: Option<i64>,
    pub shikimori_id: Option<i64>,
    pub seasons: Option<i32>,
}

/// `POST /api/v1/tracking` body: add a title that is already known locally
/// (a media row or a search catalog entry) to the user's list.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddToTrackingRequest {
    pub provider: String,
    pub external_id: String,
    pub media_type: String,
    /// Tracking status key; defaults to `planned` when omitted.
    #[serde(default)]
    pub status: Option<String>,
}

/// One episode row of an anime's catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeDto {
    pub episode_number: i32,
    pub title_en: Option<String>,
    pub title_ru: Option<String>,
    pub title_jp: Option<String>,
    pub air_date: Option<chrono::NaiveDate>,
    pub duration_minutes: Option<i32>,
    pub watched: bool,
}

/// `GET /api/v1/media/{provider}/{external_id}/episodes` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodesResponse {
    pub items: Vec<EpisodeDto>,
    /// Highest watched episode number (0 when nothing is watched).
    pub watched: i32,
    /// Number of episode rows returned.
    pub total: usize,
}

/// `POST .../episodes/{n}/watched` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetWatchedRequest {
    pub watched: bool,
}

/// `POST .../episodes/{n}/watched` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeToggleResponse {
    pub episode: EpisodeDto,
    /// Highest watched episode number after the toggle.
    pub watched: i32,
    /// Tracking entry progress after the sync; `None` when the title is not
    /// tracked.
    pub progress: Option<i32>,
}

/// One chapter row of a chapter-based title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterDto {
    /// Storage key: positive for main chapters, negative for bonus rows.
    pub chapter_number: i32,
    pub volume: Option<i32>,
    pub title_en: Option<String>,
    pub title_ru: Option<String>,
    pub release_date: Option<chrono::NaiveDate>,
    pub read: bool,
    /// Bonus rows are excluded from the read-progress denominator.
    pub is_bonus: bool,
    /// Original label of a bonus row (`49.5`), `None` for main rows.
    pub label: Option<String>,
    /// Display form of the number (`12`, `12.5`, `бонус 3`).
    pub display: String,
}

/// `GET /api/v1/media/{provider}/{external_id}/chapters` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChaptersResponse {
    pub items: Vec<ChapterDto>,
    /// Highest main chapter number marked read (0 when nothing is read).
    pub read: i32,
    pub main_total: i32,
    pub bonus_total: i32,
    /// Tracking entry progress; `None` when the title is not tracked.
    pub progress: Option<i32>,
}

/// `POST .../chapters/{n}/read` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetReadRequest {
    pub read: bool,
}

/// `POST .../chapters/{n}/read` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterToggleResponse {
    pub chapter: ChapterDto,
    /// Highest main chapter number marked read after the toggle.
    pub read: i32,
    /// Tracking entry progress after the sync; `None` when the title is not
    /// tracked.
    pub progress: Option<i32>,
}

/// One release event of the calendar feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarEventDto {
    pub provider: String,
    pub external_id: String,
    pub media_type: String,
    pub title: String,
    pub poster_url: Option<String>,
    /// `None` for year-section entries ("whenever in {year}").
    pub date: Option<chrono::NaiveDate>,
    /// `episode` or `premiere`.
    pub kind: String,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    /// `S2 E5`, `E12` or `Премьера`.
    pub label: String,
    /// Family key (`anime`, `movie`, ...); empty string when unfiltered metadata.
    pub family: String,
    pub is_past: bool,
}

/// One ISO week of the month with its events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarWeekDto {
    pub label: String,
    pub events: Vec<CalendarEventDto>,
}

/// A family filter tab with its whole-month count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarTabDto {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub active: bool,
}

/// `GET /api/v1/calendar?year=&month=&family=` body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarResponse {
    pub year: i32,
    pub month: u32,
    /// The requested family key; empty string = all families.
    pub family: String,
    pub tabs: Vec<CalendarTabDto>,
    pub weeks: Vec<CalendarWeekDto>,
    pub year_section: Vec<CalendarEventDto>,
    pub year_section_title: String,
    pub is_empty: bool,
}

/// One status slice of the overview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCountDto {
    pub status: String,
    pub count: i32,
    pub percentage: i32,
}

/// Tracking overview block of `GET /api/v1/stats`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsOverviewDto {
    pub total_titles: i32,
    pub completed_count: i32,
    pub completion_rate: f64,
    pub top_category: Option<String>,
    pub status_counts: Vec<StatusCountDto>,
}

/// Raw activity day (no HTML, no gaps filled).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityDayDto {
    pub date: chrono::NaiveDate,
    pub count: i32,
}

/// Progress of one tracked title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TitleProgressDto {
    pub id: Uuid,
    pub title: String,
    pub progress: i32,
    pub episodes: Option<i32>,
    pub status: String,
    pub percentage: i32,
}

/// `GET /api/v1/stats` body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsResponse {
    pub overview: StatsOverviewDto,
    /// Days that have at least one logged action, ascending by date.
    pub activity: Vec<ActivityDayDto>,
    pub activity_total: i32,
    pub activity_year: i32,
    pub progress: Vec<TitleProgressDto>,
}

/// `GET /api/v1/settings` and `PATCH` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsResponse {
    pub username: String,
    pub email: String,
    /// Absent when the user has never picked a header search type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_search_type: Option<String>,
    pub telegram_chat_id: Option<String>,
    pub telegram_notifications_enabled: bool,
}

/// `PATCH /api/v1/settings` body. Every field is optional; `default_search_type:
/// ""` clears the selection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsPatch {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub default_search_type: Option<String>,
}

/// `POST /api/v1/settings/password` body.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordChangeRequest {
    pub current_password: String,
    pub new_password: String,
}

/// `POST /api/v1/settings/telegram` body. `chat_id: ""` disables notifications.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramSettingsRequest {
    #[serde(default)]
    pub chat_id: String,
}

/// `POST /api/v1/settings/telegram/test` response (`202`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramTestResponse {
    pub sent: bool,
}

/// `POST /api/v1/tracking/manual` body: a hand-entered title.
///
/// `title`, `media_type` are required; `status` defaults to `planned`. Metrics
/// that do not belong to the chosen media type are dropped server-side, the
/// same rule the HTML form applies.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualAddRequest {
    pub title: String,
    pub media_type: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub poster_url: Option<String>,
    #[serde(default)]
    pub year: Option<i16>,
    #[serde(default)]
    pub episodes: Option<i32>,
    #[serde(default)]
    pub chapters: Option<i32>,
    #[serde(default)]
    pub volumes: Option<i32>,
    #[serde(default)]
    pub pages: Option<i32>,
    #[serde(default)]
    pub runtime_minutes: Option<i32>,
    #[serde(default)]
    pub playtime_hours: Option<i32>,
}

/// `DELETE /api/v1/account` body: the current password proves intent.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteAccountRequest {
    pub password: String,
}

/// One TMDB season of a series with its watched counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonDto {
    pub season_number: i32,
    pub name: String,
    pub episode_count: i32,
    pub watched_count: i32,
    pub all_watched: bool,
}

/// `GET /api/v1/media/tmdb/{external_id}/seasons` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonsResponse {
    pub items: Vec<SeasonDto>,
}

/// One TMDB episode of a season.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmdbEpisodeDto {
    pub season_number: i32,
    pub episode_number: i32,
    pub title: Option<String>,
    pub overview: Option<String>,
    /// Raw TMDB still path (`/abc.jpg`); the client builds the proxied URL as
    /// `/tmdb-image/{path without the leading slash}`. `None` when the episode
    /// has no still.
    pub still_path: Option<String>,
    pub air_date: Option<chrono::NaiveDate>,
    pub duration_minutes: Option<i32>,
    pub watched: bool,
}

/// `GET /api/v1/media/tmdb/{external_id}/seasons/{season}/episodes` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonEpisodesResponse {
    pub season_number: i32,
    pub total: usize,
    pub items: Vec<TmdbEpisodeDto>,
}

/// `POST .../seasons/{season}/watched` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonToggleResponse {
    pub season: SeasonDto,
    /// Total watched episodes across all seasons of the series.
    pub watched: i32,
    /// Tracking entry progress after the sync; `None` when not tracked.
    pub progress: Option<i32>,
}

/// `POST .../seasons/{season}/episodes/{episode}/watched` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmdbEpisodeToggleResponse {
    pub episode: TmdbEpisodeDto,
    pub season: SeasonDto,
    /// Total watched episodes across all seasons of the series.
    pub watched: i32,
    /// Tracking entry progress after the sync; `None` when not tracked.
    pub progress: Option<i32>,
}
