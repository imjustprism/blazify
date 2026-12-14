//! The in-app player: a one pixel system webview that runs Spotify's Web
//! Playback SDK, so blazify itself is a Spotify device and plays the sound.
//!
//! The webview lives on the thread that owns the window. The SDK decrypts and
//! plays the audio. This crate only starts it, hands it access tokens and
//! forwards a few commands.

use blazify_model::DeviceId;

#[cfg(target_os = "linux")]
mod unsupported;
#[cfg(not(target_os = "linux"))]
mod webview;

#[cfg(target_os = "linux")]
pub use unsupported::Host;
#[cfg(not(target_os = "linux"))]
pub use webview::Host;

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
    #[cfg(not(target_os = "linux"))]
    #[error("the in-app player's webview failed: {0}")]
    Webview(#[from] wry::Error),
    /// A value could not be written as a script argument.
    #[cfg(not(target_os = "linux"))]
    #[error("the in-app player could not encode a value: {0}")]
    Encode(#[from] serde_json::Error),
    /// This system has no webview blazify can host.
    #[cfg(target_os = "linux")]
    #[error("the in-app player is not available on Linux, set up Spotify Soloist to play here")]
    Unsupported,
}
