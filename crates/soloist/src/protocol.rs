//! The JSON text frames of Soloist's local WebSocket API: the events it
//! sends, parsed into typed values, and the commands it takes.

use blazify_model::{DurationMs, ImageKey, PlayingTrack, Repeat, TrackId, Volume};
use serde::Deserialize;
use serde_json::json;

/// The URI prefix of a track.
const TRACK_URI_PREFIX: &str = "spotify:track:";
/// The cover size asked for first, the one a list row shows.
const SMALL_COVER: &str = "small";

/// Whether sound is coming out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayState {
    /// Nothing is loaded.
    Idle,
    /// A track plays.
    Playing,
    /// A track is loaded and paused.
    Paused,
    /// A track is loading.
    Buffering,
    /// A state this version of blazify does not know. Treated as not playing.
    #[serde(other)]
    Unknown,
}

impl PlayState {
    /// Returns the command that flips this state: pause while a track plays
    /// or loads, resume otherwise.
    #[must_use]
    pub const fn toggled(self) -> Control {
        match self {
            Self::Playing | Self::Buffering => Control::Pause,
            Self::Idle | Self::Paused | Self::Unknown => Control::Resume,
        }
    }
}

/// Where playback stands in the track at the moment the frame was parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// How far into the track playback is.
    pub position: DurationMs,
    /// Whether the position advances with the clock.
    pub is_moving: bool,
}

/// The shuffle and repeat settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    /// Whether the list plays in shuffled order.
    pub shuffle: bool,
    /// How playback goes on at the end.
    pub repeat: Repeat,
}

/// Something Soloist reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoloistEvent {
    /// The login or the active device changed.
    Session {
        /// Whether Soloist holds a Spotify Connect session.
        is_logged_in: bool,
        /// Whether Soloist is the device that plays.
        is_active: bool,
    },
    /// A full picture of playback.
    Snapshot {
        /// The track loaded, `None` for none or for something that is not a track.
        track: Option<PlayingTrack>,
        /// Whether it plays.
        state: PlayState,
        /// Where in the track.
        position: Position,
        /// Whether Soloist is the device that plays.
        is_active: bool,
        /// Shuffle and repeat.
        options: Options,
        /// The volume, `None` when Soloist did not say.
        volume: Option<Volume>,
    },
    /// Shuffle or repeat changed.
    Options(Options),
    /// The volume changed.
    Volume(Volume),
    /// Another track is loaded.
    Track(Option<PlayingTrack>),
    /// Playback started, paused or stopped.
    State(PlayState),
    /// The position jumped or its speed changed.
    Position(Position),
    /// Soloist became or stopped being the device that plays.
    Active(bool),
    /// Soloist refused a command, with its message.
    Refused(String),
    /// The connection to Soloist ended.
    Closed,
}

/// A command for Soloist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// Play this track now.
    Play(TrackId),
    /// Put this track at the end of the queue.
    Queue(TrackId),
    /// Continue playback.
    Resume,
    /// Pause playback.
    Pause,
    /// Skip to the next track.
    Next,
    /// Go back to the previous track, or to the start of this one.
    Previous,
    /// Jump to this position in the track.
    Seek(DurationMs),
    /// Turn shuffle on or off.
    SetShuffle(bool),
    /// Set the repeat mode.
    SetRepeat(Repeat),
    /// Set the volume.
    SetVolume(Volume),
    /// Make Soloist the device that plays.
    Activate,
}

/// Returns the Spotify URI of `track`.
fn track_uri(track: &TrackId) -> String {
    format!("{TRACK_URI_PREFIX}{}", track.as_str())
}

