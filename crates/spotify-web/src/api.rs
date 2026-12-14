//! The HTTPS calls to Spotify: the token endpoint, the liked songs reader,
//! the player endpoints and the cover image host.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use std::time::Instant;

use blazify_model::{
    ClientId, DeviceId, DurationMs, ImageKey, Playback, PlayingTrack, Repeat, SavedTrack, TrackId,
    Volume,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ureq::http::Response;
use ureq::{Agent, Body};

use crate::auth::{AuthCode, Pkce, REDIRECT_URI, SCOPES};
use crate::{AccessToken, RefreshToken, RetryAfter, WebError};

/// Spotify's token endpoint.
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
/// The liked songs endpoint.
const SAVED_TRACKS_URL: &str = "https://api.spotify.com/v1/me/tracks";
/// The player endpoint: playback state, and transfer with PUT.
const PLAYER_URL: &str = "https://api.spotify.com/v1/me/player";
/// The folder of Spotify's image host that holds every cover.
const IMAGE_URL_PREFIX: &str = "https://i.scdn.co/image/";
/// Name of the token endpoint in errors.
const TOKEN_ENDPOINT: &str = "the Spotify token endpoint";
/// Name of the liked songs endpoint in errors.
const SAVED_TRACKS_ENDPOINT: &str = "the liked songs endpoint";
/// Name of the player endpoints in errors.
const PLAYER_ENDPOINT: &str = "the Spotify player";
/// Name of the image host in errors.
const IMAGE_ENDPOINT: &str = "the Spotify image host";
/// Tracks asked for per page, the most the endpoint gives.
pub(crate) const SAVED_PAGE_LIMIT: u32 = 50;
/// Longest wait for one whole request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the Soloist download may take. It is about 10 MB, which takes
/// longer than [`REQUEST_TIMEOUT`] on a slow link.
const SOLOIST_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// Where Spotify publishes the Soloist build for this system.
#[cfg(all(windows, target_arch = "x86_64"))]
const SOLOIST_ARCHIVE_URL: &str =
    "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
/// What the Soloist download host is called in errors.
#[cfg(all(windows, target_arch = "x86_64"))]
const SOLOIST_ENDPOINT: &str = "the Soloist download host";
/// Largest Soloist archive read, in bytes. Soloist 2.0 is 10 MB.
#[cfg(all(windows, target_arch = "x86_64"))]
const MAX_SOLOIST_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
/// Idle connections kept per host, enough for every request a thread runs at once.
const MAX_IDLE_CONNECTIONS: usize = 8;
/// Largest JSON reply read, in bytes. A page of 50 tracks is about 100 KiB.
const MAX_BODY_BYTES: u64 = 4 * 1024 * 1024;
/// Largest cover image read, in bytes.
const MAX_IMAGE_BYTES: u64 = 1024 * 1024;
/// Seconds to wait when a 429 carries no readable `Retry-After`.
const DEFAULT_RETRY_AFTER_SECONDS: u64 = 5;
/// Widest cover, in pixels, that still counts as the small one for a list row.
const SMALL_IMAGE_MAX_WIDTH: u32 = 100;
/// HTTP status of a reply with a body.
const STATUS_OK: u16 = 200;
/// HTTP status of a reply with no body.
const STATUS_NO_CONTENT: u16 = 204;
/// HTTP status of a rejected token request.
const STATUS_BAD_REQUEST: u16 = 400;
/// HTTP status of a rejected access token.
const STATUS_UNAUTHORIZED: u16 = 401;
/// HTTP status the player gives when no device is active.
const STATUS_NOT_FOUND: u16 = 404;
/// HTTP status of a rate limit reply.
const STATUS_TOO_MANY_REQUESTS: u16 = 429;

/// The tokens Spotify hands out for one listener.
#[derive(Debug)]
pub struct Tokens {
    /// The token for Web API calls.
    pub access: AccessToken,
    /// A replacement refresh token, when Spotify rotated it.
    pub refresh: Option<RefreshToken>,
}

/// One page of the listener's liked songs.
#[derive(Debug)]
pub struct SavedPage {
    /// How many liked songs the listener has in all.
    pub total: u32,
    /// The tracks of this page, newest first.
    pub tracks: Vec<SavedTrack>,
    /// Whether another page follows.
    pub has_next: bool,
}

/// A device the listener can play on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The device id.
    pub id: DeviceId,
    /// The display name.
    pub name: String,
    /// Whether it is the device playback commands go to by default.
    pub is_active: bool,
}

