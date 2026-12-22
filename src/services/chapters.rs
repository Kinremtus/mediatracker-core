use sqlx::PgPool;

/// Chapter rows are stored under the media identity `(provider, external_id)`.
async fn chapter_key(_pool: &PgPool, provider: &str, external_id: &str) -> (String, String) {
    (provider.to_string(), external_id.to_string())
}

/// Chapter as returned to the template layer.
#[derive(Debug, Clone)]
pub struct StoredChapter {
    pub chapter_number: i32,
    pub volume: Option<i32>,
    pub title_en: Option<String>,
    pub title_ru: Option<String>,
    pub release_date: Option<chrono::NaiveDate>,
    pub read: bool,
    /// Bonus rows ('00' prologue, non-numeric special, duplicate number). They
    /// are excluded from the read-progress denominator (design :111).
    pub is_bonus: bool,
    /// Display label for bonus rows (original number '49.5' or the counter for
    /// unnumbered specials, migration 029); `None` for main rows.
    pub label: Option<String>,
}

impl StoredChapter {
    pub fn formatted(&self) -> String {
        // Display label first: bonus rows (original number / counter) and
        // split parts carry one when present.
        if let Some(label) = &self.label {
            return label.clone();
        }
        if self.is_bonus {
            // Fallback for pre-apply rows: show the key's magnitude
            // (`saturating_abs` avoids the i32::MIN overflow panic).
            format_chapter(self.chapter_number.saturating_abs())
        } else {
            format_chapter(self.chapter_number)
        }
    }
}

// Chapter number stored in DB as integer * 100 (1050 = chapter 10.5,
// 1 = chapter 0.01, 100 = chapter 1). UI helpers format it back.

/// Format chapter number for display:
/// 100 -> "1", 1050 -> "10.5", 1 -> "0.01", 10110 -> "101.1".
pub fn format_chapter(chapter_number: i32) -> String {
    let whole = chapter_number / 100;
    let frac = chapter_number % 100;
    if frac == 0 {
        format!("{}", whole)
    } else if frac % 10 == 0 {
        format!("{}.{}", whole, frac / 10)
    } else {
        format!("{}.{:02}", whole, frac)
    }
}

/// Parse a chapter string like "10", "10.5" or "0.01" into the stored integer
/// (scale x100). The fractional part is normalized to exactly two digits:
/// "10.5" -> 1050, "0.01" -> 1, "101.1" -> 10110, "10.05" -> 1005.
/// Digits beyond the second are ignored. Negative numbers are rejected.
pub fn parse_chapter(s: &str) -> Option<i32> {
    let s = s.trim();
    if s.starts_with('-') {
        return None;
    }
    let parts: Vec<&str> = s.split('.').collect();
    match parts.len() {
        1 => {
            let whole: i32 = parts[0].parse().ok()?;
            if whole < 0 {
                return None;
            }
            Some(whole * 100)
        }
        2 => {
            let whole: i32 = parts[0].parse().ok()?;
            if whole < 0 {
                return None;
            }
            let frac_str = parts[1];
            let mut chars = frac_str.chars();
            let d1 = chars.next()?.to_digit(10)? as i32;
            let d2 = match chars.next() {
                Some(c) => c.to_digit(10)? as i32,
                None => 0,
            };
            Some(whole * 100 + d1 * 10 + d2)
        }
        _ => None,
    }
}