impl Control {
    /// Returns the JSON text frames of this command, in the order they must be sent.
    pub(crate) fn frames(self) -> Vec<String> {
        let command = |name: &str| json!({ "type": "command", "command": name });
        let switch = |name: &str, enabled: bool| json!({ "type": "command", "command": name, "enabled": enabled });
        let frames = match self {
            Self::Resume => vec![command("play")],
            Self::Pause => vec![command("pause")],
            Self::Next => vec![command("skip_next")],
            Self::Previous => vec![command("skip_prev")],
            Self::Activate => vec![command("activate")],
            Self::Play(track) => {
                vec![json!({ "type": "command", "command": "play", "uri": track_uri(&track) })]
            }
            Self::Queue(track) => vec![
                json!({ "type": "command", "command": "add_to_queue", "uri": track_uri(&track) }),
            ],
            Self::Seek(position) => vec![
                json!({ "type": "command", "command": "seek", "position_ms": position.as_ms() }),
            ],
            Self::SetShuffle(enabled) => vec![switch("set_shuffle", enabled)],
            Self::SetVolume(volume) => vec![
                json!({ "type": "command", "command": "set_volume", "volume": volume.percent() }),
            ],
            Self::SetRepeat(Repeat::Off) => vec![
                switch("set_repeat_track", false),
                switch("set_repeat_context", false),
            ],
            Self::SetRepeat(Repeat::Context) => vec![
                switch("set_repeat_track", false),
                switch("set_repeat_context", true),
            ],
            Self::SetRepeat(Repeat::Track) => vec![
                switch("set_repeat_context", false),
                switch("set_repeat_track", true),
            ],
        };
        frames.into_iter().map(|frame| frame.to_string()).collect()
    }
}

/// A name holder, as Soloist nests it.
#[derive(Debug, Default, Deserialize)]
struct WireIdentity {
    /// The display name.
    #[serde(default)]
    name: String,
}

/// One cover image.
#[derive(Debug, Deserialize)]
struct WireCover {
    /// The image link.
    url: String,
    /// The size label, such as `small`.
    #[serde(default)]
    size: String,
}

/// The cover images of an entity.
#[derive(Debug, Default, Deserialize)]
struct WireVisual {
    /// The images, in no promised order.
    #[serde(default)]
    cover: Vec<WireCover>,
}

/// The playback facts of an entity.
#[derive(Debug, Default, Deserialize)]
struct WirePlayable {
    /// The length in milliseconds.
    #[serde(default)]
    duration_ms: u64,
}

/// A creator of an entity.
#[derive(Debug, Deserialize)]
struct WireCreator {
    /// The artist.
    entity: WireEntity,
}

/// What Soloist knows about an entity beyond its URI.
#[derive(Debug, Default, Deserialize)]
struct WireDecorations {
    /// The name.
    #[serde(default)]
    identity: WireIdentity,
    /// The covers.
    #[serde(default)]
    visual_identity: WireVisual,
    /// The artists.
    #[serde(default)]
    creators: Vec<WireCreator>,
    /// The length.
    #[serde(default)]
    playback: WirePlayable,
}

/// A track, artist or other entity.
#[derive(Debug, Default, Deserialize)]
struct WireEntity {
    /// The Spotify URI, empty when there is none.
    #[serde(default)]
    uri: String,
    /// What is known about it.
    #[serde(default)]
    decorations: WireDecorations,
}

impl WireEntity {
    /// Returns the track this entity is, `None` when it is not a track.
    fn into_track(self) -> Option<PlayingTrack> {
        let id = TrackId::parse(self.uri.strip_prefix(TRACK_URI_PREFIX)?).ok()?;
        let decorations = self.decorations;
        let covers = &decorations.visual_identity.cover;
        let cover = covers
            .iter()
            .find(|cover| cover.size == SMALL_COVER)
            .or(covers.first());
        let artists: Vec<String> = decorations
            .creators
            .into_iter()
            .map(|creator| creator.entity.decorations.identity.name)
            .collect();
        Some(PlayingTrack {
            id,
            name: decorations.identity.name,
            artists: artists.join(", "),
            duration: duration(decorations.playback.duration_ms),
            image: cover.and_then(|cover| ImageKey::from_link(&cover.url)),
        })
    }
}