/// A playback setting of the listener's player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    /// Shuffle on or off.
    Shuffle(bool),
    /// The repeat mode.
    Repeat(Repeat),
    /// The volume.
    Volume(Volume),
}

/// A command for the listener's player that needs no body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Continue the paused track.
    Resume,
    /// Pause.
    Pause,
    /// Skip to the next track.
    Next,
    /// Go back to the previous track.
    Previous,
}

/// The token endpoint's reply.
#[derive(Deserialize)]
struct WireTokens {
    /// The access token.
    access_token: String,
    /// The refresh token, absent when Spotify keeps the old one.
    refresh_token: Option<String>,
    /// The granted scopes, separated by spaces.
    #[serde(default)]
    scope: String,
}

/// One page of a paged reply.
#[derive(Deserialize)]
pub(crate) struct WirePage<T> {
    /// Total items across all pages.
    #[serde(default)]
    pub(crate) total: u32,
    /// Link to the next page, absent on the last one.
    pub(crate) next: Option<String>,
    /// The page's rows.
    pub(crate) items: Vec<T>,
}

/// The liked songs endpoint's reply.
type WireSavedPage = WirePage<WireSavedItem>;

/// One liked song row.
#[derive(Deserialize)]
struct WireSavedItem {
    /// When the listener saved it.
    added_at: String,
    /// The track, absent when Spotify no longer has it.
    track: Option<WireTrack>,
}

/// A track object, reduced to what blazify shows.
#[derive(Deserialize)]
pub(crate) struct WireTrack {
    /// The object type, `track` or `episode`.
    #[serde(rename = "type")]
    pub(crate) kind: Option<String>,
    /// The Spotify id, absent for a local file.
    id: Option<String>,
    /// The title.
    name: String,
    /// The length in milliseconds.
    duration_ms: u32,
    /// The performing artists.
    #[serde(default)]
    artists: Vec<WireNamed>,
    /// The album, absent for an episode.
    album: Option<WireAlbum>,
}

/// An album object, reduced to its name and covers.
#[derive(Deserialize)]
struct WireAlbum {
    /// The album title.
    name: String,
    /// The covers, widest first.
    #[serde(default)]
    images: Vec<WireImage>,
}

/// One size of a cover.
#[derive(Deserialize)]
pub(crate) struct WireImage {
    /// The image link.
    url: String,
    /// The width in pixels, when Spotify knows it.
    width: Option<u32>,
}

/// Any object blazify only needs the name of.
#[derive(Deserialize)]
pub(crate) struct WireNamed {
    /// The display name.
    pub(crate) name: String,
}

/// The playback state reply.
#[derive(Deserialize)]
struct WirePlayback {
    /// The device that plays.
    device: WireDevice,
    /// Position in the track, in milliseconds.
    progress_ms: Option<u32>,
    /// Whether sound is coming out.
    is_playing: bool,
    /// The track or episode, absent between items.
    item: Option<WireTrack>,
    /// Whether shuffle is on.
    #[serde(default)]
    shuffle_state: bool,
    /// The repeat mode: `off`, `context` or `track`.
    #[serde(default)]
    repeat_state: Option<String>,
}

/// The devices reply.
#[derive(Deserialize)]
struct WireDevices {
    /// Every device Spotify lists for the listener.
    devices: Vec<WireDevice>,
}