/// Sync `media_items.chapters` from the stored chapter rows: the value is
/// `MAX(chapter_number) / 100` (chapter numbers are stored at x100 scale;
/// split parts like `479-2` -> 47902 floor back to chapter 479) and an
/// existing value is never lowered. Runs inside the caller's transaction via
/// the passed connection so the card denominator can never disagree with the
/// rows.
///
/// The two keys differ on purpose: `media_items` is keyed by the incoming
/// (MangaUpdates) identity, while the chapter rows live under the resolved key
/// (design :73-78). Updating `media_items` by the resolved key would match no
/// row at all and silently leave the denominator stale.
async fn sync_media_items_chapters(
    conn: &mut sqlx::PgConnection,
    media_provider: &str,
    media_external_id: &str,
    rows_provider: &str,
    rows_external_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        UPDATE media_items
        SET chapters = GREATEST(COALESCE(media_items.chapters, 0), sub.max_ch)
        FROM (
            SELECT (MAX(chapter_number) / 100) AS max_ch
            FROM series_chapters
            WHERE provider = $3 AND external_id = $4
        ) AS sub
        WHERE media_items.provider = $1
          AND media_items.external_id = $2
          AND NOT COALESCE(media_items.chapters_manual, FALSE)
          AND sub.max_ch > COALESCE(media_items.chapters, 0)
        "#,
    )
    .bind(media_provider)
    .bind(media_external_id)
    .bind(rows_provider)
    .bind(rows_external_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// `(chapters, chapters_manual, chapters_source)` for one media item, or `None`
/// when the item is unknown. The drawer uses this to surface the manual override
/// over a live provider fetch.
///
/// Reads the `media_items` row itself by its provider identity.
#[allow(clippy::type_complexity)]
pub async fn get_chapter_meta(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
) -> Result<Option<(Option<i32>, bool, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT chapters, chapters_manual, chapters_source \
         FROM media_items WHERE provider = $1 AND external_id = $2",
    )
    .bind(provider)
    .bind(external_id)
    .fetch_optional(pool)
    .await
}

/// Insert skeleton rows for every integer chapter `1..=n` (stored x100) under
/// `(provider, external_id)`. Idempotent (`ON CONFLICT DO NOTHING`).
pub(crate) async fn ensure_chapter_skeleton(
    conn: &mut sqlx::PgConnection,
    provider: &str,
    external_id: &str,
    n: i32,
) -> Result<(), sqlx::Error> {
    if n <= 0 {
        return Ok(());
    }
    let nums: Vec<i32> = (1..=n).map(|c| c * 100).collect();
    sqlx::query(
        "INSERT INTO series_chapters (provider, external_id, chapter_number) \
         SELECT $1, $2, u.chapter_number FROM UNNEST($3::int[]) AS u(chapter_number) \
           ON CONFLICT (provider, external_id, chapter_number) WHERE NOT is_bonus DO NOTHING",
    )
    .bind(provider)
    .bind(external_id)
    .bind(&nums)
    .execute(conn)
    .await?;
    Ok(())
}

/// Store a user-supplied count as ground truth. Also extends the skeleton so the
/// drawer can display/tick chapters beyond the auto count. Transactional: the
/// value and its skeleton move together.
pub async fn set_manual_chapters(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
    chapters: i32,
) -> Result<(), sqlx::Error> {
    let chapters = chapters.max(0);
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE media_items \
         SET chapters = $3, chapters_manual = TRUE, chapters_source = 'manual', \
             updated_at = NOW() \
         WHERE provider = $1 AND external_id = $2",
    )
    .bind(provider)
    .bind(external_id)
    .bind(chapters)
    .execute(&mut *tx)
    .await?;
    ensure_chapter_skeleton(&mut tx, &key_provider, &key_external_id, chapters).await?;
    tx.commit().await?;
    Ok(())
}