/// Shuffle and repeat, as Soloist sends them.
#[derive(Debug, Default, Deserialize)]
struct WireOptions {
    /// Whether shuffle is on.
    #[serde(default)]
    shuffle: bool,
    /// `off`, `context` or `track`.
    #[serde(default)]
    repeat: String,
}

impl WireOptions {
    /// Returns the settings, with an unknown repeat word read as off.
    fn options(&self) -> Options {
        Options {
            shuffle: self.shuffle,
            repeat: Repeat::parse(&self.repeat).unwrap_or_default(),
        }
    }
}

/// A position with the wall-clock moment it was true.
#[derive(Debug, Deserialize)]
struct WirePosition {
    /// The position in milliseconds.
    position_ms: u64,
    /// When it was true, in Unix milliseconds.
    timestamp_ms: u64,
    /// How fast it advances, 0 when it stands still.
    speed: f64,
}

impl WirePosition {
    /// Returns the position at `now_unix_ms`, moved on by the time since it was taken.
    fn at(&self, now_unix_ms: u64) -> Position {
        let is_moving = self.speed > 0.0;
        let age_ms = if is_moving {
            now_unix_ms.saturating_sub(self.timestamp_ms)
        } else {
            0
        };
        Position {
            position: duration(self.position_ms.saturating_add(age_ms)),
            is_moving,
        }
    }
}

/// One event frame.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireEvent {
    /// The login state.
    AuthState {
        /// Whether a session exists.
        logged_in: bool,
        /// Whether Soloist is the active device.
        is_active: bool,
    },
    /// A full snapshot.
    PlaybackState {
        /// The play state.
        status: PlayState,
        /// The loaded item.
        #[serde(default)]
        item: WireEntity,
        /// The position.
        position: WirePosition,
        /// Whether Soloist is the active device.
        is_active: bool,
        /// Shuffle and repeat.
        #[serde(default)]
        options: WireOptions,
        /// The volume in percent.
        #[serde(default)]
        volume: Option<u64>,
    },
    /// Shuffle or repeat changed.
    OptionsChanged {
        /// The new settings.
        options: WireOptions,
    },
    /// The volume changed.
    VolumeChanged {
        /// The new volume in percent.
        volume: u64,
    },
    /// Another item is loaded.
    TrackChanged {
        /// The item.
        #[serde(default)]
        item: WireEntity,
    },
    /// The play state changed.
    PlaybackChanged {
        /// The new state.
        status: PlayState,
    },
    /// The position anchor changed.
    PositionSync {
        /// The new anchor.
        position: WirePosition,
    },
    /// The active device changed.
    DeviceChanged {
        /// Whether Soloist is the active device.
        is_active: bool,
    },
    /// A command was refused.
    Error {
        /// Why.
        message: String,
    },
    /// An event blazify does not use.
    #[serde(other)]
    Other,
}

/// Returns the length `ms` holds, capped at the longest a track can be stored as.
fn duration(ms: u64) -> DurationMs {
    DurationMs::new(u32::try_from(ms).unwrap_or(u32::MAX))
}

