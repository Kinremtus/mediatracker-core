use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct TmdbStoredEpisode {
    pub season_number: i32,
    pub episode_number: i32,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub still_path: Option<String>,
    pub air_date: Option<chrono::NaiveDate>,
    pub duration_minutes: Option<i32>,
    pub watched: bool,
}

pub async fn get_episodes(
    pool: &PgPool,
    external_id: &str,
    season_number: i32,
    user_id: Uuid,
) -> Result<Vec<TmdbStoredEpisode>, sqlx::Error> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        i32,
        i32,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<chrono::NaiveDate>,
        Option<i32>,
        bool,
    )> = sqlx::query_as(
        r#"
        SELECT t.season_number, t.episode_number, t.title, t.overview,
               t.still_path, t.air_date, t.duration_minutes,
               COALESCE(p.watched, FALSE)
        FROM tmdb_episodes t
        LEFT JOIN user_tmdb_episode_progress p
            ON p.user_id = $3
           AND p.external_id = t.external_id
           AND p.season_number = t.season_number
           AND p.episode_number = t.episode_number
        WHERE t.external_id = $1 AND t.season_number = $2
        ORDER BY t.episode_number ASC
        "#,
    )
    .bind(external_id)
    .bind(season_number)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(
            |(
                season_number,
                episode_number,
                title,
                overview,
                still_path,
                air_date,
                duration_minutes,
                watched,
            )| {
                TmdbStoredEpisode {
                    season_number,
                    episode_number,
                    title,
                    overview,
                    still_path,
                    air_date,
                    duration_minutes,
                    watched,
                }
            },
        )
        .collect())
}

pub async fn set_watched(
    pool: &PgPool,
    user_id: Uuid,
    external_id: &str,
    season_number: i32,
    episode_number: i32,
    watched: bool,
) -> Result<bool, sqlx::Error> {
    let result = if watched {
        sqlx::query(
            r#"
            INSERT INTO user_tmdb_episode_progress
                (user_id, external_id, season_number, episode_number, watched, watched_at)
            SELECT $1, t.external_id, t.season_number, t.episode_number, TRUE, NOW()
            FROM tmdb_episodes t
            WHERE t.external_id = $2
              AND t.season_number = $3
              AND t.episode_number <= $4
            ON CONFLICT (user_id, external_id, season_number, episode_number) DO UPDATE
            SET watched = TRUE,
                watched_at = NOW()
            "#,
        )
        .bind(user_id)
        .bind(external_id)
        .bind(season_number)
        .bind(episode_number)
        .execute(pool)
        .await?
    } else {
        sqlx::query(
            r#"
            UPDATE user_tmdb_episode_progress
            SET watched = FALSE,
                watched_at = NULL
            WHERE user_id = $1
              AND external_id = $2
              AND season_number = $3
              AND episode_number >= $4
            "#,
        )
        .bind(user_id)
        .bind(external_id)
        .bind(season_number)
        .bind(episode_number)
        .execute(pool)
        .await?
    };
    Ok(result.rows_affected() > 0)
}

pub async fn count_watched(
    pool: &PgPool,
    external_id: &str,
    season_number: i32,
) -> Result<i32, sqlx::Error> {
    let row: (Option<i32>,) = sqlx::query_as(
        r#"
        SELECT MAX(episode_number)
        FROM tmdb_episodes
        WHERE external_id = $1
          AND season_number = $2
          AND watched = TRUE
        "#,
    )
    .bind(external_id)
    .bind(season_number)
    .fetch_one(pool)
    .await?;
    Ok(row.0.unwrap_or(0))
}

pub async fn get_episode_states(
    pool: &PgPool,
    user_id: Uuid,
    external_id: &str,
    season_number: i32,
) -> Result<Vec<(i32, bool)>, sqlx::Error> {
    let rows: Vec<(i32, bool)> = sqlx::query_as(
        r#"
        SELECT t.episode_number, COALESCE(p.watched, FALSE)
        FROM tmdb_episodes t
        LEFT JOIN user_tmdb_episode_progress p
            ON p.user_id = $1
           AND p.external_id = t.external_id
           AND p.season_number = t.season_number
           AND p.episode_number = t.episode_number
        WHERE t.external_id = $2 AND t.season_number = $3
        ORDER BY t.episode_number ASC
        "#,
    )
    .bind(user_id)
    .bind(external_id)
    .bind(season_number)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_season_counts(
    pool: &PgPool,
    external_id: &str,
    season_number: i32,
    user_id: Uuid,
) -> Result<(i32, i32), sqlx::Error> {
    let row: (Option<i64>, Option<i64>) = sqlx::query_as(
        r#"
        SELECT COUNT(*)::bigint, COUNT(*) FILTER (WHERE p.watched)::bigint
        FROM tmdb_episodes t
        LEFT JOIN user_tmdb_episode_progress p
            ON p.user_id = $3
           AND p.external_id = t.external_id
           AND p.season_number = t.season_number
           AND p.episode_number = t.episode_number
        WHERE t.external_id = $1 AND t.season_number = $2
        "#,
    )
    .bind(external_id)
    .bind(season_number)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok((row.0.unwrap_or(0) as i32, row.1.unwrap_or(0) as i32))
}

pub async fn get_season_group_counts(
    pool: &PgPool,
    external_id: &str,
    user_id: Uuid,
) -> Result<Vec<(i32, i32, i32)>, sqlx::Error> {
    let rows: Vec<(i32, Option<i64>, Option<i64>)> = sqlx::query_as(
        r#"
        SELECT t.season_number, COUNT(*)::bigint,
               COUNT(*) FILTER (WHERE p.watched)::bigint
        FROM tmdb_episodes t
        LEFT JOIN user_tmdb_episode_progress p
            ON p.user_id = $2
           AND p.external_id = t.external_id
           AND p.season_number = t.season_number
           AND p.episode_number = t.episode_number
        WHERE t.external_id = $1
        GROUP BY t.season_number
        "#,
    )
    .bind(external_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(s, t, w)| (s, t.unwrap_or(0) as i32, w.unwrap_or(0) as i32))
        .collect())
}