/// Drop the manual override. `chapters` is intentionally left untouched until the
/// next automatic refresh rewrites it (a transient provider failure must not blank
/// the denominator).
pub async fn clear_manual_chapters(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE media_items \
         SET chapters_manual = FALSE, chapters_source = NULL, updated_at = NOW() \
         WHERE provider = $1 AND external_id = $2",
    )
    .bind(provider)
    .bind(external_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Insert chapter skeleton `1..=latest_chapter` in the DB. UNIQUE (provider,
/// external_id, chapter_number) makes the operation idempotent.
///
/// Skips if `latest_chapter` is 0 or None.
pub async fn store_chapters_mu(
    pool: &PgPool,
    series_id: i64,
    latest_chapter: i32,
) -> Result<usize, sqlx::Error> {
    if latest_chapter <= 0 {
        return Ok(0);
    }

    let external_id = series_id.to_string();
    let (key_provider, key_external_id) = chapter_key(pool, "mangaupdates", &external_id).await;
    // Chapter 1 -> 100, chapter 2 -> 200, … (fraction goes in the low digits).
    let chapter_numbers: Vec<i32> = (1..=latest_chapter).map(|ch| ch * 100).collect();

    let mut tx = pool.begin().await?;

    let result = sqlx::query(
        r#"
        INSERT INTO series_chapters
            (provider, external_id, chapter_number)
        SELECT $1, $2, u.chapter_number
        FROM UNNEST($3::int[]) AS u(chapter_number)
          ON CONFLICT (provider, external_id, chapter_number) WHERE NOT is_bonus DO NOTHING
        "#,
    )
    .bind(&key_provider)
    .bind(&key_external_id)
    .bind(&chapter_numbers)
    .execute(&mut *tx)
    .await?;

    let count = result.rows_affected();

    // Sync media_items.chapters so the tracking card denominator matches the
    // stored rows.
    if count > 0 {
        sync_media_items_chapters(
            &mut tx,
            "mangaupdates",
            &external_id,
            &key_provider,
            &key_external_id,
        )
        .await?;
    }

    tx.commit().await?;
    Ok(count as usize)
}

/// Read all chapters for one manga, sorted by number ascending. The
/// `read` flag comes from the per-user progress table for `user_id`.
pub async fn get_chapters(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
    user_id: uuid::Uuid,
) -> Result<Vec<StoredChapter>, sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        i32,
        Option<i32>,
        Option<String>,
        Option<String>,
        Option<chrono::NaiveDate>,
        bool,
        bool,
        Option<String>,
    )> = sqlx::query_as(
        r#"
        SELECT sc.chapter_number, sc.volume, sc.title_en, sc.title_ru,
               sc.release_date, COALESCE(p.read, FALSE), sc.is_bonus, sc.chapter_label
        FROM series_chapters sc
        LEFT JOIN user_chapter_progress p
            ON p.user_id = $3
           AND p.provider = sc.provider
           AND p.external_id = sc.external_id
           AND p.chapter_number = sc.chapter_number
        WHERE sc.provider = $1 AND sc.external_id = $2
        ORDER BY sc.chapter_number ASC
        "#,
    )
    .bind(&key_provider)
    .bind(&key_external_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(
            |(chapter_number, volume, title_en, title_ru, release_date, read, is_bonus, label)| {
                StoredChapter {
                    chapter_number,
                    volume,
                    title_en,
                    title_ru,
                    release_date,
                    read,
                    is_bonus,
                    label,
                }
            },
        )
        .collect())
}

/// Read a single chapter by (provider, external_id, chapter_number),
/// with the per-user `read` flag joined from `user_chapter_progress`.
pub async fn get_chapter(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
    chapter_number: i32,
    user_id: uuid::Uuid,
) -> Result<Option<StoredChapter>, sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    #[allow(clippy::type_complexity)]
    let row: Option<(
        i32,
        Option<i32>,
        Option<String>,
        Option<String>,
        Option<chrono::NaiveDate>,
        bool,
        bool,
        Option<String>,
    )> = sqlx::query_as(
        r#"
        SELECT sc.chapter_number, sc.volume, sc.title_en, sc.title_ru,
               sc.release_date, COALESCE(p.read, FALSE), sc.is_bonus, sc.chapter_label
        FROM series_chapters sc
        LEFT JOIN user_chapter_progress p
            ON p.user_id = $4
           AND p.provider = sc.provider
           AND p.external_id = sc.external_id
           AND p.chapter_number = sc.chapter_number
        WHERE sc.provider = $1 AND sc.external_id = $2 AND sc.chapter_number = $3
        "#,
    )
    .bind(&key_provider)
    .bind(&key_external_id)
    .bind(chapter_number)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(
        |(chapter_number, volume, title_en, title_ru, release_date, read, is_bonus, label)| {
            StoredChapter {
                chapter_number,
                volume,
                title_en,
                title_ru,
                release_date,
                read,
                is_bonus,
                label,
            }
        },
    ))
}