/// A device object.
#[derive(Deserialize)]
struct WireDevice {
    /// The id, absent for a device that cannot be addressed.
    id: Option<String>,
    /// The display name.
    name: String,
    /// Whether it is the active device.
    #[serde(default)]
    is_active: bool,
    /// Whether it refuses Web API commands.
    #[serde(default)]
    is_restricted: bool,
    /// Its volume in percent, absent when it does not say.
    #[serde(default)]
    volume_percent: Option<u64>,
}

/// The body of a request to play a list of tracks.
#[derive(Serialize)]
struct PlayBody {
    /// The track URIs, in play order.
    uris: Vec<String>,
}

/// The body of a request to move playback to a device.
#[derive(Serialize)]
struct TransferBody<'a> {
    /// The one target device.
    device_ids: [&'a str; 1],
    /// Whether to start playing after the move.
    play: bool,
}

/// The parts of a track object every view of a track shares.
pub(crate) struct TrackParts {
    /// The id.
    pub(crate) id: TrackId,
    /// The title.
    pub(crate) name: String,
    /// The artists, joined.
    pub(crate) artists: String,
    /// The album title, empty when there is none.
    pub(crate) album: String,
    /// The length.
    pub(crate) duration: DurationMs,
    /// The small cover.
    pub(crate) image: Option<ImageKey>,
}

impl WireTrack {
    /// Returns the track's parts, `None` for a track with no usable id.
    pub(crate) fn into_parts(self) -> Option<TrackParts> {
        let id = TrackId::parse(self.id.as_deref()?).ok()?;
        let artists: Vec<&str> = self
            .artists
            .iter()
            .map(|artist| artist.name.as_str())
            .collect();
        let (album, image) = self.album.map_or_else(
            || (String::new(), None),
            |album| (album.name, small_image(&album.images)),
        );
        Some(TrackParts {
            id,
            name: self.name,
            artists: artists.join(", "),
            album,
            duration: DurationMs::new(self.duration_ms),
            image,
        })
    }
}

/// Returns the key of the widest cover that still fits a list row, else of the last one.
pub(crate) fn small_image(images: &[WireImage]) -> Option<ImageKey> {
    images
        .iter()
        .find(|image| {
            image
                .width
                .is_some_and(|width| width <= SMALL_IMAGE_MAX_WIDTH)
        })
        .or_else(|| images.last())
        .and_then(|image| ImageKey::from_link(&image.url))
}

/// Turns a liked songs reply into a page.
fn saved_page(wire: WireSavedPage) -> SavedPage {
    let tracks = wire
        .items
        .into_iter()
        .filter_map(|item| {
            let parts = item.track?.into_parts()?;
            Some(SavedTrack {
                id: parts.id,
                name: parts.name,
                artists: parts.artists,
                album: parts.album,
                duration: parts.duration,
                added_at: Some(item.added_at),
                image: parts.image,
            })
        })
        .collect();
    SavedPage {
        total: wire.total,
        has_next: wire.next.is_some(),
        tracks,
    }
}

/// Turns a playback state reply into a playback.
fn playback(wire: WirePlayback) -> Playback {
    Playback {
        track: wire
            .item
            .and_then(WireTrack::into_parts)
            .map(|parts| PlayingTrack {
                id: parts.id,
                name: parts.name,
                artists: parts.artists,
                duration: parts.duration,
                image: parts.image,
            }),
        is_playing: wire.is_playing,
        position: DurationMs::new(wire.progress_ms.unwrap_or(0)),
        device: wire
            .device
            .id
            .as_deref()
            .and_then(|id| DeviceId::parse(id).ok()),
        device_name: wire.device.name,
        shuffle: wire.shuffle_state,
        repeat: wire
            .repeat_state
            .as_deref()
            .and_then(Repeat::parse)
            .unwrap_or_default(),
        volume: wire.device.volume_percent.map(Volume::from_percent),
    }
}

