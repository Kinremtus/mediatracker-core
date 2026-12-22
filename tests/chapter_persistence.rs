mod common;

use mediatracker::services::chapters::{
    bonus_progress, count_read, format_chapter, get_chapter, get_chapters, parse_chapter, set_read,
    step_bonus_read, store_chapters_mu, update_progress_from_read,
};
use uuid::Uuid;

const SERIES_ID: i64 = 999_999_992;
const FIXTURE_USERNAME: &str = "test_chapter_persistence_user";
const FIXTURE_EMAIL: &str = "<SECRET: MailDetector>";

async fn setup() -> (common::TestContext, Uuid) {
    let ctx = common::TestContext::new().await;

    sqlx::query("DELETE FROM users WHERE username = $1")
        .bind(FIXTURE_USERNAME)
        .execute(&ctx.pool)
        .await
        .expect("delete fixture user");

    sqlx::query(
        "INSERT INTO users (username, email, password_hash, role) \
         VALUES ($1, $2, 'fakehash', 'user')",
    )
    .bind(FIXTURE_USERNAME)
    .bind(FIXTURE_EMAIL)
    .execute(&ctx.pool)
    .await
    .expect("create fixture user");

    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE username = $1")
        .bind(FIXTURE_USERNAME)
        .fetch_one(&ctx.pool)
        .await
        .expect("get user id");

    sqlx::query("DELETE FROM series_chapters WHERE external_id = $1")
        .bind(SERIES_ID.to_string())
        .execute(&ctx.pool)
        .await
        .expect("delete stale chapters");

    (ctx, user_id)
}

fn series_str() -> String {
    SERIES_ID.to_string()
}

async fn insert_chapter(ctx: &common::TestContext, chapter_number: i32) {
    sqlx::query(
        r#"
        INSERT INTO series_chapters
            (provider, external_id, chapter_number)
        VALUES
            ('mangaupdates', $1, $2)
        ON CONFLICT (provider, external_id, chapter_number) WHERE NOT is_bonus DO NOTHING
        "#,
    )
    .bind(series_str())
    .bind(chapter_number)
    .execute(&ctx.pool)
    .await
    .expect("insert chapter");
}

async fn insert_bonus(ctx: &common::TestContext, chapter_number: i32) {
    sqlx::query(
        "INSERT INTO series_chapters \
             (provider, external_id, chapter_number, is_bonus) \
         VALUES ('mangaupdates', $1, $2, TRUE)",
    )
    .bind(series_str())
    .bind(chapter_number)
    .execute(&ctx.pool)
    .await
    .expect("insert bonus chapter");
}

async fn fixture_tracking(ctx: &common::TestContext, user_id: Uuid, initial_progress: i32) -> Uuid {
    let (media_id,): (Uuid,) = sqlx::query_as(
        r#"
        INSERT INTO media_items
            (provider, external_id, media_type, title)
        VALUES
            ('mangaupdates', $1, 'manga', 'Persistence Manga')
        RETURNING id
        "#,
    )
    .bind(series_str())
    .fetch_one(&ctx.pool)
    .await
    .expect("insert media_items");

    sqlx::query(
        r#"
        INSERT INTO tracking_entries
            (user_id, media_id, status, progress)
        VALUES
            ($1, $2, 'in_progress', $3)
        "#,
    )
    .bind(user_id)
    .bind(media_id)
    .bind(initial_progress)
    .execute(&ctx.pool)
    .await
    .expect("insert tracking_entries");

    media_id
}

async fn read_progress(ctx: &common::TestContext, user_id: Uuid, media_id: Uuid) -> i32 {
    let (p,): (i32,) = sqlx::query_as(
        "SELECT progress FROM tracking_entries WHERE user_id = $1 AND media_id = $2",
    )
    .bind(user_id)
    .bind(media_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("read progress");
    p
}

/// Reads the per-user chapter progress row. `None` means no row exists (unread).
async fn read_progress_read(
    ctx: &common::TestContext,
    user_id: Uuid,
    chapter_number: i32,
) -> Option<bool> {
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT read FROM user_chapter_progress \
         WHERE user_id = $1 AND provider = 'mangaupdates' AND external_id = $2 AND chapter_number = $3",
    )
    .bind(user_id)
    .bind(series_str())
    .bind(chapter_number)
    .fetch_optional(&ctx.pool)
    .await
    .expect("read progress read");
    row.map(|(v,)| v)
}

