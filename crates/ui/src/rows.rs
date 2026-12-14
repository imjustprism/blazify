//! Shapes the engine's tracks into rows ready to draw. Pure, so it runs off
//! the UI thread and is tested without a window.

use std::path::Path;
use std::sync::Arc;

use blazify_engine::image_path;
use blazify_model::{
    Collection, CollectionId, ContextId, DurationMs, ImageKey, SavedTrack, TrackId, Volume,
};
use gpui::SharedString;

/// Seconds in one day.
const SECONDS_PER_DAY: u64 = 86_400;
/// Days in one week.
const DAYS_PER_WEEK: i64 = 7;
/// Ages below this many days are written in days.
const DAYS_LIMIT: i64 = 14;
/// Ages below this many days are written in weeks.
const WEEKS_LIMIT: i64 = 63;
/// Milliseconds in one minute.
const MS_PER_MINUTE: u64 = 60_000;
/// Minutes in one hour.
const MINUTES_PER_HOUR: u64 = 60;
/// The short month names, January first.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// One liked song, shaped for drawing.
#[derive(Debug)]
pub(crate) struct Row {
    /// The track's id.
    pub(crate) id: TrackId,
    /// The title.
    pub(crate) name: SharedString,
    /// The artists.
    pub(crate) artists: SharedString,
    /// The album.
    pub(crate) album: SharedString,
    /// When it was saved, as the listener reads it.
    pub(crate) added: SharedString,
    /// The length as minutes and seconds.
    pub(crate) duration: SharedString,
    /// The cover, with where it is kept on disk.
    pub(crate) cover: Option<Cover>,
}

/// A cover image and its place in the cache folder.
#[derive(Debug, Clone)]
pub(crate) struct Cover {
    /// The image's key.
    pub(crate) key: ImageKey,
    /// The file the image is kept in once it is downloaded.
    pub(crate) path: Arc<Path>,
}

impl Cover {
    /// Returns the cover `key` kept inside `folder`.
    pub(crate) fn new(key: ImageKey, folder: &Path) -> Self {
        let path = Arc::from(image_path(folder, &key));
        Self { key, path }
    }
}

/// The rows of the library with the line that sums them up.
#[derive(Debug, Default)]
pub(crate) struct Library {
    /// The liked songs, newest first.
    pub(crate) rows: Vec<Row>,
    /// The count and total length, `3,737 songs · 165 hr 18 min`.
    pub(crate) summary: SharedString,
}

/// One playlist or album, shaped for the sidebar.
#[derive(Debug)]
pub(crate) struct SidebarItem {
    /// Which playlist or album it is.
    pub(crate) context: ContextId,
    /// Its name.
    pub(crate) name: SharedString,
    /// What it is and who made it.
    pub(crate) detail: SharedString,
    /// Its cover, with where it is kept on disk.
    pub(crate) cover: Option<Cover>,
}

/// Shapes the listener's playlists and albums into sidebar items.
pub(crate) fn shape_collections(
    collections: &[Collection],
    image_folder: &Path,
) -> Vec<SidebarItem> {
    collections
        .iter()
        .filter_map(|collection| {
            let context = match &collection.id {
                CollectionId::Liked => return None,
                CollectionId::Context(context) => context.clone(),
            };
            Some(SidebarItem {
                context,
                name: SharedString::from(collection.name.clone()),
                detail: SharedString::from(collection.detail.clone()),
                cover: collection
                    .image
                    .clone()
                    .map(|key| Cover::new(key, image_folder)),
            })
        })
        .collect()
}

/// Returns the days from 1970-01-01 to the civil date, by Howard Hinnant's algorithm.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Reads the `YYYY-MM-DD` at the start of an ISO 8601 timestamp.
fn parse_date(timestamp: &str) -> Option<(i64, i64, i64)> {
    let mut parts = timestamp.get(..10)?.split('-').map(str::parse::<i64>);
    let (year, month, day) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((year, month, day))
}

/// Writes when a track was saved, relative to `today`, a day count since 1970-01-01.
fn added_text(timestamp: &str, today: i64) -> String {
    let Some((year, month, day)) = parse_date(timestamp) else {
        return String::new();
    };
    let age_days = today - days_from_civil(year, month, day);
    match age_days {
        i64::MIN..=0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..DAYS_LIMIT => format!("{age_days} days ago"),
        DAYS_LIMIT..WEEKS_LIMIT => format!("{} weeks ago", age_days / DAYS_PER_WEEK),
        WEEKS_LIMIT..=i64::MAX => {
            let month_name = usize::try_from(month - 1)
                .ok()
                .and_then(|index| MONTHS.get(index));
            format!("{day} {} {year}", month_name.copied().unwrap_or_default())
        }
    }
}

