//! Plain types and ids shared by every blazify crate.

use std::fmt;

/// Longest id text accepted from outside, in bytes.
const MAX_ID_LEN_BYTES: usize = 64;
/// Length of a Spotify client id, in hexadecimal characters.
const CLIENT_ID_LEN_CHARS: usize = 32;
/// Milliseconds in one second.
const MS_PER_SECOND: u32 = 1000;
/// Seconds in one minute.
const SECONDS_PER_MINUTE: u32 = 60;

/// Says why a text is not a valid id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdError {
    /// The text is empty.
    Empty,
    /// The text is longer than an id can be.
    TooLong {
        /// Length of the rejected text, in bytes.
        len_bytes: usize,
    },
    /// The text holds a character an id cannot hold.
    BadCharacter(char),
    /// A client id must be exactly 32 characters.
    WrongLength {
        /// Length of the rejected text, in characters.
        len_chars: usize,
    },
}

impl std::error::Error for IdError {}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the id is empty"),
            Self::TooLong { len_bytes } => {
                write!(
                    f,
                    "the id is {len_bytes} bytes, the limit is {MAX_ID_LEN_BYTES}"
                )
            }
            Self::BadCharacter(character) => {
                write!(
                    f,
                    "the id holds {character:?}, only letters and digits are allowed"
                )
            }
            Self::WrongLength { len_chars } => write!(
                f,
                "the client id is {len_chars} characters, it must be {CLIENT_ID_LEN_CHARS}"
            ),
        }
    }
}

/// Checks that `text` is a non-empty, bounded run of ASCII letters and digits.
fn check_alphanumeric(text: &str) -> Result<(), IdError> {
    if text.is_empty() {
        return Err(IdError::Empty);
    }
    if text.len() > MAX_ID_LEN_BYTES {
        return Err(IdError::TooLong {
            len_bytes: text.len(),
        });
    }
    match text
        .chars()
        .find(|character| !character.is_ascii_alphanumeric())
    {
        Some(character) => Err(IdError::BadCharacter(character)),
        None => Ok(()),
    }
}

/// Checks that `text` is a non-empty, bounded run of visible ASCII characters.
fn check_visible_ascii(text: &str) -> Result<(), IdError> {
    if text.is_empty() {
        return Err(IdError::Empty);
    }
    if text.len() > MAX_ID_LEN_BYTES * 2 {
        return Err(IdError::TooLong {
            len_bytes: text.len(),
        });
    }
    match text.chars().find(|character| !character.is_ascii_graphic()) {
        Some(character) => Err(IdError::BadCharacter(character)),
        None => Ok(()),
    }
}

/// The Spotify id of one track.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackId(String);

impl TrackId {
    /// Returns the track id held in `text`.
    ///
    /// # Errors
    ///
    /// Fails when `text` is empty, too long or holds a character that is not
    /// an ASCII letter or digit.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check_alphanumeric(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The Spotify id of one playlist.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaylistId(String);

impl PlaylistId {
    /// Returns the playlist id held in `text`.
    ///
    /// # Errors
    ///
    /// Fails when `text` is empty, too long or holds a character that is not
    /// an ASCII letter or digit.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check_alphanumeric(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The Spotify id of one album.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AlbumId(String);

impl AlbumId {
    /// Returns the album id held in `text`.
    ///
    /// # Errors
    ///
    /// Fails when `text` is empty, too long or holds a character that is not
    /// an ASCII letter or digit.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check_alphanumeric(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Something Spotify can play as a whole and continue through.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContextId {
    /// A playlist.
    Playlist(PlaylistId),
    /// An album.
    Album(AlbumId),
}

/// A list of tracks the listener can open.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CollectionId {
    /// The liked songs.
    Liked,
    /// A playlist or an album.
    Context(ContextId),
}

/// A playlist or album in the listener's library, as the sidebar shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// Which collection it is.
    pub id: CollectionId,
    /// Its name.
    pub name: String,
    /// What it is and who made it, `Playlist · Ann`.
    pub detail: String,
    /// Its small cover, when Spotify has one.
    pub image: Option<ImageKey>,
    /// How many tracks Spotify says it holds.
    pub track_count: u32,
    /// The playlist's version, `None` for an album, whose tracks do not change.
    pub snapshot: Option<SnapshotId>,
}

/// The client id of the listener's own Spotify app registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientId(String);