async fn read_progress_read_at(
    ctx: &common::TestContext,
    user_id: Uuid,
    chapter_number: i32,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let row: Option<(Option<chrono::DateTime<chrono::Utc>>,)> = sqlx::query_as(
        "SELECT read_at FROM user_chapter_progress \
         WHERE user_id = $1 AND provider = 'mangaupdates' AND external_id = $2 AND chapter_number = $3",
    )
    .bind(user_id)
    .bind(series_str())
    .bind(chapter_number)
    .fetch_optional(&ctx.pool)
    .await
    .expect("read read_at");
    row.and_then(|(v,)| v)
}

// --- Unit tests (no DB) -----------------------

#[test]
fn format_chapter_integer() {
    assert_eq!(format_chapter(100), "1");
    assert_eq!(format_chapter(200), "2");
    assert_eq!(format_chapter(1000), "10");
}

#[test]
fn format_chapter_fractional() {
    assert_eq!(format_chapter(1050), "10.5");
    assert_eq!(format_chapter(250), "2.5");
    assert_eq!(format_chapter(1), "0.01");
}

#[test]
fn parse_chapter_integer() {
    assert_eq!(parse_chapter("1"), Some(100));
    assert_eq!(parse_chapter("10"), Some(1000));
}

#[test]
fn parse_chapter_fractional() {
    assert_eq!(parse_chapter("10.5"), Some(1050));
    assert_eq!(parse_chapter("1.1"), Some(110));
    assert_eq!(parse_chapter("0.01"), Some(1));
}

#[test]
fn parse_chapter_invalid() {
    assert_eq!(parse_chapter("abc"), None);
    assert_eq!(parse_chapter(""), None);
    assert_eq!(parse_chapter("1.2.3"), None);
}

// --- DB integration tests ---------------------

#[tokio::test]
async fn set_read_roundtrip() {
    let (ctx, user_id) = setup().await;
    insert_chapter(&ctx, 10).await;

    let updated = set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 10, true)
        .await
        .expect("set true");
    assert!(updated);
    assert!(
        read_progress_read_at(&ctx, user_id, 10).await.is_some(),
        "read_at must be set"
    );
    assert_eq!(read_progress_read(&ctx, user_id, 10).await, Some(true));

    let updated = set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 10, false)
        .await
        .expect("set false");
    assert!(updated);
    assert!(
        read_progress_read_at(&ctx, user_id, 10).await.is_none(),
        "read_at must be cleared"
    );
}

#[tokio::test]
async fn set_read_bulk_fills_below_and_cascades_above() {
    let (ctx, user_id) = setup().await;
    for n in 1..=5 {
        insert_chapter(&ctx, n * 100).await;
    }

    set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 300, true)
        .await
        .expect("mark 3");
    for n in 1..=3 {
        assert_eq!(
            read_progress_read(&ctx, user_id, n * 100).await,
            Some(true),
            "ch {n} must be read after bulk-fill from ch 3"
        );
    }
    for n in 4..=5 {
        assert_eq!(
            read_progress_read(&ctx, user_id, n * 100).await,
            None,
            "ch {n} must remain unread (above the bulk-fill point)"
        );
    }

    set_read(
        &ctx.pool,
        user_id,
        "mangaupdates",
        &series_str(),
        300,
        false,
    )
    .await
    .expect("unread 3");
    for n in 1..=2 {
        assert_eq!(
            read_progress_read(&ctx, user_id, n * 100).await,
            Some(true),
            "ch {n} must stay read (below the un-check point)"
        );
    }
    // ch 3 had a progress row (it was bulk-filled), so un-checking flips it to
    // read=false. ch 4-5 never had a row: per-user progress treats an absent
    // row as unread, so they must simply not be read.
    assert_eq!(
        read_progress_read(&ctx, user_id, 300).await,
        Some(false),
        "ch 3 must cascade-unread to the un-check point"
    );
    for n in 4..=5 {
        assert_ne!(
            read_progress_read(&ctx, user_id, n * 100).await,
            Some(true),
            "ch {n} must not be read (absent progress row)"
        );
    }
}