/// Writes go to `user_chapter_progress` keyed by `(user_id, provider,
/// external_id, chapter_number)`. The catalog table `series_chapters`
/// is only read as the source of real chapter numbers.
///
/// Main chapters (chapter_number >= 0) cascade: read N fills 1..N, unread N
/// clears N..max. Bonus chapters (chapter_number < 0, migration 029) are a
/// separate catalogue but cascade the same way INSIDE that catalogue: read N
/// fills every bonus row displayed above N (display order is
/// `chapter_number ASC` for both lists) and never touches main rows.
///
/// Returns `true` if at least one progress row was inserted/updated.
pub async fn set_read(
    pool: &PgPool,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
    chapter_number: i32,
    read: bool,
) -> Result<bool, sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    // Bonus rows are keyed by a distinct negative chapter_number (migration
    // 029). The sign alone is not enough: a manual bonus row is keyed 0 while a
    // MU "preview" chapter 0 is a MAIN row, so 0 is decided by the row itself.
    // Getting this wrong would let a main cascade (`chapter_number >= N`) sweep
    // every main chapter. A missing row behaves as main (manual ceiling).
    let is_bonus: bool = if chapter_number < 0 {
        true
    } else if chapter_number == 0 {
        sqlx::query_scalar(
            "SELECT COALESCE(bool_or(is_bonus), FALSE) FROM series_chapters \
             WHERE provider = $1 AND external_id = $2 AND chapter_number = 0",
        )
        .bind(&key_provider)
        .bind(&key_external_id)
        .fetch_one(pool)
        .await?
    } else {
        false
    };
    let result = if read {
        // Bulk-fill every skeleton chapter <= N within the clicked catalogue:
        // MAIN rows for a main click, BONUS rows for a bonus click (the two
        // lists never mix). The inserted key comes from `sc.*`, i.e. the
        // already-resolved one. Both lists render `chapter_number ASC`, so
        // "everything displayed above the clicked row" is the same predicate.
        let bulk = if is_bonus {
            sqlx::query(
                r#"
                INSERT INTO user_chapter_progress
                    (user_id, provider, external_id, chapter_number, read, read_at)
                SELECT $1, sc.provider, sc.external_id, sc.chapter_number, TRUE, NOW()
                FROM series_chapters sc
                WHERE sc.provider = $2
                  AND sc.external_id = $3
                  AND sc.chapter_number <= $4
                  AND sc.is_bonus
                ON CONFLICT (user_id, provider, external_id, chapter_number) DO UPDATE
                SET read = TRUE,
                    read_at = NOW()
                "#,
            )
            .bind(user_id)
            .bind(&key_provider)
            .bind(&key_external_id)
            .bind(chapter_number)
            .execute(pool)
            .await?
        } else {
            sqlx::query(
                r#"
                INSERT INTO user_chapter_progress
                    (user_id, provider, external_id, chapter_number, read, read_at)
                SELECT $1, sc.provider, sc.external_id, sc.chapter_number, TRUE, NOW()
                FROM series_chapters sc
                WHERE sc.provider = $2
                  AND sc.external_id = $3
                  AND sc.chapter_number <= $4
                  AND NOT sc.is_bonus
                ON CONFLICT (user_id, provider, external_id, chapter_number) DO UPDATE
                SET read = TRUE,
                    read_at = NOW()
                "#,
            )
            .bind(user_id)
            .bind(&key_provider)
            .bind(&key_external_id)
            .bind(chapter_number)
            .execute(pool)
            .await?
        };

        // Direct write for the clicked row when the bulk-fill cannot cover it.
        // Two distinct cases:
        //  - a manual-override ceiling beyond the skeleton (existing behaviour);
        //  - a bonus row that is not part of the skeleton catalogue (e.g. a
        //    manual bonus keyed 0); the bulk covers skeleton bonuses above it.
        // `media_items` is keyed by the incoming identity, NOT the resolved key.
        let manual: bool = sqlx::query_scalar(
            "SELECT COALESCE(chapters_manual, FALSE) FROM media_items \
             WHERE provider = $1 AND external_id = $2",
        )
        .bind(provider)
        .bind(external_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or(false);

        let direct = if is_bonus {
            // Only an EXISTING bonus row may be written. `provider`/`external_id`
            // come from the request path and `user_chapter_progress` has no FK to
            // `series_chapters`, so a blind VALUES insert would let a client mint
            // arbitrary progress rows.
            sqlx::query(
                r#"
                INSERT INTO user_chapter_progress
                    (user_id, provider, external_id, chapter_number, read, read_at)
                SELECT $1, sc.provider, sc.external_id, sc.chapter_number, TRUE, NOW()
                FROM series_chapters sc
                WHERE sc.provider = $2
                  AND sc.external_id = $3
                  AND sc.chapter_number = $4
                  AND sc.is_bonus
                ON CONFLICT (user_id, provider, external_id, chapter_number) DO UPDATE
                SET read = TRUE,
                    read_at = NOW()
                "#,
            )
            .bind(user_id)
            .bind(&key_provider)
            .bind(&key_external_id)
            .bind(chapter_number)
            .execute(pool)
            .await?
        } else if manual {
            sqlx::query(
                r#"
                INSERT INTO user_chapter_progress
                    (user_id, provider, external_id, chapter_number, read, read_at)
                VALUES ($1, $2, $3, $4, TRUE, NOW())
                ON CONFLICT (user_id, provider, external_id, chapter_number) DO UPDATE
                SET read = TRUE,
                    read_at = NOW()
                "#,
            )
            .bind(user_id)
            .bind(&key_provider)
            .bind(&key_external_id)
            .bind(chapter_number)
            .execute(pool)
            .await?
        } else {
            Default::default()
        };
        (bulk, direct)
    } else {
        // Un-checking a main chapter cascades to every chapter above it; a bonus
        // row is flipped on its own (its negative number must not sweep the
        // main chapters that sit above it).
        let r = if is_bonus {
            sqlx::query(
                r#"
                UPDATE user_chapter_progress
                SET read = FALSE,
                    read_at = NULL
                WHERE user_id = $1
                  AND provider = $2
                  AND external_id = $3
                  AND chapter_number = $4
                "#,
            )
            .bind(user_id)
            .bind(&key_provider)
            .bind(&key_external_id)
            .bind(chapter_number)
            .execute(pool)
            .await?
        } else {
            sqlx::query(
                r#"
                UPDATE user_chapter_progress
                SET read = FALSE,
                    read_at = NULL
                WHERE user_id = $1
                  AND provider = $2
                  AND external_id = $3
                  AND chapter_number >= $4
                "#,
            )
            .bind(user_id)
            .bind(&key_provider)
            .bind(&key_external_id)
            .bind(chapter_number)
            .execute(pool)
            .await?
        };
        (r, Default::default())
    };
    Ok(result.0.rows_affected() > 0 || result.1.rows_affected() > 0)
}