impl ClientId {
    /// Returns the client id held in `text`, ignoring surrounding whitespace.
    ///
    /// # Errors
    ///
    /// Fails when the trimmed text is not exactly 32 ASCII letters and digits.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        let text = text.trim();
        check_alphanumeric(text)?;
        let len_chars = text.chars().count();
        if len_chars != CLIENT_ID_LEN_CHARS {
            return Err(IdError::WrongLength { len_chars });
        }
        Ok(Self(text.to_owned()))
    }

    /// Returns the id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A length of audio in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DurationMs(u32);

impl DurationMs {
    /// Returns a duration of `ms` milliseconds.
    pub const fn new(ms: u32) -> Self {
        Self(ms)
    }

    /// Returns the duration in milliseconds.
    pub const fn as_ms(self) -> u32 {
        self.0
    }
}

impl fmt::Display for DurationMs {
    /// Writes the duration as minutes and seconds, `3:07`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total_seconds = self.0 / MS_PER_SECOND;
        let minutes = total_seconds / SECONDS_PER_MINUTE;
        let seconds = total_seconds % SECONDS_PER_MINUTE;
        write!(f, "{minutes}:{seconds:02}")
    }
}

/// One track of a collection: the liked songs, a playlist or an album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTrack {
    /// The track's Spotify id.
    pub id: TrackId,
    /// The track title.
    pub name: String,
    /// The artist names, joined with a comma and a space.
    pub artists: String,
    /// The album title.
    pub album: String,
    /// The track length.
    pub duration: DurationMs,
    /// When the track was saved or added, as the ISO 8601 UTC text Spotify
    /// sent. `None` where Spotify keeps no date, as for the tracks of an album.
    pub added_at: Option<String>,
    /// The small cover image of the album, when Spotify has one.
    pub image: Option<ImageKey>,
}

/// The name of one cover image on Spotify's image host.
///
/// It is the last path segment of the image link, and the file name of the
/// image in the local cache.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageKey(String);

impl ImageKey {
    /// Returns the image key held in `text`.
    ///
    /// # Errors
    ///
    /// Fails when `text` is empty, too long or holds a character that is not
    /// an ASCII letter or digit, so a key is always a safe file name.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check_alphanumeric(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the key of the image at `link`, `None` when the link does not end in a key.
    pub fn from_link(link: &str) -> Option<Self> {
        link.rsplit('/')
            .next()
            .and_then(|segment| Self::parse(segment).ok())
    }

    /// Returns the key as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The Spotify id of one playback device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceId(String);

impl DeviceId {
    /// Returns the device id held in `text`.
    ///
    /// # Errors
    ///
    /// Fails when `text` is empty, too long or holds a character that is not
    /// a visible ASCII character.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check_visible_ascii(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The version of a playlist: Spotify gives it a new one on every change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotId(String);

impl SnapshotId {
    /// Returns the snapshot id held in `text`.
    ///
    /// # Errors
    ///
    /// Fails when `text` is empty, too long or holds a character that is not
    /// a visible ASCII character.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check_visible_ascii(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The track a device is playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayingTrack {
    /// The track's Spotify id.
    pub id: TrackId,
    /// The track title.
    pub name: String,
    /// The artist names, joined with a comma and a space.
    pub artists: String,
    /// The track length.
    pub duration: DurationMs,
    /// The small cover image of the album, when Spotify has one.
    pub image: Option<ImageKey>,
}

/// The name Blazify's player shows in Spotify's device list.
pub const DEVICE_NAME: &str = "Blazify";

/// How playback goes on at the end of a track or a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    /// Playback stops at the end of the list.
    #[default]
    Off,
    /// The list starts over at its end.
    Context,
    /// The track plays again.
    Track,
}

impl Repeat {
    /// Returns the mode a repeat button moves to next: off, then the list,
    /// then the track, then off again.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Context,
            Self::Context => Self::Track,
            Self::Track => Self::Off,
        }
    }

    /// Returns the word Spotify uses for this mode.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Context => "context",
            Self::Track => "track",
        }
    }

    /// Returns the mode Spotify's word `text` names, `None` for an unknown word.
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Off, Self::Context, Self::Track]
            .into_iter()
            .find(|mode| mode.as_str() == text)
    }
}

/// A playback volume in percent, from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(u8);

impl Volume {
    /// Silence.
    pub const MUTED: Self = Self(0);
    /// The loudest the device plays.
    pub const MAX: Self = Self(MAX_VOLUME_PERCENT);

    /// Returns the volume of `percent`, capped at 100.
    pub fn from_percent(percent: u64) -> Self {
        Self(u8::try_from(percent.min(u64::from(MAX_VOLUME_PERCENT))).unwrap_or(MAX_VOLUME_PERCENT))
    }