#[tokio::test]
async fn bonus_read_cascades_within_the_bonus_list_only() {
    let (ctx, user_id) = setup().await;
    for n in 1..=3 {
        insert_chapter(&ctx, n * 100).await;
    }
    // Bonus rows are keyed by negative numbers, oldest-first: -300, -200, -100.
    // The list renders them ascending, so -300 is displayed above -200.
    for n in 1..=3 {
        insert_bonus(&ctx, -n * 100).await;
    }

    set_read(
        &ctx.pool,
        user_id,
        "mangaupdates",
        &series_str(),
        -200,
        true,
    )
    .await
    .expect("mark bonus 2");

    for n in [-300, -200] {
        assert_eq!(
            read_progress_read(&ctx, user_id, n).await,
            Some(true),
            "bonus {n} must be read (above or at the click)"
        );
    }
    assert_ne!(
        read_progress_read(&ctx, user_id, -100).await,
        Some(true),
        "the bonus below the clicked row must stay unread"
    );
    for n in 1..=3 {
        assert_ne!(
            read_progress_read(&ctx, user_id, n * 100).await,
            Some(true),
            "main chapter {n} must not be swept by a bonus click"
        );
    }
}

#[tokio::test]
async fn count_read_returns_max_chapter_number_div_100() {
    let (ctx, user_id) = setup().await;
    insert_chapter(&ctx, 100).await;
    insert_chapter(&ctx, 200).await;
    insert_chapter(&ctx, 300).await;

    set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 300, true)
        .await
        .expect("mark 3");

    let n = count_read(&ctx.pool, user_id, "mangaupdates", &series_str())
        .await
        .expect("count");
    assert_eq!(n, 3, "must return highest read ch / 100");
}

#[tokio::test]
async fn update_progress_from_read_mirrors_read_count() {
    let (ctx, user_id) = setup().await;

    let media_id = fixture_tracking(&ctx, user_id, 5).await;
    update_progress_from_read(&ctx.pool, user_id, media_id, 10)
        .await
        .expect("update to 10");
    assert_eq!(read_progress(&ctx, user_id, media_id).await, 10);

    update_progress_from_read(&ctx.pool, user_id, media_id, 3)
        .await
        .expect("update to 3");
    assert_eq!(
        read_progress(&ctx, user_id, media_id).await,
        3,
        "progress mirrors the highest read chapter"
    );
}

#[tokio::test]
async fn store_chapters_mu_creates_skeleton() {
    let (ctx, user_id) = setup().await;
    let inserted = store_chapters_mu(&ctx.pool, SERIES_ID, 5)
        .await
        .expect("store 5");
    assert_eq!(inserted, 5, "must insert 5 chapters");

    let chapters = get_chapters(&ctx.pool, "mangaupdates", &series_str(), user_id)
        .await
        .expect("get chapters");
    assert_eq!(chapters.len(), 5);
    assert_eq!(chapters[0].chapter_number, 100);
    assert_eq!(chapters[4].chapter_number, 500);

    let ch = get_chapter(&ctx.pool, "mangaupdates", &series_str(), 300, user_id)
        .await
        .expect("get ch 3")
        .expect("ch 3 must exist");
    assert!(!ch.read);
}

#[tokio::test]
async fn store_chapters_mu_idempotent() {
    let (ctx, user_id) = setup().await;
    store_chapters_mu(&ctx.pool, SERIES_ID, 3)
        .await
        .expect("store 3 first time");
    let inserted = store_chapters_mu(&ctx.pool, SERIES_ID, 3)
        .await
        .expect("store 3 again");
    assert_eq!(
        inserted, 0,
        "second store must be idempotent (0 rows affected)"
    );

    let chapters = get_chapters(&ctx.pool, "mangaupdates", &series_str(), user_id)
        .await
        .expect("get chapters");
    assert_eq!(chapters.len(), 3, "still exactly 3 chapters");
}