/// Parses one text frame from Soloist.
///
/// # Arguments
///
/// * `frame` - the JSON text.
/// * `now_unix_ms` - the wall clock now, used to move a reported position on
///   by the time the frame took to arrive.
///
/// # Returns
///
/// The event, or `None` for an event blazify does not use.
///
/// # Errors
///
/// Fails when the frame is not the JSON Soloist documents.
pub(crate) fn parse(
    frame: &str,
    now_unix_ms: u64,
) -> Result<Option<SoloistEvent>, serde_json::Error> {
    Ok(match serde_json::from_str(frame)? {
        WireEvent::AuthState {
            logged_in,
            is_active,
        } => Some(SoloistEvent::Session {
            is_logged_in: logged_in,
            is_active,
        }),
        WireEvent::PlaybackState {
            status,
            item,
            position,
            is_active,
            options,
            volume,
        } => Some(SoloistEvent::Snapshot {
            track: item.into_track(),
            state: status,
            position: position.at(now_unix_ms),
            is_active,
            options: options.options(),
            volume: volume.map(Volume::from_percent),
        }),
        WireEvent::OptionsChanged { options } => Some(SoloistEvent::Options(options.options())),
        WireEvent::VolumeChanged { volume } => {
            Some(SoloistEvent::Volume(Volume::from_percent(volume)))
        }
        WireEvent::TrackChanged { item } => Some(SoloistEvent::Track(item.into_track())),
        WireEvent::PlaybackChanged { status } => Some(SoloistEvent::State(status)),
        WireEvent::PositionSync { position } => {
            Some(SoloistEvent::Position(position.at(now_unix_ms)))
        }
        WireEvent::DeviceChanged { is_active } => Some(SoloistEvent::Active(is_active)),
        WireEvent::Error { message } => Some(SoloistEvent::Refused(message)),
        WireEvent::Other => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_pauses_a_loading_track_and_resumes_a_stopped_one() {
        assert_eq!(PlayState::Playing.toggled(), Control::Pause);
        assert_eq!(PlayState::Buffering.toggled(), Control::Pause);
        assert_eq!(PlayState::Paused.toggled(), Control::Resume);
        assert_eq!(PlayState::Idle.toggled(), Control::Resume);
        assert_eq!(PlayState::Unknown.toggled(), Control::Resume);
    }

    const SNAPSHOT: &str = r#"{
      "type": "playback_state", "status": "playing",
      "item": {
        "uri": "spotify:track:2JRo0gjbX4GrCqBYdRohoo", "entity_type": "track",
        "decorations": {
          "identity": { "name": "My Song" },
          "visual_identity": { "cover": [
            { "url": "https://i.scdn.co/image/ab67616d00001e02aaaa", "size": "large" },
            { "url": "https://i.scdn.co/image/ab67616d00004851bbbb", "size": "small" } ] },
          "creators": [
            { "entity": { "uri": "spotify:artist:1", "decorations": { "identity": { "name": "First" } } } },
            { "entity": { "decorations": { "identity": { "name": "Second" } } } } ],
          "playback": { "duration_ms": 210000, "content_ratings": [] } } },
      "context": { "uri": "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M" },
      "position": { "position_ms": 45000, "timestamp_ms": 1747654321000, "speed": 1.0 },
      "volume": 65, "is_active": true,
      "options": { "shuffle": false, "repeat": "off", "playback_speed": 1.0, "modes": {} },
      "available_actions": { "pause": {} } }"#;

    #[test]
    fn a_snapshot_gives_the_track_and_the_position_moved_to_now() {
        let event = parse(SNAPSHOT, 1_747_654_321_250).unwrap().unwrap();
        let SoloistEvent::Snapshot {
            track: Some(track),
            state,
            position,
            is_active,
            options,
            volume,
        } = event
        else {
            panic!("not a snapshot with a track: {event:?}");
        };
        assert_eq!(track.id.as_str(), "2JRo0gjbX4GrCqBYdRohoo");
        assert_eq!(track.name, "My Song");
        assert_eq!(track.artists, "First, Second");
        assert_eq!(track.duration, DurationMs::new(210_000));
        assert_eq!(
            track.image.unwrap().as_str(),
            "ab67616d00004851bbbb",
            "the small cover wins over the first one"
        );
        assert_eq!(state, PlayState::Playing);
        assert_eq!(position.position, DurationMs::new(45_250));
        assert!(position.is_moving && is_active);
        assert_eq!(options, Options::default());
        assert_eq!(volume, Some(Volume::from_percent(65)));
    }

    #[test]
    fn a_paused_position_does_not_move_with_the_clock() {
        let frame = r#"{"type":"position_sync","position":{"position_ms":45000,"timestamp_ms":1000,"speed":0.0}}"#;
        assert_eq!(
            parse(frame, 9_000).unwrap(),
            Some(SoloistEvent::Position(Position {
                position: DurationMs::new(45_000),
                is_moving: false
            }))
        );
    }

    #[test]
    fn small_events_parse_and_unused_ones_are_skipped() {
        let parsed = |frame| parse(frame, 0).unwrap();
        assert_eq!(
            parsed(r#"{"type":"auth_state","logged_in":true,"is_active":false,"device_name":"x"}"#),
            Some(SoloistEvent::Session {
                is_logged_in: true,
                is_active: false
            })
        );
        assert_eq!(
            parsed(r#"{"type":"playback_changed","status":"paused"}"#),
            Some(SoloistEvent::State(PlayState::Paused))
        );
        assert_eq!(
            parsed(r#"{"type":"playback_changed","status":"rewinding"}"#),
            Some(SoloistEvent::State(PlayState::Unknown))
        );
        assert_eq!(
            parsed(r#"{"type":"device_changed","is_active":true,"device_name":"x"}"#),
            Some(SoloistEvent::Active(true))
        );
        assert_eq!(
            parsed(r#"{"type":"error","message":"command requires authentication"}"#),
            Some(SoloistEvent::Refused(
                "command requires authentication".to_owned()
            ))
        );
        assert_eq!(
            parsed(
                r#"{"type":"track_changed","item":{"uri":"spotify:episode:abc","entity_type":"episode","decorations":{}}}"#
            ),
            Some(SoloistEvent::Track(None))
        );
        assert_eq!(
            parsed(r#"{"type":"volume_changed","volume":42}"#),
            Some(SoloistEvent::Volume(Volume::from_percent(42)))
        );
        assert_eq!(
            parsed(
                r#"{"type":"options_changed","options":{"shuffle":true,"repeat":"track","playback_speed":1.0,"modes":{}}}"#
            ),
            Some(SoloistEvent::Options(Options {
                shuffle: true,
                repeat: Repeat::Track
            }))
        );
        assert_eq!(
            parsed(r#"{"type":"command_result","command":"pause"}"#),
            None
        );
        assert!(parse("{", 0).is_err());
    }

    #[test]
    fn commands_encode_as_documented() {
        let value = |control: Control| -> serde_json::Value {
            serde_json::from_str(&control.frames().concat()).unwrap()
        };
        assert_eq!(
            value(Control::Seek(DurationMs::new(30_000))),
            json!({ "type": "command", "command": "seek", "position_ms": 30000 })
        );
        assert_eq!(
            value(Control::Previous),
            json!({ "type": "command", "command": "skip_prev" })
        );
        assert_eq!(
            value(Control::Queue(
                TrackId::parse("6rqhFgbbKwnb9MLmUQDhG6").unwrap()
            )),
            json!({ "type": "command", "command": "add_to_queue", "uri": "spotify:track:6rqhFgbbKwnb9MLmUQDhG6" })
        );
        assert_eq!(
            value(Control::Resume),
            json!({ "type": "command", "command": "play" })
        );
    }

    #[test]
    fn repeat_sends_both_switches_in_the_documented_order() {
        let frames = |control: Control| -> Vec<serde_json::Value> {
            control
                .frames()
                .iter()
                .map(|frame| serde_json::from_str(frame).unwrap())
                .collect()
        };
        let switch = |name: &str, enabled: bool| json!({ "type": "command", "command": name, "enabled": enabled });
        assert_eq!(
            frames(Control::SetRepeat(Repeat::Track)),
            vec![
                switch("set_repeat_context", false),
                switch("set_repeat_track", true)
            ]
        );
        assert_eq!(
            frames(Control::SetRepeat(Repeat::Context)),
            vec![
                switch("set_repeat_track", false),
                switch("set_repeat_context", true)
            ]
        );
        assert_eq!(
            frames(Control::SetVolume(Volume::from_percent(55))),
            vec![json!({ "type": "command", "command": "set_volume", "volume": 55 })]
        );
    }
}