/// Writes `count` with a comma between each group of three digits.
fn group_thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Writes the count and total length of `tracks`.
fn summary(tracks: &[SavedTrack]) -> String {
    let total_ms: u64 = tracks
        .iter()
        .map(|track| u64::from(track.duration.as_ms()))
        .sum();
    let minutes = total_ms / MS_PER_MINUTE;
    let (hours, minutes) = (minutes / MINUTES_PER_HOUR, minutes % MINUTES_PER_HOUR);
    let songs = if tracks.len() == 1 { "song" } else { "songs" };
    let count = group_thousands(tracks.len());
    if hours == 0 {
        format!("{count} {songs} · {minutes} min")
    } else {
        format!("{count} {songs} · {hours} hr {minutes} min")
    }
}

/// Shapes `tracks` into rows.
///
/// # Arguments
///
/// * `now_unix_seconds` - the current time in seconds since 1970-01-01 UTC.
/// * `image_folder` - the folder covers are kept in.
pub(crate) fn shape(tracks: &[SavedTrack], now_unix_seconds: u64, image_folder: &Path) -> Library {
    let today = i64::try_from(now_unix_seconds / SECONDS_PER_DAY).unwrap_or(i64::MAX);
    let rows = tracks
        .iter()
        .map(|track| Row {
            id: track.id.clone(),
            name: SharedString::from(track.name.clone()),
            artists: SharedString::from(track.artists.clone()),
            album: SharedString::from(track.album.clone()),
            added: track
                .added_at
                .as_deref()
                .map_or_else(SharedString::default, |added_at| {
                    added_text(added_at, today).into()
                }),
            duration: SharedString::from(track.duration.to_string()),
            cover: track.image.clone().map(|key| Cover::new(key, image_folder)),
        })
        .collect();
    Library {
        rows,
        summary: SharedString::from(summary(tracks)),
    }
}

/// Returns how far `position` is into `duration`, from 0 to 1.
pub(crate) fn fraction(position: DurationMs, duration: DurationMs) -> f32 {
    if duration.as_ms() == 0 {
        return 0.0;
    }
    let permille = u64::from(position.as_ms()) * 1000 / u64::from(duration.as_ms());
    f32::from(u16::try_from(permille.min(1000)).unwrap_or(1000)) / 1000.0
}

/// Returns `fraction`, kept between 0 and 1, in thousandths.
fn permille(fraction: f32) -> u64 {
    let permille = (fraction.clamp(0.0, 1.0) * 1000.0).round();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is a whole number from 0 to 1000, and std has no checked float to integer conversion"
    )]
    let permille = permille as u64;
    permille
}

/// Returns the position that lies `fraction` of the way into `duration`.
pub(crate) fn position_at(fraction: f32, duration: DurationMs) -> DurationMs {
    let ms = u64::from(duration.as_ms()) * permille(fraction) / 1000;
    DurationMs::new(u32::try_from(ms).unwrap_or(u32::MAX))
}

/// Returns the volume that lies `fraction` of the way along a volume slider.
pub(crate) fn volume_at(fraction: f32) -> Volume {
    Volume::from_percent((permille(fraction) + 5) / 10)
}

/// Returns how far along a volume slider `volume` lies, from 0 to 1.
pub(crate) fn volume_fraction(volume: Volume) -> f32 {
    f32::from(volume.percent()) / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-14 as days since 1970-01-01.
    const TODAY: i64 = 20_801;

    #[test]
    fn civil_dates_count_from_1970() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2026, 12, 14), TODAY);
    }

    #[test]
    fn added_text_goes_from_days_to_weeks_to_a_date() {
        assert_eq!(added_text("2026-12-14T23:00:00Z", TODAY), "Today");
        assert_eq!(added_text("2026-12-13T01:00:00Z", TODAY), "Yesterday");
        assert_eq!(added_text("2026-12-09T10:00:00Z", TODAY), "5 days ago");
        assert_eq!(added_text("2026-11-30T10:00:00Z", TODAY), "2 weeks ago");
        assert_eq!(added_text("2026-03-01T10:00:00Z", TODAY), "1 Mar 2026");
        assert_eq!(added_text("not a date", TODAY), "");
        assert_eq!(added_text("2026-13-40T00:00:00Z", TODAY), "");
    }

    #[test]
    fn thousands_are_grouped() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(3_737), "3,737");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn fraction_and_position_are_inverse_and_clamped() {
        let duration = DurationMs::new(200_000);
        assert!((fraction(DurationMs::new(50_000), duration) - 0.25).abs() < f32::EPSILON);
        assert!((fraction(DurationMs::new(900_000), duration) - 1.0).abs() < f32::EPSILON);
        assert!(fraction(DurationMs::new(5), DurationMs::new(0)).abs() < f32::EPSILON);
        assert_eq!(position_at(0.25, duration), DurationMs::new(50_000));
        assert_eq!(position_at(-3.0, duration), DurationMs::new(0));
        assert_eq!(position_at(7.0, duration), duration);
    }

    #[test]
    fn a_volume_slider_rounds_to_whole_percents_and_stays_in_range() {
        assert_eq!(volume_at(0.555).percent(), 56);
        assert_eq!(volume_at(1.7), Volume::MAX);
        assert_eq!(volume_at(-0.2), Volume::MUTED);
        assert!((volume_fraction(Volume::from_percent(40)) - 0.4).abs() < f32::EPSILON);
    }
}
