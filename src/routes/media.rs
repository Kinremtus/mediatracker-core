//! Media helpers shared with `/api/v1/media/*`: chapter counters and anime
//! MAL-id resolution / synthetic episode bounds.

/// Media types whose progress unit is a chapter.
pub(crate) fn is_chapter_type(media_type: &str) -> bool {
    matches!(
        media_type,
        "manga" | "manhwa" | "manhua" | "novel" | "other-comics" | "comic"
    )
}

/// Main/bonus chapter counts for one media identity. The main value is the
/// highest main chapter number (`MAX(chapter_number) / 100`), NOT the row
/// count: split parts and merged ranges count as one chapter.
pub async fn chapter_counts(
    db: &sqlx::PgPool,
    provider: &str,
    external_id: &str,
    media_type: &str,
) -> (i64, i64) {
    if !is_chapter_type(media_type) {
        return (0, 0);
    }
    match sqlx::query_as::<_, (i64, i64)>(
        "SELECT (COALESCE(MAX(chapter_number) FILTER (WHERE NOT is_bonus), 0) / 100)::bigint, \
                COUNT(*) FILTER (WHERE is_bonus) \
         FROM series_chapters WHERE provider = $1 AND external_id = $2",
    )
    .bind(provider)
    .bind(external_id)
    .fetch_one(db)
    .await
    {
        Ok(counts) => counts,
        Err(e) => {
            tracing::debug!(provider, external_id, error = %e, "media: chapter counts failed");
            (0, 0)
        }
    }
}

/// Final chapter counter for the card: stored chapter rows raise a stale
/// count, while a manual count is ground truth and is never overridden.
pub(crate) fn effective_total_count(
    db_count: Option<i32>,
    main_count: i64,
    manual: bool,
) -> Option<i32> {
    if manual {
        return db_count;
    }
    if main_count > 0 {
        let main_count = i32::try_from(main_count).unwrap_or(i32::MAX);
        Some(db_count.map_or(main_count, |c| c.max(main_count)))
    } else {
        db_count
    }
}

/// Whether a client-supplied `mal_id` is trusted for this provider.
fn query_mal_id_allowed(provider: &str) -> bool {
    matches!(provider, "mal" | "shikimori" | "anilist")
}

/// Upper bound for synthetic episode rows (`1..=1000`).
const SYNTHETIC_EPISODE_CAP: i32 = 1000;

/// Whether `1..=episodes` rows may be synthesized from a known count.
pub(crate) fn synthetic_episode_count(
    mal_id: Option<i64>,
    provider: &str,
    episodes: Option<i32>,
) -> Option<i32> {
    let _ = mal_id?;
    if !query_mal_id_allowed(provider) {
        return None;
    }
    episodes.filter(|n| (1..=SYNTHETIC_EPISODE_CAP).contains(n))
}

/// Explicit query `mal_id` (trusted providers only) wins over the stored id.
fn pick_mal_id(query_mal_id: Option<i64>, provider: &str, stored: Option<i64>) -> Option<i64> {
    if query_mal_id_allowed(provider)
        && let Some(id) = query_mal_id
    {
        return Some(id);
    }
    stored
}

/// Resolve the MAL id used as the episode storage key for anime.
pub(crate) async fn resolve_mal_id(
    query_mal_id: Option<i64>,
    provider: &str,
    external_id: &str,
    db: &sqlx::PgPool,
) -> Option<i64> {
    let stored = match provider {
        "mal" => external_id.parse::<i64>().ok(),
        "shikimori" | "anilist" => {
            crate::services::episodes::lookup_mal_id(db, provider, external_id)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(provider, external_id, error = %e, "lookup_mal_id failed");
                    None
                })
        }
        _ => None,
    };
    pick_mal_id(query_mal_id, provider, stored)
}