/// Turns a devices reply into the devices that accept commands.
fn devices(wire: WireDevices) -> Vec<Device> {
    wire.devices
        .into_iter()
        .filter(|device| !device.is_restricted)
        .filter_map(|device| {
            let id = DeviceId::parse(device.id.as_deref()?).ok()?;
            Some(Device {
                id,
                name: device.name,
                is_active: device.is_active,
            })
        })
        .collect()
}

/// Says whether `granted`, a space separated scope list, holds every scope blazify asks for.
fn grants_every_scope(granted: &str) -> bool {
    SCOPES.split_ascii_whitespace().all(|wanted| {
        granted
            .split_ascii_whitespace()
            .any(|scope| scope == wanted)
    })
}

/// Reads the `Retry-After` wait of a 429 reply.
fn retry_after<B>(response: &Response<B>) -> RetryAfter {
    let seconds = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(DEFAULT_RETRY_AFTER_SECONDS);
    RetryAfter::new(Duration::from_secs(seconds))
}

/// Returns the reply when its status is success, else the error the status stands for.
fn accept(response: Response<Body>, endpoint: &'static str) -> Result<Response<Body>, WebError> {
    match response.status().as_u16() {
        200..=299 => Ok(response),
        STATUS_UNAUTHORIZED => Err(WebError::LoginExpired),
        STATUS_NOT_FOUND if endpoint == PLAYER_ENDPOINT => Err(WebError::NoActiveDevice),
        STATUS_TOO_MANY_REQUESTS => Err(WebError::RateLimited {
            retry_after: retry_after(&response),
        }),
        status => Err(WebError::Status { endpoint, status }),
    }
}

/// Reads the JSON body of an accepted reply.
///
/// The body is read whole and then parsed, because parsing straight from a
/// compressed reply reads it one byte at a time.
fn read_json<T: DeserializeOwned>(
    mut response: Response<Body>,
    endpoint: &'static str,
) -> Result<T, WebError> {
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES)
        .read_to_vec()
        .map_err(|source| WebError::Transport { endpoint, source })?;
    serde_json::from_slice(&bytes).map_err(|source| WebError::BadReply { endpoint, source })
}

/// Returns the `Authorization` header value for `access`.
fn bearer(access: &AccessToken) -> String {
    format!("Bearer {}", access.expose())
}

