//! The in-app player: a one pixel system webview that runs Spotify's Web
//! Playback SDK, so blazify itself is a Spotify device and plays the sound.
//!
//! The webview lives on the thread that owns the window. The SDK decrypts and
//! plays the audio. This crate only starts it, hands it access tokens and
//! forwards a few commands.

use std::borrow::Cow;
use std::fmt;
use std::path::Path;

use blazify_model::{DeviceId, DurationMs};
use serde::Deserialize;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::http::{Request, Response, StatusCode, header::CONTENT_TYPE};
use wry::raw_window_handle::HasWindowHandle;
use wry::{Rect, WebContext, WebView, WebViewBuilder};

/// The page that loads the SDK and reports to the host.
const PLAYER_PAGE: &str = include_str!("player.html");
/// The custom protocol the page is served under.
const PROTOCOL: &str = "blazify";
/// The page's address. A `.localhost` name is a secure context, which the
/// SDK's protected playback needs.
#[cfg(windows)]
const PLAYER_URL: &str = "https://blazify.localhost/";
/// The page's address.
#[cfg(not(windows))]
const PLAYER_URL: &str = "blazify://localhost/";
/// The browser arguments: the two wry passes by default, which a custom list
/// replaces, and software rendering, since a one pixel view needs no GPU and
/// the GPU process is the largest the webview starts.
#[cfg(windows)]
const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                                 --autoplay-policy=no-user-gesture-required --disable-gpu";
/// Longest message accepted from the page, in bytes.
const MAX_MESSAGE_LEN_BYTES: usize = 4096;
/// Longest error text kept from the page, in characters.
const MAX_FAILURE_LEN_CHARS: usize = 200;
/// Edge of the webview, in logical pixels. One pixel stays visible because a
/// hidden webview never loads the audio.
const WEBVIEW_EDGE: u32 = 1;

/// Something the in-app player reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// The SDK asks for an access token. Answer with [`Host::deliver_token`].
    TokenWanted,
    /// The player is a Spotify device with this id.
    Ready(DeviceId),
    /// The player lost its connection to Spotify.
    NotReady,
    /// The SDK reported an error, with its text.
    Failed(String),
}

/// Says why the in-app player could not start or take a command.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// The system webview failed.
    #[error("the in-app player's webview failed: {0}")]
    Webview(#[from] wry::Error),
    /// A value could not be written as a script argument.
    #[error("the in-app player could not encode a value: {0}")]
    Encode(#[from] serde_json::Error),
}

/// A message from the page.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PageMessage {
    /// The SDK asks for an access token.
    TokenWanted,
    /// The SDK connected.
    Ready {
        /// The device id Spotify gave the player.
        device_id: String,
    },
    /// The SDK lost its connection.
    NotReady,
    /// The SDK reported an error.
    Failed {
        /// The SDK's name for the error.
        cause: String,
        /// The SDK's text for the error.
        message: String,
    },
}

/// Turns the text the page posted into an event, `None` when it is not one.
fn parse_message(text: &str) -> Option<HostEvent> {
    if text.len() > MAX_MESSAGE_LEN_BYTES {
        return None;
    }
    Some(match serde_json::from_str(text).ok()? {
        PageMessage::TokenWanted => HostEvent::TokenWanted,
        PageMessage::Ready { device_id } => HostEvent::Ready(DeviceId::parse(&device_id).ok()?),
        PageMessage::NotReady => HostEvent::NotReady,
        PageMessage::Failed { cause, message } => HostEvent::Failed(
            format!("{cause}: {message}")
                .chars()
                .take(MAX_FAILURE_LEN_CHARS)
                .collect(),
        ),
    })
}

/// Serves the player page for every request under the custom protocol.
fn serve_page(_request: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let page = Cow::Borrowed(PLAYER_PAGE.as_bytes());
    Response::builder()
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .body(page)
        .unwrap_or_else(|_| {
            let mut response = Response::new(Cow::Borrowed(&[][..]));
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            response
        })
}

/// The in-app player. Dropping it stops the sound.
pub struct Host {
    /// The webview that runs the SDK.
    webview: WebView,
    /// The browser profile the webview uses. Kept alive with the webview.
    _context: WebContext,
}

impl fmt::Debug for Host {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Host").finish_non_exhaustive()
    }
}

