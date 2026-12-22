//! Conversions from the internal models to the wire types.
//!
//! Registries (media types, statuses) are read from the same functions the
//! HTML templates use, so the client can never see a list the pages do not
//! have.

use mediatracker_api_types::{
    BonusProgressDto, ChapterDto, EpisodeDto, MediaCardMediaDto, MediaSlimDto, ProgressDto,
    TrackingEntryDto, TrackingItemDto, UserDto,
};

use crate::models::media_item::CreateMediaItem;
use crate::models::tracking_entry::{TrackingEntry, TrackingEntryWithMedia};
use crate::models::user::User;
use crate::routes::progress::ProgressRow;
use crate::services::chapters::StoredChapter;
use crate::services::episodes::StoredEpisode;

pub(crate) fn episode_dto(episode: &StoredEpisode) -> EpisodeDto {
    EpisodeDto {
        episode_number: episode.episode_number,
        title_en: episode.title_en.clone(),
        title_ru: episode.title_ru.clone(),
        title_jp: episode.title_jp.clone(),
        air_date: episode.air_date,
        duration_minutes: episode.duration_minutes,
        watched: episode.watched,
    }
}

pub(crate) fn chapter_dto(chapter: &StoredChapter) -> ChapterDto {
    ChapterDto {
        chapter_number: chapter.chapter_number,
        volume: chapter.volume,
        title_en: chapter.title_en.clone(),
        title_ru: chapter.title_ru.clone(),
        release_date: chapter.release_date,
        read: chapter.read,
        is_bonus: chapter.is_bonus,
        label: chapter.label.clone(),
        display: chapter.formatted(),
    }
}

pub(crate) fn tracking_entry_dto(entry: &TrackingEntry) -> TrackingEntryDto {
    TrackingEntryDto {
        id: entry.id,
        status: entry.status.clone(),
        rating: entry.rating,
        progress: entry.progress,
        created_at: entry.created_at,
        updated_at: entry.updated_at,
    }
}

pub(crate) fn media_card_media_dto(item: &CreateMediaItem) -> MediaCardMediaDto {
    MediaCardMediaDto {
        provider: item.provider.clone(),
        external_id: item.external_id.clone(),
        media_type: item.media_type.clone(),
        title: item.title.clone(),
        title_english: item.title_english.clone(),
        title_native: item.title_native.clone(),
        title_russian: item.title_russian.clone(),
        poster_url: item.poster_url.clone(),
        media_status: item.status.clone(),
        score: item.score,
        format_type: item.format_type.clone(),
        year: item.year,
        episodes: item.episodes,
        chapters: item.chapters,
        volumes: item.volumes,
        pages: item.pages,
        runtime_minutes: item.runtime_minutes,
        playtime_hours: item.playtime_hours,
        genres: item.genres.clone(),
        themes: item.themes.clone(),
        description: crate::utils::clean_description(item.description.clone()),
        authors: item.authors.clone(),
        artists: item.artists.clone(),
        studios: item.studios.clone(),
        publishers: item.publishers.clone(),
        aired_from: item.aired_from,
        aired_to: item.aired_to,
        premiered_season: item.premiered_season.clone(),
        premiered_year: item.premiered_year,
        broadcast: item.broadcast.clone(),
        source: item.source.clone(),
        duration: item.duration.clone(),
        completed: item.completed,
        licensed: item.licensed,
        mal_id: item.mal_id,
        shikimori_id: item.shikimori_id,
        seasons: item.seasons,
    }
}

pub(crate) fn progress_dto(row: &ProgressRow, total: Option<i32>) -> ProgressDto {
    ProgressDto {
        value: row.progress_display,
        total,
        unit: row.progress_unit.clone(),
        has_progress: row.has_progress,
        can_increment: row.can_increment,
        can_decrement: row.can_decrement,
    }
}

pub(crate) fn bonus_dto(row: &ProgressRow) -> BonusProgressDto {
    BonusProgressDto {
        read: row.bonus_read,
        total: row.bonus_total,
        can_increment: row.can_increment_bonus,
        can_decrement: row.can_decrement_bonus,
    }
}

pub(crate) fn user_dto(user: &User) -> UserDto {
    UserDto {
        id: user.id,
        username: user.username.clone(),
        email: user.email.clone(),
        role: user.role.clone(),
        default_search_type: user.default_search_type.clone(),
    }
}

/// Media type keys in the order the pages render them.
pub(crate) fn media_type_keys() -> Vec<String> {
    crate::routes::tracking::manual_media_types()
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Tracking status keys in the order the pages render them.
pub(crate) fn status_keys() -> Vec<String> {
    crate::routes::tracking::all_status_keys()
        .iter()
        .map(|key| (*key).to_string())
        .collect()
}

/// The role test `/admin` applies, exposed so the client can hide the entry.
pub(crate) fn is_admin(role: &str) -> bool {
    role == "admin" || role == "moderator"
}

/// One tracked entry as the list and `PATCH` return it.
///
/// `bonus` is `Some` only when the caller could afford the chapter walk: one
/// entry on `PATCH`, never the list (walking every item's chapters would be an
/// N+1 over `series_chapters`).
pub(crate) fn tracking_item(
    entry_with_media: &TrackingEntryWithMedia,
    bonus: Option<(i32, i32)>,
) -> TrackingItemDto {
    let row = match bonus {
        Some((read, total)) => ProgressRow::from_entry(entry_with_media).with_bonus(read, total),
        None => ProgressRow::from_entry(entry_with_media),
    };

    TrackingItemDto {
        entry: tracking_entry_dto(&entry_with_media.entry),
        media: media_slim(entry_with_media),
        progress: progress_dto(&row, entry_with_media.media.total_count()),
        bonus: bonus.map(|_| bonus_dto(&row)),
    }
}

fn media_slim(entry_with_media: &TrackingEntryWithMedia) -> MediaSlimDto {
    let media = &entry_with_media.media;
    MediaSlimDto {
        provider: media.provider.clone(),
        external_id: media.external_id.clone(),
        media_type: media.media_type.clone(),
        title: media.title.clone(),
        title_english: media.title_english.clone(),
        title_native: media.title_native.clone(),
        title_russian: media.title_russian.clone(),
        poster_url: media.poster_url.clone(),
        media_status: media.status.clone(),
        score: media.score,
        format_type: media.format_type.clone(),
        year: media.year,
        episodes: media.episodes,
        chapters: media.chapters,
        volumes: media.volumes,
        pages: media.pages,
        runtime_minutes: media.runtime_minutes,
        playtime_hours: media.playtime_hours,
        genres: media.genres.clone(),
    }
}
