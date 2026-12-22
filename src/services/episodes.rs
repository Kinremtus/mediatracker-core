use sqlx::PgPool;
use uuid::Uuid;

/// Episode as returned to the template layer.
#[derive(Debug, Clone)]
pub struct StoredEpisode {
    pub episode_number: i32,
    pub title_en: Option<String>,
    pub title_ru: Option<String>,
    pub title_jp: Option<String>,
    pub air_date: Option<chrono::NaiveDate>,
    pub duration_minutes: Option<i32>,
    pub watched: bool,
}

/// Synthesize catalog rows `1..=count` for an anime whose provider
/// returned an empty episode list but whose total episode count is
/// known (Tenrai gap for some OVAs / short TV).
///
/// Rows carry no titles/dates — only the episode number matters for
/// the tracking checkboxes. `ON CONFLICT DO NOTHING` guarantees we can
/// never clobber a real catalog row if one already exists. Mirrors
/// `store_episodes_mal`'s `media_items.episodes` sync so the drawer
/// denominator stays consistent.
///
/// This is a fallback, not a fetch: callers only use it when the real
/// catalog read came back empty.
pub async fn store_synthetic_episodes(
    pool: &PgPool,
    mal_id: i64,
    count: i32,
) -> Result<(), sqlx::Error> {
    if count <= 0 {
        return Ok(());
    }

    let external_id = mal_id.to_string();
    let mut tx = pool.begin().await?;

    sqlx::query(
        r#"
        INSERT INTO anime_episodes
            (provider, external_id, episode_number)
        SELECT 'mal', $1, gs
        FROM generate_series(1, $2::int) AS gs
        ON CONFLICT (provider, external_id, episode_number) DO NOTHING
        "#,
    )
    .bind(&external_id)
    .bind(count)
    .execute(&mut *tx)
    .await?;

    // Same denominator sync as store_episodes_mal. Only reached when the
    // catalog was empty, so MAX(episode_number) == count; the plain update
    // is safe and keeps both paths identical.
    sqlx::query(
        r#"
        UPDATE media_items
        SET episodes = sub.max_ep
        FROM (
            SELECT MAX(episode_number) AS max_ep
            FROM anime_episodes
            WHERE provider = 'mal' AND external_id = $1
        ) AS sub
        WHERE media_items.provider = 'mal'
          AND media_items.external_id = $1
        "#,
    )
    .bind(&external_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// Read all episodes for one anime, sorted by number ascending, with
/// the calling user's own `watched` flag joined in. Catalog rows without
/// a progress row are reported as not watched.
pub async fn get_episodes(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
    user_id: Uuid,
    progress_provider: &str,
    progress_external_id: &str,
) -> Result<Vec<StoredEpisode>, sqlx::Error> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        i32,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<chrono::NaiveDate>,
        Option<i32>,
        bool,
    )> = sqlx::query_as(
        r#"
        SELECT ae.episode_number, ae.title_en, ae.title_ru, ae.title_jp,
               ae.air_date, ae.duration_minutes,
               COALESCE(up.watched, FALSE) AS watched
        FROM anime_episodes ae
        LEFT JOIN user_episode_progress up
               ON up.user_id = $3
              AND up.provider = $4
              AND up.external_id = $5
              AND up.episode_number = ae.episode_number
        WHERE ae.provider = $1 AND ae.external_id = $2
        ORDER BY ae.episode_number ASC
        "#,
    )
    .bind(provider)
    .bind(external_id)
    .bind(user_id)
    .bind(progress_provider)
    .bind(progress_external_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(
            |(
                episode_number,
                title_en,
                title_ru,
                title_jp,
                air_date,
                duration_minutes,
                watched,
            )| {
                StoredEpisode {
                    episode_number,
                    title_en,
                    title_ru,
                    title_jp,
                    air_date,
                    duration_minutes,
                    watched,
                }
            },
        )
        .collect())
}

/// Look up `mal_id` for a media item. Required because we store
/// episodes keyed on MAL id (under `provider = "mal"`) regardless
/// of which provider the user originally added the anime with.
///
/// Returns `None` for anime that don't have a known MAL id
/// (rare for Shikimori-only entries).
pub async fn lookup_mal_id(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let row: Option<(Option<i64>,)> =
        sqlx::query_as("SELECT mal_id FROM media_items WHERE provider = $1 AND external_id = $2")
            .bind(provider)
            .bind(external_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(v,)| v))
}