/// The HTTPS client for Spotify. Its clones share one connection pool and
/// one rate limit, so when Spotify tells one thread to wait, every thread waits.
#[derive(Debug, Clone)]
pub struct Client {
    /// The connection pool, with the timeout applied.
    agent: Agent,
    /// Until when Spotify refuses Web API requests. `None` when it does not.
    blocked_until: Arc<Mutex<Option<Instant>>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    /// Returns a client with the request timeout applied.
    pub fn new() -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .http_status_as_error(false)
            .max_idle_connections_per_host(MAX_IDLE_CONNECTIONS)
            .build();
        Self {
            agent: Agent::new_with_config(config),
            blocked_until: Arc::default(),
        }
    }

    /// Returns how much longer Spotify refuses Web API requests, `None` when it does not.
    pub fn blocked_for(&self) -> Option<Duration> {
        let blocked_until = *self
            .blocked_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        blocked_until
            .map(|until| until.saturating_duration_since(Instant::now()))
            .filter(|remaining| !remaining.is_zero())
    }

    /// Refuses Web API requests for `wait` from now, without asking Spotify.
    /// A longer wait already in place stays.
    pub fn block_for(&self, wait: RetryAfter) {
        let until = Instant::now() + wait.duration();
        let mut blocked_until = self
            .blocked_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if blocked_until.is_none_or(|current| current < until) {
            *blocked_until = Some(until);
        }
    }

    /// Lets a Web API request through unless Spotify said to wait.
    fn admit(&self) -> Result<(), WebError> {
        match self.blocked_for() {
            Some(remaining) => Err(WebError::RateLimited {
                retry_after: RetryAfter::new(remaining.max(Duration::from_secs(1))),
            }),
            None => Ok(()),
        }
    }

    /// Returns the Web API reply when its status is success. A reply that
    /// says to wait closes the Web API for every clone of this client.
    fn accept_api(
        &self,
        response: Response<Body>,
        endpoint: &'static str,
    ) -> Result<Response<Body>, WebError> {
        let accepted = accept(response, endpoint);
        if let Err(WebError::RateLimited { retry_after }) = &accepted {
            self.block_for(*retry_after);
        }
        accepted
    }

    /// Posts `form` to the token endpoint and reads the tokens.
    fn token_request(&self, form: &[(&str, &str)]) -> Result<Tokens, WebError> {
        self.admit()?;
        let response = self
            .agent
            .post(TOKEN_URL)
            .send_form(form.iter().copied())
            .map_err(|source| WebError::Transport {
                endpoint: TOKEN_ENDPOINT,
                source,
            })?;
        if response.status().as_u16() == STATUS_BAD_REQUEST {
            return Err(WebError::LoginExpired);
        }
        let wire: WireTokens =
            read_json(self.accept_api(response, TOKEN_ENDPOINT)?, TOKEN_ENDPOINT)?;
        if !grants_every_scope(&wire.scope) {
            return Err(WebError::LoginExpired);
        }
        Ok(Tokens {
            access: AccessToken(wire.access_token),
            refresh: wire.refresh_token.map(RefreshToken::new),
        })
    }

    /// Trades the login code for tokens.
    ///
    /// # Errors
    ///
    /// Fails when the request fails or Spotify rejects the code.
    pub fn exchange_code(
        &self,
        client_id: &ClientId,
        code: &AuthCode,
        pkce: &Pkce,
    ) -> Result<Tokens, WebError> {
        self.token_request(&[
            ("grant_type", "authorization_code"),
            ("code", &code.0),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", client_id.as_str()),
            ("code_verifier", &pkce.verifier),
        ])
    }

    /// Buys a new access token with the refresh token.
    ///
    /// # Errors
    ///
    /// Fails with [`WebError::LoginExpired`] when Spotify no longer accepts
    /// the refresh token or the login lacks a scope this build needs, and
    /// when the request fails.
    pub fn refresh(
        &self,
        client_id: &ClientId,
        refresh_token: &RefreshToken,
    ) -> Result<Tokens, WebError> {
        self.token_request(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
            ("client_id", client_id.as_str()),
        ])
    }

    /// Reads the page of a paged endpoint that starts at `offset`.
    pub(crate) fn page<T: DeserializeOwned>(
        &self,
        url: &str,
        offset: u32,
        access: &AccessToken,
        endpoint: &'static str,
    ) -> Result<T, WebError> {
        self.admit()?;
        let response = self
            .agent
            .get(url)
            .query("limit", SAVED_PAGE_LIMIT.to_string())
            .query("offset", offset.to_string())
            .header("Authorization", bearer(access))
            .call()
            .map_err(|source| WebError::Transport { endpoint, source })?;
        read_json(self.accept_api(response, endpoint)?, endpoint)
    }

    /// Reads the page of liked songs that starts at `offset`.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the token is rejected or Spotify asks to
    /// slow down.
    pub fn saved_tracks(&self, access: &AccessToken, offset: u32) -> Result<SavedPage, WebError> {
        self.page(SAVED_TRACKS_URL, offset, access, SAVED_TRACKS_ENDPOINT)
            .map(saved_page)
    }

    /// Reads what the listener's active device is doing, `None` when no device is active.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the token is rejected or Spotify asks to
    /// slow down.
    pub fn playback(&self, access: &AccessToken) -> Result<Option<Playback>, WebError> {
        self.admit()?;
        let response = self
            .agent
            .get(PLAYER_URL)
            .header("Authorization", bearer(access))
            .call()
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        let response = self.accept_api(response, PLAYER_ENDPOINT)?;
        if response.status().as_u16() != STATUS_OK {
            return Ok(None);
        }
        read_json(response, PLAYER_ENDPOINT).map(|wire| Some(playback(wire)))
    }

    /// Lists the devices that accept commands.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the token is rejected or Spotify asks to
    /// slow down.
    pub fn devices(&self, access: &AccessToken) -> Result<Vec<Device>, WebError> {
        self.admit()?;
        let response = self
            .agent
            .get(format!("{PLAYER_URL}/devices"))
            .header("Authorization", bearer(access))
            .call()
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        read_json(self.accept_api(response, PLAYER_ENDPOINT)?, PLAYER_ENDPOINT).map(devices)
    }

    /// Sends a play request with `body`, to `device` or to the active device.
    pub(crate) fn play(
        &self,
        access: &AccessToken,
        body: &impl Serialize,
        device: Option<&DeviceId>,
    ) -> Result<(), WebError> {
        self.admit()?;
        let mut request = self
            .agent
            .put(format!("{PLAYER_URL}/play"))
            .header("Authorization", bearer(access));
        if let Some(device) = device {
            request = request.query("device_id", device.as_str());
        }
        let response = request
            .send_json(body)
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        self.accept_api(response, PLAYER_ENDPOINT).map(drop)
    }

    /// Starts playing `tracks` in order, on `device` or on the active device.
    ///
    /// # Errors
    ///
    /// Fails with [`WebError::NoActiveDevice`] when no device is given and
    /// none is active, and when the request fails or is refused.
    pub fn play_tracks(
        &self,
        access: &AccessToken,
        tracks: &[TrackId],
        device: Option<&DeviceId>,
    ) -> Result<(), WebError> {
        let body = PlayBody {
            uris: tracks
                .iter()
                .map(|track| format!("spotify:track:{}", track.as_str()))
                .collect(),
        };
        self.play(access, &body, device)
    }

    /// Sends a command that needs no body to the active device.
    ///
    /// # Errors
    ///
    /// Fails with [`WebError::NoActiveDevice`] when no device is active, and
    /// when the request fails or is refused.
    pub fn transport(&self, access: &AccessToken, command: Transport) -> Result<(), WebError> {
        self.admit()?;
        let request = match command {
            Transport::Resume => self.agent.put(format!("{PLAYER_URL}/play")),
            Transport::Pause => self.agent.put(format!("{PLAYER_URL}/pause")),
            Transport::Next => self.agent.post(format!("{PLAYER_URL}/next")),
            Transport::Previous => self.agent.post(format!("{PLAYER_URL}/previous")),
        };
        let response = request
            .header("Authorization", bearer(access))
            .send_empty()
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        self.accept_api(response, PLAYER_ENDPOINT).map(drop)
    }

    /// Changes a playback setting on the active device.
    ///
    /// # Errors
    ///
    /// Fails with [`WebError::NoActiveDevice`] when no device is active, and
    /// when the request fails or is refused.
    pub fn set(&self, access: &AccessToken, setting: Setting) -> Result<(), WebError> {
        self.admit()?;
        let (path, name, value) = match setting {
            Setting::Shuffle(on) => ("shuffle", "state", on.to_string()),
            Setting::Repeat(repeat) => ("repeat", "state", repeat.as_str().to_owned()),
            Setting::Volume(volume) => ("volume", "volume_percent", volume.percent().to_string()),
        };
        let response = self
            .agent
            .put(format!("{PLAYER_URL}/{path}"))
            .query(name, value)
            .header("Authorization", bearer(access))
            .send_empty()
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        self.accept_api(response, PLAYER_ENDPOINT).map(drop)
    }

    /// Moves the active device's position to `position`.
    ///
    /// # Errors
    ///
    /// Fails with [`WebError::NoActiveDevice`] when no device is active, and
    /// when the request fails or is refused.
    pub fn seek(&self, access: &AccessToken, position: DurationMs) -> Result<(), WebError> {
        self.admit()?;
        let response = self
            .agent
            .put(format!("{PLAYER_URL}/seek"))
            .query("position_ms", position.as_ms().to_string())
            .header("Authorization", bearer(access))
            .send_empty()
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        self.accept_api(response, PLAYER_ENDPOINT).map(drop)
    }

    /// Makes `device` the active device without starting playback.
    ///
    /// # Errors
    ///
    /// Fails when the request fails or is refused.
    pub fn transfer(&self, access: &AccessToken, device: &DeviceId) -> Result<(), WebError> {
        self.admit()?;
        let response = self
            .agent
            .put(PLAYER_URL)
            .header("Authorization", bearer(access))
            .send_json(TransferBody {
                device_ids: [device.as_str()],
                play: false,
            })
            .map_err(|source| WebError::Transport {
                endpoint: PLAYER_ENDPOINT,
                source,
            })?;
        self.accept_api(response, PLAYER_ENDPOINT).map(drop)
    }

    /// Downloads the current Soloist release archive from Spotify.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the host refuses it or the archive is
    /// larger than blazify accepts.
    #[cfg(all(windows, target_arch = "x86_64"))]
    pub fn soloist_archive(&self) -> Result<Vec<u8>, WebError> {
        let transport = |source| WebError::Transport {
            endpoint: SOLOIST_ENDPOINT,
            source,
        };
        let response = self
            .agent
            .get(SOLOIST_ARCHIVE_URL)
            .config()
            .timeout_global(Some(SOLOIST_DOWNLOAD_TIMEOUT))
            .build()
            .call()
            .map_err(transport)?;
        accept(response, SOLOIST_ENDPOINT)?
            .body_mut()
            .with_config()
            .limit(MAX_SOLOIST_ARCHIVE_BYTES)
            .read_to_vec()
            .map_err(transport)
    }

    /// Downloads the cover image `key` from Spotify's image host.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the host refuses it or the image is
    /// larger than one mebibyte.
    pub fn image(&self, key: &ImageKey) -> Result<Vec<u8>, WebError> {
        let transport = |source| WebError::Transport {
            endpoint: IMAGE_ENDPOINT,
            source,
        };
        let response = self
            .agent
            .get(format!("{IMAGE_URL_PREFIX}{}", key.as_str()))
            .call()
            .map_err(transport)?;
        let mut response = accept(response, IMAGE_ENDPOINT)?;
        if response.status().as_u16() == STATUS_NO_CONTENT {
            return Err(WebError::Status {
                endpoint: IMAGE_ENDPOINT,
                status: STATUS_NO_CONTENT,
            });
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_IMAGE_BYTES)
            .read_to_vec()
            .map_err(transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_retry_after_is_cut_to_two_days_and_does_not_overflow_the_clock() {
        let two_days = Duration::from_hours(48);
        let response = Response::builder()
            .status(STATUS_TOO_MANY_REQUESTS)
            .header("retry-after", "18446744073709551615")
            .body(())
            .unwrap();
        assert_eq!(retry_after(&response).duration(), two_days);
        let client = Client::new();
        client.block_for(RetryAfter::new(Duration::MAX));
        let blocked = client.blocked_for().unwrap();
        assert!(blocked <= two_days && blocked > Duration::from_hours(47));
    }

    const PAGE: &str = r#"{
        "href": "x", "limit": 50, "offset": 0, "previous": null,
        "next": "https://api.spotify.com/v1/me/tracks?offset=50&limit=50",
        "total": 321,
        "items": [
            {"added_at": "2026-03-01T10:00:00Z", "track": {
                "id": "4uLU6hMCjMI75M1A2tKUQC", "name": "First", "duration_ms": 201000,
                "artists": [{"name": "Ann"}, {"name": "Bo"}], "album": {"name": "Debut", "images": [{"url": "https://i.scdn.co/image/big640", "width": 640, "height": 640}, {"url": "https://i.scdn.co/image/small64", "width": 64, "height": 64}]}}},
            {"added_at": "2026-02-01T10:00:00Z", "track": {
                "id": null, "name": "A local file", "duration_ms": 5, "artists": [], "album": null}},
            {"added_at": "2026-01-01T10:00:00Z", "track": null}
        ]
    }"#;

    #[test]
    fn a_page_parses_and_rows_without_an_id_are_skipped() {
        let page = saved_page(serde_json::from_str(PAGE).unwrap());
        assert_eq!(page.total, 321);
        assert!(page.has_next);
        assert_eq!(
            page.tracks,
            vec![SavedTrack {
                id: TrackId::parse("4uLU6hMCjMI75M1A2tKUQC").unwrap(),
                name: "First".to_owned(),
                artists: "Ann, Bo".to_owned(),
                album: "Debut".to_owned(),
                duration: DurationMs::new(201_000),
                added_at: Some("2026-03-01T10:00:00Z".to_owned()),
                image: Some(ImageKey::parse("small64").unwrap()),
            }]
        );
    }

    #[test]
    fn the_last_page_has_no_next() {
        let page =
            saved_page(serde_json::from_str(r#"{"total": 0, "next": null, "items": []}"#).unwrap());
        assert!(!page.has_next);
        assert_eq!(page.tracks, Vec::new());
    }

    #[test]
    fn a_reply_that_is_not_a_page_does_not_parse() {
        assert!(serde_json::from_str::<WireSavedPage>(r#"{"error": {"status": 500}}"#).is_err());
    }

    #[test]
    fn playback_state_parses_and_an_episode_has_no_track() {
        let playing: WirePlayback = serde_json::from_str(
            r#"{"device": {"id": "dev1", "name": "Desk", "is_active": true, "volume_percent": 59},
                "progress_ms": 81000, "is_playing": true,
                "shuffle_state": true, "repeat_state": "track",
                "item": {"id": "4uLU6hMCjMI75M1A2tKUQC", "name": "First", "duration_ms": 157000,
                         "artists": [{"name": "Ann"}], "album": {"name": "Debut", "images": []}}}"#,
        )
        .unwrap();
        assert_eq!(
            playback(playing),
            Playback {
                track: Some(PlayingTrack {
                    id: TrackId::parse("4uLU6hMCjMI75M1A2tKUQC").unwrap(),
                    name: "First".to_owned(),
                    artists: "Ann".to_owned(),
                    duration: DurationMs::new(157_000),
                    image: None,
                }),
                is_playing: true,
                position: DurationMs::new(81_000),
                device_name: "Desk".to_owned(),
                device: Some(DeviceId::parse("dev1").unwrap()),
                shuffle: true,
                repeat: Repeat::Track,
                volume: Some(Volume::from_percent(59)),
            }
        );
        let between: WirePlayback = serde_json::from_str(
            r#"{"device": {"id": null, "name": "Phone"}, "progress_ms": null,
                "is_playing": false, "item": null}"#,
        )
        .unwrap();
        assert_eq!(playback(between).track, None);
    }

    #[test]
    fn restricted_and_unaddressable_devices_are_left_out() {
        let wire: WireDevices = serde_json::from_str(
            r#"{"devices": [
                {"id": "dev1", "name": "Desk", "is_active": true, "is_restricted": false},
                {"id": "dev2", "name": "Locked", "is_active": false, "is_restricted": true},
                {"id": null, "name": "Ghost"}]}"#,
        )
        .unwrap();
        assert_eq!(
            devices(wire),
            vec![Device {
                id: DeviceId::parse("dev1").unwrap(),
                name: "Desk".to_owned(),
                is_active: true
            }]
        );
    }

    #[test]
    fn a_login_missing_a_scope_does_not_count() {
        assert!(grants_every_scope(
            "streaming user-read-private user-modify-playback-state user-library-read \
             user-read-email user-read-playback-state playlist-read-collaborative \
             playlist-read-private"
        ));
        assert!(!grants_every_scope(
            "streaming user-read-private user-modify-playback-state user-library-read \
             user-read-email user-read-playback-state"
        ));
        assert!(!grants_every_scope("user-library-read"));
        assert!(!grants_every_scope(""));
    }
}