    /// Returns the volume in percent.
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// Says whether no sound comes out.
    pub const fn is_muted(self) -> bool {
        self.0 == 0
    }

    /// Returns this volume moved by `delta` percent, kept between 0 and 100.
    #[must_use]
    pub fn moved_by(self, delta: i16) -> Self {
        let moved = i16::from(self.0).saturating_add(delta).max(0);
        Self::from_percent(u64::try_from(moved).unwrap_or(0))
    }
}

/// The highest volume, in percent.
const MAX_VOLUME_PERCENT: u8 = 100;

/// What the listener's active device is doing, as Spotify last reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playback {
    /// The track on the device, `None` between tracks or for a podcast episode.
    pub track: Option<PlayingTrack>,
    /// Whether sound is coming out.
    pub is_playing: bool,
    /// How far into the track the device was when Spotify answered.
    pub position: DurationMs,
    /// The device's display name.
    pub device_name: String,
    /// The device's id, `None` for a device that cannot be addressed.
    pub device: Option<DeviceId>,
    /// Whether the list plays in shuffled order.
    pub shuffle: bool,
    /// How playback goes on at the end.
    pub repeat: Repeat,
    /// The device's volume, `None` when the device does not say or cannot change it.
    pub volume: Option<Volume>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_id_rejects_empty_long_and_punctuated_text() {
        assert_eq!(TrackId::parse(""), Err(IdError::Empty));
        assert_eq!(
            TrackId::parse(&"a".repeat(65)),
            Err(IdError::TooLong { len_bytes: 65 })
        );
        assert_eq!(TrackId::parse("abc/def"), Err(IdError::BadCharacter('/')));
        assert_eq!(
            TrackId::parse("4uLU6hMCjMI75M1A2tKUQC").map(|id| id.0),
            Ok("4uLU6hMCjMI75M1A2tKUQC".to_owned())
        );
    }

    #[test]
    fn client_id_needs_exactly_32_characters() {
        let valid = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            ClientId::parse(&format!("  {valid}\n")).map(|id| id.0),
            Ok(valid.to_owned())
        );
        assert_eq!(
            ClientId::parse("abc"),
            Err(IdError::WrongLength { len_chars: 3 })
        );
    }

    #[test]
    fn duration_prints_minutes_and_padded_seconds() {
        assert_eq!(DurationMs::new(187_999).to_string(), "3:07");
        assert_eq!(DurationMs::new(59_000).to_string(), "0:59");
        assert_eq!(DurationMs::new(3_600_000).to_string(), "60:00");
    }

    #[test]
    fn image_key_is_the_last_segment_of_the_link() {
        let link = "https://i.scdn.co/image/ab67616d00004851aabbccdd";
        assert_eq!(
            ImageKey::from_link(link).map(|key| key.0),
            Some("ab67616d00004851aabbccdd".to_owned())
        );
        assert_eq!(
            ImageKey::from_link("https://i.scdn.co/image/../secret.txt"),
            None
        );
        assert_eq!(ImageKey::from_link(""), None);
    }

    #[test]
    fn device_id_rejects_spaces_and_control_characters() {
        assert_eq!(DeviceId::parse("abc def"), Err(IdError::BadCharacter(' ')));
        assert_eq!(DeviceId::parse(""), Err(IdError::Empty));
        assert_eq!(
            DeviceId::parse("a1_b2-c3").map(|id| id.0),
            Ok("a1_b2-c3".to_owned())
        );
    }

    #[test]
    fn repeat_cycles_and_parses_spotify_words() {
        assert_eq!(Repeat::Off.next(), Repeat::Context);
        assert_eq!(Repeat::Context.next(), Repeat::Track);
        assert_eq!(Repeat::Track.next(), Repeat::Off);
        assert_eq!(Repeat::parse("context"), Some(Repeat::Context));
        assert_eq!(Repeat::parse("track"), Some(Repeat::Track));
        assert_eq!(Repeat::parse("loop"), None);
    }

    #[test]
    fn volume_stays_between_silence_and_full() {
        assert_eq!(Volume::from_percent(250), Volume::MAX);
        assert_eq!(Volume::from_percent(40).percent(), 40);
        assert_eq!(Volume::from_percent(95).moved_by(10), Volume::MAX);
        assert_eq!(Volume::from_percent(5).moved_by(-10), Volume::MUTED);
        assert_eq!(Volume::from_percent(50).moved_by(-10).percent(), 40);
        assert!(Volume::MUTED.is_muted() && !Volume::MAX.is_muted());
    }
}