/// Set the user's `watched` flag on one or more episodes.
///
/// All state lives in `user_episode_progress`; the catalog is only read
/// to discover which episode numbers exist and to preserve the
/// bulk-fill semantics relative to the catalog:
///
/// **Bulk-fill semantics on watch**: when `watched = true`, every
/// catalog episode with `episode_number <= episode_number` is marked
/// watched. This matches the standard "mark ep 200 watched → ep 1..200
/// watched" UX of MAL / AniList / Shikimori — users don't want to click
/// 200 checkboxes after binging a long series.
///
/// **Reverse bulk-fill on unwatch**: when `watched = false`, every
/// catalog episode with `episode_number >= episode_number` is marked
/// unwatched. Un-checking is the mirror of checking: if I "haven't seen
/// this one yet" I haven't seen anything past it either, so a single
/// click rolls progress back.
///
/// The write is a single `INSERT ... SELECT ... ON CONFLICT DO UPDATE`,
/// so repeated calls are idempotent (no duplicate rows) and there is no
/// SELECT-then-UPDATE race.
///
/// Returns `true` if at least one catalog row was touched (i.e. the
/// target episode exists in the DB for this MAL id), `false` otherwise.
pub async fn set_watched(
    pool: &PgPool,
    user_id: Uuid,
    progress_provider: &str,
    progress_external_id: &str,
    mal_id: i64,
    episode_number: i32,
    watched: bool,
) -> Result<bool, sqlx::Error> {
    let external_id = mal_id.to_string();
    let result = if watched {
        sqlx::query(
            r#"
            INSERT INTO user_episode_progress
                (user_id, provider, external_id, episode_number, watched, watched_at)
            SELECT $1, $2, $3, ae.episode_number, TRUE, NOW()
            FROM anime_episodes ae
            WHERE ae.provider = 'mal'
              AND ae.external_id = $4
              AND ae.episode_number <= $5
            ON CONFLICT (user_id, provider, external_id, episode_number) DO UPDATE
            SET watched = TRUE,
                watched_at = NOW()
            "#,
        )
        .bind(user_id)
        .bind(progress_provider)
        .bind(progress_external_id)
        .bind(&external_id)
        .bind(episode_number)
        .execute(pool)
        .await?
    } else {
        sqlx::query(
            r#"
            UPDATE user_episode_progress
            SET watched = FALSE,
                watched_at = NULL
            WHERE user_id = $1
              AND provider = $2
              AND external_id = $3
              AND episode_number >= $4
            "#,
        )
        .bind(user_id)
        .bind(progress_provider)
        .bind(progress_external_id)
        .bind(episode_number)
        .execute(pool)
        .await?
    };
    Ok(result.rows_affected() > 0)
}

/// Returns `(episode_number, watched)` pairs for every catalog episode
/// of an anime, ordered by `episode_number` ASC, using this user's own
/// progress. Used by the toggle endpoint to broadcast authoritative
/// state to the drawer so all visible checkboxes stay in sync with the
/// DB (bulk-fill on watch can flip many rows in one go).
pub async fn get_episode_states(
    pool: &PgPool,
    user_id: Uuid,
    progress_provider: &str,
    progress_external_id: &str,
    mal_id: i64,
) -> Result<Vec<(i32, bool)>, sqlx::Error> {
    let rows: Vec<(i32, bool)> = sqlx::query_as(
        r#"
        SELECT ae.episode_number, COALESCE(up.watched, FALSE) AS watched
        FROM anime_episodes ae
        LEFT JOIN user_episode_progress up
               ON up.user_id = $1
              AND up.provider = $2
              AND up.external_id = $3
              AND up.episode_number = ae.episode_number
        WHERE ae.provider = 'mal'
          AND ae.external_id = $4
        ORDER BY ae.episode_number ASC
        "#,
    )
    .bind(user_id)
    .bind(progress_provider)
    .bind(progress_external_id)
    .bind(mal_id.to_string())
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Highest episode number currently marked watched by this user for an
/// anime. Returns 0 if nothing is watched (or no progress exists).
pub async fn count_watched(
    pool: &PgPool,
    user_id: Uuid,
    progress_provider: &str,
    progress_external_id: &str,
    mal_id: i64,
) -> Result<i32, sqlx::Error> {
    let _ = mal_id;
    let row: (Option<i32>,) = sqlx::query_as(
        r#"
        SELECT MAX(episode_number)
        FROM user_episode_progress
        WHERE user_id = $1
          AND provider = $2
          AND external_id = $3
          AND watched = TRUE
        "#,
    )
    .bind(user_id)
    .bind(progress_provider)
    .bind(progress_external_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0.unwrap_or(0))
}

/// Bumps `tracking_entries.progress` to at least `watched_count` and
/// returns the resulting value. Mirrors the watched checkboxes:
/// un-checking episodes lowers the counter again.
/// `None` when the user has no tracking entry for this media.
pub async fn update_progress_from_watched(
    pool: &PgPool,
    user_id: Uuid,
    media_id: Uuid,
    watched_count: i32,
) -> Result<Option<i32>, sqlx::Error> {
    let row: Option<(i32,)> = sqlx::query_as(
        r#"
        UPDATE tracking_entries
        SET progress = $1,
            updated_at = NOW()
        WHERE user_id = $2
          AND media_id = $3
        RETURNING progress
        "#,
    )
    .bind(watched_count)
    .bind(user_id)
    .bind(media_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(progress,)| progress))
}