#[tokio::test]
async fn fractional_chapter_roundtrip() {
    let (ctx, user_id) = setup().await;
    insert_chapter(&ctx, 1050).await;

    let ch = get_chapter(&ctx.pool, "mangaupdates", &series_str(), 1050, user_id)
        .await
        .expect("get 10.5")
        .expect("must exist");
    assert_eq!(ch.chapter_number, 1050);
    assert_eq!(ch.formatted(), "10.5");
    assert!(!ch.read);

    set_read(
        &ctx.pool,
        user_id,
        "mangaupdates",
        &series_str(),
        1050,
        true,
    )
    .await
    .expect("read 10.5");
    let ch = get_chapter(&ctx.pool, "mangaupdates", &series_str(), 1050, user_id)
        .await
        .expect("get 10.5 again")
        .expect("must exist");
    assert!(ch.read);
}

/// Regression (prod 2026-10-09): bonus rows used to share chapter_number 0, so
/// the bulk-fill `INSERT ... SELECT ... ON CONFLICT DO UPDATE` crashed with
/// "cannot affect row a second time" -> the handler returned an empty body and
/// the clicked chapter vanished. Bonus rows must be excluded from bulk-fill.
#[tokio::test]
async fn set_read_bulk_fill_ignores_bonus_rows() {
    let (ctx, user_id) = setup().await;
    for n in 1..=3 {
        insert_chapter(&ctx, n * 100).await;
    }
    // Two bonus rows carrying the legacy shared number 0 (the partial unique
    // index covers main rows only, so this is allowed).
    for _ in 0..2 {
        sqlx::query(
            "INSERT INTO series_chapters (provider, external_id, chapter_number, is_bonus) \
             VALUES ('mangaupdates', $1, 0, TRUE)",
        )
        .bind(series_str())
        .execute(&ctx.pool)
        .await
        .expect("insert bonus row");
    }

    let updated = set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 200, true)
        .await
        .expect("bulk-fill must not crash on bonus rows");
    assert!(updated, "the main chapter must be marked");
    assert_eq!(read_progress_read(&ctx, user_id, 200).await, Some(true));
    assert_eq!(
        read_progress_read(&ctx, user_id, 0).await,
        None,
        "bonus rows must not be bulk-filled"
    );
}

/// A single bonus row (negative counter, migration 029) flips on its own and
/// never joins the main cascade.
#[tokio::test]
async fn set_read_flips_bonus_row_individually() {
    let (ctx, user_id) = setup().await;
    insert_chapter(&ctx, 100).await;
    sqlx::query(
        "INSERT INTO series_chapters (provider, external_id, chapter_number, is_bonus) \
         VALUES ('mangaupdates', $1, -100, TRUE)",
    )
    .bind(series_str())
    .execute(&ctx.pool)
    .await
    .expect("insert bonus row");

    set_read(
        &ctx.pool,
        user_id,
        "mangaupdates",
        &series_str(),
        -100,
        true,
    )
    .await
    .expect("mark bonus");
    assert_eq!(read_progress_read(&ctx, user_id, -100).await, Some(true));

    // Marking the main chapter read must not touch the bonus.
    set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 100, true)
        .await
        .expect("mark main");
    assert_eq!(read_progress_read(&ctx, user_id, -100).await, Some(true));

    // Un-checking the bonus must flip only the bonus, not the main cascade.
    set_read(
        &ctx.pool,
        user_id,
        "mangaupdates",
        &series_str(),
        -100,
        false,
    )
    .await
    .expect("unmark bonus");
    assert_eq!(read_progress_read(&ctx, user_id, -100).await, Some(false));
    assert_eq!(read_progress_read(&ctx, user_id, 100).await, Some(true));
}