/// Highest chapter_number currently marked read for this user.
/// Returns 0 if nothing is read.
pub async fn count_read(
    pool: &PgPool,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
) -> Result<i32, sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    let row: (Option<i32>,) = sqlx::query_as(
        r#"
        SELECT MAX(sc.chapter_number)
        FROM series_chapters sc
        JOIN user_chapter_progress p
            ON p.user_id = $1
           AND p.provider = sc.provider
           AND p.external_id = sc.external_id
           AND p.chapter_number = sc.chapter_number
        WHERE sc.provider = $2
          AND sc.external_id = $3
          AND p.read = TRUE
          -- Read progress is measured over main chapters only: bonus rows
          -- ('00' prologue, special, duplicate number) would push the ratio
          -- past the real main-chapter count (design :111).
          AND NOT sc.is_bonus
        "#,
    )
    .bind(user_id)
    .bind(&key_provider)
    .bind(&key_external_id)
    .fetch_one(pool)
    .await?;
    // chapter_number is stored as ch * 100, so divide back for display
    // (integer division floors fractional progress, e.g. 10.5 -> 10).
    Ok(row.0.map(|v| v / 100).unwrap_or(0))
}

/// Read/total counts for BONUS chapters under the resolved key: `(read, total)`.
/// The main fraction keeps using `count_read` + the media counter; this powers
/// the separate "Y / N бонусных" part of the progress row.
pub async fn bonus_progress(
    pool: &PgPool,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
) -> Result<(i32, i32), sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    let row: (i64, i64) = sqlx::query_as(
        r#"
        SELECT
            COUNT(*) FILTER (WHERE sc.is_bonus AND COALESCE(p.read, FALSE)),
            COUNT(*) FILTER (WHERE sc.is_bonus)
        FROM series_chapters sc
        LEFT JOIN user_chapter_progress p
            ON p.user_id = $1
           AND p.provider = sc.provider
           AND p.external_id = sc.external_id
           AND p.chapter_number = sc.chapter_number
        WHERE sc.provider = $2 AND sc.external_id = $3
        "#,
    )
    .bind(user_id)
    .bind(&key_provider)
    .bind(&key_external_id)
    .fetch_one(pool)
    .await?;
    Ok((row.0 as i32, row.1 as i32))
}