/// Mirror a user's flat tracking `progress` count onto their own anime
/// episode rows: every catalog episode with `episode_number <= progress`
/// becomes watched, everything above becomes unwatched.
///
/// This is the tracking-card/form -> drawer direction and the anime
/// counterpart of `tmdb_episodes::sync_tmdb_episodes_from_progress`
/// (the drawer -> form direction is `set_watched` + `update_progress_from_watched`).
///
/// `progress` is interpreted as the *highest watched episode number*, not as
/// a count of episodes: that is exactly how `set_watched` (bulk-fill
/// `<= N`) and `count_watched` (`MAX(episode_number)`) already treat it, so
/// both directions stay symmetric. TMDB needs `ROW_NUMBER()` because its
/// seasons contain specials and gaps; the MAL catalog is numbered per series,
/// so a plain `episode_number` comparison is correct here.
///
/// `progress_provider`/`progress_external_id` are the tracking card's key --
/// the same pair `set_watched` writes and `get_episode_states` reads --
/// because a Shikimori-sourced card stores its checkboxes under
/// `('shikimori', shiki_id)`, not `('mal', mal_id)`. `mal_id` only locates the
/// shared `anime_episodes` catalog, which is always stored under
/// `provider = 'mal'`.
///
/// Idempotent (upserts through the composite PK). Safe with a partially
/// populated catalog (only existing episode rows are touched) and a no-op
/// when the catalog is empty (`INSERT ... SELECT` inserts nothing).
pub async fn sync_watched_from_progress(
    pool: &PgPool,
    user_id: Uuid,
    progress_provider: &str,
    progress_external_id: &str,
    mal_id: i64,
    progress: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO user_episode_progress
            (user_id, provider, external_id, episode_number, watched, watched_at)
        SELECT $1, $2, $3, ae.episode_number,
               (ae.episode_number <= $5::int),
               CASE WHEN ae.episode_number <= $5::int THEN NOW() ELSE NULL END
        FROM anime_episodes ae
        WHERE ae.provider = 'mal'
          AND ae.external_id = $4
        ON CONFLICT (user_id, provider, external_id, episode_number) DO UPDATE
        SET watched = EXCLUDED.watched,
            watched_at = EXCLUDED.watched_at
        "#,
    )
    .bind(user_id)
    .bind(progress_provider)
    .bind(progress_external_id)
    .bind(mal_id.to_string())
    .bind(progress)
    .execute(pool)
    .await?;
    Ok(())
}

/// Read a single episode by (mal_id, episode_number) with this user's
/// own `watched` flag. Returns `None` if the catalog row doesn't exist.
/// Used by the toggle endpoint to render the updated row HTML.
pub async fn get_episode(
    pool: &PgPool,
    mal_id: i64,
    episode_number: i32,
    user_id: Uuid,
    progress_provider: &str,
    progress_external_id: &str,
) -> Result<Option<StoredEpisode>, sqlx::Error> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        i32,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<chrono::NaiveDate>,
        Option<i32>,
        bool,
    )> = sqlx::query_as(
        r#"
        SELECT ae.episode_number, ae.title_en, ae.title_ru, ae.title_jp,
               ae.air_date, ae.duration_minutes,
               COALESCE(up.watched, FALSE) AS watched
        FROM anime_episodes ae
        LEFT JOIN user_episode_progress up
               ON up.user_id = $3
              AND up.provider = $4
              AND up.external_id = $5
              AND up.episode_number = ae.episode_number
        WHERE ae.provider = 'mal'
          AND ae.external_id = $1
          AND ae.episode_number = $2
        "#,
    )
    .bind(mal_id.to_string())
    .bind(episode_number)
    .bind(user_id)
    .bind(progress_provider)
    .bind(progress_external_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(
        |(episode_number, title_en, title_ru, title_jp, air_date, duration_minutes, watched)| {
            StoredEpisode {
                episode_number,
                title_en,
                title_ru,
                title_jp,
                air_date,
                duration_minutes,
                watched,
            }
        },
    ))
}