/// `bonus_progress` reports read/total bonus chapters, independent of main.
#[tokio::test]
async fn bonus_progress_counts_read_bonus_only() {
    let (ctx, user_id) = setup().await;
    insert_chapter(&ctx, 100).await;
    for key in [-100, -200] {
        sqlx::query(
            "INSERT INTO series_chapters \
                 (provider, external_id, chapter_number, is_bonus, chapter_label) \
             VALUES ('mangaupdates', $1, $2, TRUE, $3)",
        )
        .bind(series_str())
        .bind(key)
        .bind((-key / 100).to_string())
        .execute(&ctx.pool)
        .await
        .expect("insert bonus row");
    }

    // Click the TOP bonus (-200, displayed first): the cascade covers only the
    // rows above the click, so exactly this one becomes read.
    set_read(
        &ctx.pool,
        user_id,
        "mangaupdates",
        &series_str(),
        -200,
        true,
    )
    .await
    .expect("mark bonus");
    set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 100, true)
        .await
        .expect("mark main");

    let (read, total) = bonus_progress(&ctx.pool, user_id, "mangaupdates", &series_str())
        .await
        .expect("bonus progress");
    assert_eq!((read, total), (1, 2), "one of two bonuses is read");
}

/// `step_bonus_read(+1)` marks the oldest unread bonus; `-1` unmarks the newest
/// read one. The counter stays derived from the same flags the checkboxes write.
#[tokio::test]
async fn step_bonus_read_marks_oldest_unread_and_unmarks_newest_read() {
    let (ctx, user_id) = setup().await;
    for key in [-300, -200, -100] {
        sqlx::query(
            "INSERT INTO series_chapters \
                 (provider, external_id, chapter_number, is_bonus, chapter_label) \
             VALUES ('mangaupdates', $1, $2, TRUE, $3)",
        )
        .bind(series_str())
        .bind(key)
        .bind((-key / 100).to_string())
        .execute(&ctx.pool)
        .await
        .expect("insert bonus row");
    }

    assert!(
        step_bonus_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 1)
            .await
            .expect("step +1")
    );
    assert_eq!(read_progress_read(&ctx, user_id, -300).await, Some(true));

    assert!(
        step_bonus_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 1)
            .await
            .expect("step +1 again")
    );
    assert_eq!(read_progress_read(&ctx, user_id, -200).await, Some(true));

    assert!(
        step_bonus_read(&ctx.pool, user_id, "mangaupdates", &series_str(), -1)
            .await
            .expect("step -1")
    );
    assert_eq!(
        read_progress_read(&ctx, user_id, -200).await,
        Some(false),
        "the newest read bonus is unmarked first"
    );
    assert_eq!(read_progress_read(&ctx, user_id, -300).await, Some(true));

    let (read, total) = bonus_progress(&ctx.pool, user_id, "mangaupdates", &series_str())
        .await
        .expect("bonus progress");
    assert_eq!((read, total), (1, 3));
}

/// Regression: a manual bonus row is keyed 0 while a MU "preview" chapter 0 is
/// a MAIN row. Un-checking chapter 0 must flip only the bonus row — the main
/// cascade (`chapter_number >= 0`) would otherwise sweep every main chapter.
#[tokio::test]
async fn uncheck_manual_bonus_zero_does_not_sweep_main() {
    let (ctx, user_id) = setup().await;
    for n in [100, 200, 300] {
        insert_chapter(&ctx, n).await;
    }
    sqlx::query(
        "INSERT INTO series_chapters \
             (provider, external_id, chapter_number, is_bonus) \
         VALUES ('mangaupdates', $1, 0, TRUE)",
    )
    .bind(series_str())
    .execute(&ctx.pool)
    .await
    .expect("seed manual bonus row");

    for n in [0, 100, 200, 300] {
        sqlx::query(
            "INSERT INTO user_chapter_progress \
                 (user_id, provider, external_id, chapter_number, read, read_at) \
             VALUES ($1, 'mangaupdates', $2, $3, TRUE, NOW())",
        )
        .bind(user_id)
        .bind(series_str())
        .bind(n)
        .execute(&ctx.pool)
        .await
        .expect("seed progress");
    }

    assert!(
        set_read(&ctx.pool, user_id, "mangaupdates", &series_str(), 0, false)
            .await
            .expect("uncheck bonus 0")
    );

    for n in [100, 200, 300] {
        assert_eq!(
            read_progress_read(&ctx, user_id, n).await,
            Some(true),
            "main chapter {n} must stay read"
        );
    }
    assert_eq!(
        read_progress_read(&ctx, user_id, 0).await,
        Some(false),
        "the bonus row itself is flipped"
    );
}