/// Step the bonus read counter by one: `delta > 0` marks the oldest unread
/// bonus chapter read, `delta < 0` unmarks the newest read one. Returns `true`
/// when a row changed.
///
/// The counter shown in the progress row is the count of read bonus rows, so
/// stepping the same flags the checkboxes write keeps the two in sync (no
/// separate "bonus progress" number to drift).
pub async fn step_bonus_read(
    pool: &PgPool,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
    delta: i32,
) -> Result<bool, sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    if delta > 0 {
        // Oldest unread bonus first (display order is oldest-first).
        let r = sqlx::query(
            r#"
            INSERT INTO user_chapter_progress
                (user_id, provider, external_id, chapter_number, read, read_at)
            SELECT $1, sc.provider, sc.external_id, sc.chapter_number, TRUE, NOW()
            FROM series_chapters sc
            WHERE sc.provider = $2
              AND sc.external_id = $3
              AND sc.is_bonus
              AND NOT EXISTS (
                  SELECT 1 FROM user_chapter_progress p
                  WHERE p.user_id = $1
                    AND p.provider = sc.provider
                    AND p.external_id = sc.external_id
                    AND p.chapter_number = sc.chapter_number
                    AND p.read
              )
            ORDER BY sc.chapter_number ASC
            LIMIT 1
            ON CONFLICT (user_id, provider, external_id, chapter_number) DO UPDATE
            SET read = TRUE,
                read_at = NOW()
            "#,
        )
        .bind(user_id)
        .bind(&key_provider)
        .bind(&key_external_id)
        .execute(pool)
        .await?;
        Ok(r.rows_affected() > 0)
    } else if delta < 0 {
        // Newest read bonus first (the last one a forward step marked).
        let r = sqlx::query(
            r#"
            WITH target AS (
                SELECT p.chapter_number
                FROM user_chapter_progress p
                JOIN series_chapters sc
                  ON sc.provider = p.provider
                 AND sc.external_id = p.external_id
                 AND sc.chapter_number = p.chapter_number
                WHERE p.user_id = $1
                  AND p.provider = $2
                  AND p.external_id = $3
                  AND p.read
                  AND sc.is_bonus
                ORDER BY sc.chapter_number DESC
                LIMIT 1
            )
            UPDATE user_chapter_progress p
            SET read = FALSE,
                read_at = NULL
            FROM target
            WHERE p.user_id = $1
              AND p.provider = $2
              AND p.external_id = $3
              AND p.chapter_number = target.chapter_number
            "#,
        )
        .bind(user_id)
        .bind(&key_provider)
        .bind(&key_external_id)
        .execute(pool)
        .await?;
        Ok(r.rows_affected() > 0)
    } else {
        Ok(false)
    }
}