pub async fn get_season_watched_counts(
    pool: &PgPool,
    external_id: &str,
    user_id: Uuid,
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows: Vec<(i32, Option<i64>)> = sqlx::query_as(
        r#"
        SELECT t.season_number, COUNT(*) FILTER (WHERE p.watched)::bigint AS watched_count
        FROM tmdb_episodes t
        LEFT JOIN user_tmdb_episode_progress p
            ON p.user_id = $2
           AND p.external_id = t.external_id
           AND p.season_number = t.season_number
           AND p.episode_number = t.episode_number
        WHERE t.external_id = $1
        GROUP BY t.season_number
        "#,
    )
    .bind(external_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(s, c)| (s, c.unwrap_or(0) as i32))
        .collect())
}

pub async fn set_season_watched(
    pool: &PgPool,
    user_id: Uuid,
    external_id: &str,
    season_number: i32,
    watched: bool,
) -> Result<(), sqlx::Error> {
    if watched {
        sqlx::query(
            r#"
            INSERT INTO user_tmdb_episode_progress
                (user_id, external_id, season_number, episode_number, watched, watched_at)
            SELECT $1, t.external_id, t.season_number, t.episode_number, TRUE, NOW()
            FROM tmdb_episodes t
            WHERE t.external_id = $2
              AND t.season_number = $3
            ON CONFLICT (user_id, external_id, season_number, episode_number) DO UPDATE
            SET watched = TRUE,
                watched_at = NOW()
            "#,
        )
        .bind(user_id)
        .bind(external_id)
        .bind(season_number)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            r#"
            UPDATE user_tmdb_episode_progress
            SET watched = FALSE,
                watched_at = NULL
            WHERE user_id = $1
              AND external_id = $2
              AND season_number = $3
            "#,
        )
        .bind(user_id)
        .bind(external_id)
        .bind(season_number)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn get_total_watched_episodes(
    pool: &PgPool,
    user_id: Uuid,
    external_id: &str,
) -> Result<i32, sqlx::Error> {
    let row: (Option<i64>,) = sqlx::query_as(
        r#"
        SELECT COUNT(*)::bigint
        FROM user_tmdb_episode_progress
        WHERE user_id = $1
          AND external_id = $2
          AND season_number > 0
          AND watched = TRUE
        "#,
    )
    .bind(user_id)
    .bind(external_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0.unwrap_or(0) as i32)
}

/// Sets `tracking_entries.progress` to `progress` (the watched counter)
/// and returns the resulting value. `None` when the user has no tracking
/// entry for this media.
pub async fn set_progress_direct(
    pool: &PgPool,
    user_id: Uuid,
    media_id: Uuid,
    progress: i32,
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
    .bind(progress)
    .bind(user_id)
    .bind(media_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(progress,)| progress))
}

/// Mirror a user's flat tracking `progress` count onto their own TMDB
/// episode rows: the first `progress` episodes (ordered by season then
/// episode, specials skipped) become watched, everything else unwatched.
///
/// This is the tracking-form → drawer direction, the counterpart of
/// [`set_progress_direct`] (drawer → form).
/// Upserts `user_tmdb_episode_progress` so both representations agree.
pub async fn sync_tmdb_episodes_from_progress(
    pool: &PgPool,
    user_id: Uuid,
    external_id: &str,
    progress: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        WITH numbered AS (
            SELECT season_number, episode_number,
                   ROW_NUMBER() OVER (ORDER BY season_number, episode_number) AS seq
            FROM tmdb_episodes
            WHERE external_id = $2 AND season_number > 0
        )
        INSERT INTO user_tmdb_episode_progress
            (user_id, external_id, season_number, episode_number, watched, watched_at)
        SELECT $1, $2, n.season_number, n.episode_number,
               (n.seq <= $3::bigint),
               CASE WHEN n.seq <= $3::bigint THEN NOW() ELSE NULL END
        FROM numbered n
        ON CONFLICT (user_id, external_id, season_number, episode_number) DO UPDATE
        SET watched = EXCLUDED.watched,
            watched_at = EXCLUDED.watched_at
        "#,
    )
    .bind(user_id)
    .bind(external_id)
    .bind(progress)
    .execute(pool)
    .await?;
    Ok(())
}