impl Host {
    /// Starts the in-app player as a one pixel child of `window`.
    ///
    /// Call it on the thread that owns `window`. `on_event` runs on that
    /// thread too.
    ///
    /// # Arguments
    ///
    /// * `profile_folder` - where the webview keeps its browser profile.
    ///
    /// # Errors
    ///
    /// Fails when the system has no webview or it cannot be created.
    pub fn start(
        window: &impl HasWindowHandle,
        profile_folder: &Path,
        on_event: impl Fn(HostEvent) + 'static,
    ) -> Result<Self, HostError> {
        let mut context = WebContext::new(Some(profile_folder.to_path_buf()));
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_custom_protocol(PROTOCOL.to_owned(), |_, request| serve_page(request))
            .with_url(PLAYER_URL)
            .with_autoplay(true)
            .with_visible(true)
            .with_focused(false)
            .with_bounds(Rect {
                position: LogicalPosition::new(0, 0).into(),
                size: LogicalSize::new(WEBVIEW_EDGE, WEBVIEW_EDGE).into(),
            })
            .with_ipc_handler(move |request: Request<String>| {
                if let Some(event) = parse_message(request.body()) {
                    on_event(event);
                }
            });
        #[cfg(windows)]
        let builder = {
            use wry::WebViewBuilderExtWindows;
            builder
                .with_https_scheme(true)
                .with_additional_browser_args(BROWSER_ARGUMENTS)
        };
        let webview = builder.build_as_child(window)?;
        #[cfg(windows)]
        {
            use wry::{MemoryUsageLevel, WebViewExtWindows};
            webview.set_memory_usage_level(MemoryUsageLevel::Low)?;
        }
        Ok(Self {
            webview,
            _context: context,
        })
    }

    /// Hands the SDK the access token it asked for.
    ///
    /// # Errors
    ///
    /// Fails when the webview refuses the script.
    pub fn deliver_token(&self, token: &str) -> Result<(), HostError> {
        let argument = serde_json::to_string(token)?;
        Ok(self
            .webview
            .evaluate_script(&format!("window.blazifyToken({argument})"))?)
    }

    /// Jumps to `position` in the playing track.
    ///
    /// # Errors
    ///
    /// Fails when the webview refuses the script.
    pub fn seek(&self, position: DurationMs) -> Result<(), HostError> {
        self.call(&format!("seek({})", position.as_ms()))
    }

    /// Pauses when playing, continues when paused.
    ///
    /// # Errors
    ///
    /// Fails when the webview refuses the script.
    pub fn toggle_play(&self) -> Result<(), HostError> {
        self.call("togglePlay()")
    }

    /// Skips to the next track.
    ///
    /// # Errors
    ///
    /// Fails when the webview refuses the script.
    pub fn next(&self) -> Result<(), HostError> {
        self.call("nextTrack()")
    }

    /// Goes back to the previous track.
    ///
    /// # Errors
    ///
    /// Fails when the webview refuses the script.
    pub fn previous(&self) -> Result<(), HostError> {
        self.call("previousTrack()")
    }

    /// Calls a method of the SDK player, when the SDK has loaded.
    fn call(&self, method_call: &str) -> Result<(), HostError> {
        Ok(self
            .webview
            .evaluate_script(&format!("window.blazifyPlayer?.{method_call}"))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_messages_become_events() {
        assert_eq!(
            parse_message(r#"{"kind":"token_wanted"}"#),
            Some(HostEvent::TokenWanted)
        );
        assert_eq!(
            parse_message(r#"{"kind":"ready","device_id":"abc123"}"#),
            Some(HostEvent::Ready(DeviceId::parse("abc123").unwrap()))
        );
        assert_eq!(
            parse_message(r#"{"kind":"not_ready"}"#),
            Some(HostEvent::NotReady)
        );
        assert_eq!(
            parse_message(r#"{"kind":"failed","cause":"account_error","message":"no premium"}"#),
            Some(HostEvent::Failed("account_error: no premium".to_owned()))
        );
    }

    #[test]
    fn hostile_page_messages_are_dropped() {
        assert_eq!(parse_message("not json"), None);
        assert_eq!(parse_message(r#"{"kind":"unknown"}"#), None);
        assert_eq!(
            parse_message(r#"{"kind":"ready","device_id":"has space"}"#),
            None
        );
        let huge = format!(
            r#"{{"kind":"failed","cause":"x","message":"{}"}}"#,
            "a".repeat(5000)
        );
        assert_eq!(parse_message(&huge), None);
    }

    #[test]
    fn a_long_failure_text_is_cut() {
        let long = format!(
            r#"{{"kind":"failed","cause":"x","message":"{}"}}"#,
            "a".repeat(900)
        );
        let Some(HostEvent::Failed(text)) = parse_message(&long) else {
            panic!("expected a failure");
        };
        assert_eq!(text.chars().count(), MAX_FAILURE_LEN_CHARS);
    }
}