/// Get all (chapter_number, read) pairs for a manga and user, ordered
/// ASC. Used by the toggle endpoint to broadcast authoritative state
/// via HX-Trigger.
pub async fn get_chapter_states(
    pool: &PgPool,
    user_id: uuid::Uuid,
    provider: &str,
    external_id: &str,
) -> Result<Vec<(i32, bool)>, sqlx::Error> {
    let (key_provider, key_external_id) = chapter_key(pool, provider, external_id).await;
    let rows: Vec<(i32, bool)> = sqlx::query_as(
        r#"
        SELECT sc.chapter_number, COALESCE(p.read, FALSE)
        FROM series_chapters sc
        LEFT JOIN user_chapter_progress p
            ON p.user_id = $1
           AND p.provider = sc.provider
           AND p.external_id = sc.external_id
           AND p.chapter_number = sc.chapter_number
        WHERE sc.provider = $2 AND sc.external_id = $3
        ORDER BY sc.chapter_number ASC
        "#,
    )
    .bind(user_id)
    .bind(&key_provider)
    .bind(&key_external_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Mirrors the read chapters onto `tracking_entries.progress`:
/// sets it to `read_count`, so un-checking lowers the counter.
pub async fn update_progress_from_read(
    pool: &PgPool,
    user_id: uuid::Uuid,
    media_id: uuid::Uuid,
    read_count: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        UPDATE tracking_entries
        SET progress = $1,
            updated_at = NOW()
        WHERE user_id = $2
          AND media_id = $3
        "#,
    )
    .bind(read_count)
    .bind(user_id)
    .bind(media_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Resolve the media_items.id from provider + external_id.
pub async fn lookup_media_id(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
) -> Result<Option<uuid::Uuid>, sqlx::Error> {
    let row: Option<(uuid::Uuid,)> =
        sqlx::query_as("SELECT id FROM media_items WHERE provider = $1 AND external_id = $2")
            .bind(provider)
            .bind(external_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(v,)| v))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(format_chapter(10110), "101.1");
        assert_eq!(format_chapter(1), "0.01");
        assert_eq!(format_chapter(1005), "10.05");
        assert_eq!(format_chapter(50), "0.5");
    }

    #[test]
    fn parse_chapter_integer() {
        assert_eq!(parse_chapter("1"), Some(100));
        assert_eq!(parse_chapter("10"), Some(1000));
        assert_eq!(parse_chapter("25"), Some(2500));
    }

    #[test]
    fn parse_chapter_fractional() {
        assert_eq!(parse_chapter("10.5"), Some(1050));
        assert_eq!(parse_chapter("1.1"), Some(110));
        assert_eq!(parse_chapter("25.0"), Some(2500));
        assert_eq!(parse_chapter("0.01"), Some(1));
        assert_eq!(parse_chapter("101.1"), Some(10110));
    }

    #[test]
    fn parse_chapter_invalid() {
        assert_eq!(parse_chapter("abc"), None);
        assert_eq!(parse_chapter(""), None);
        assert_eq!(parse_chapter("1.2.3"), None);
    }

    #[test]
    fn parse_chapter_edge_cases() {
        // Digits beyond the second are ignored (normalized to 2 places).
        assert_eq!(parse_chapter("10.50"), Some(1050));
        assert_eq!(parse_chapter("10.05"), Some(1005));
        assert_eq!(parse_chapter("10.99"), Some(1099));
        assert_eq!(parse_chapter("1.05"), Some(105));
        // No whole part
        assert_eq!(parse_chapter(".5"), None);
        // Negative not supported
        assert_eq!(parse_chapter("-1"), None);
    }

    #[test]
    fn stored_chapter_formatted() {
        let ch = StoredChapter {
            chapter_number: 1050,
            volume: Some(10),
            title_en: Some("Test".to_string()),
            title_ru: None,
            release_date: None,
            read: false,
            is_bonus: false,
            label: None,
        };
        assert_eq!(ch.formatted(), "10.5");

        let ch2 = StoredChapter {
            chapter_number: 200,
            volume: None,
            title_en: None,
            title_ru: None,
            release_date: None,
            read: true,
            is_bonus: true,
            label: Some("2".to_string()),
        };
        assert_eq!(ch2.formatted(), "2", "a numbered bonus shows its label");

        let ch3 = StoredChapter {
            chapter_number: -300,
            volume: None,
            title_en: None,
            title_ru: None,
            release_date: None,
            read: false,
            is_bonus: true,
            label: None,
        };
        assert_eq!(
            ch3.formatted(),
            "3",
            "an unnumbered bonus shows its counter"
        );

        let ch4 = StoredChapter {
            chapter_number: 47901,
            volume: None,
            title_en: None,
            title_ru: None,
            release_date: None,
            read: false,
            is_bonus: false,
            label: Some("479-1".to_string()),
        };
        assert_eq!(
            ch4.formatted(),
            "479-1",
            "a split part of a chapter shows its label"
        );
    }
}
