//! The in-app player on Linux, where it cannot run: wry's Linux webview
//! needs a GTK main loop on the window's thread, and GPUI does not run one.
//! Playback there goes through Spotify Soloist.

use std::path::Path;

use blazify_model::DurationMs;
use raw_window_handle::HasWindowHandle;

use crate::{HostError, HostEvent};

/// The in-app player. No value of it exists on Linux.
#[derive(Debug)]
pub enum Host {}

impl Host {
    /// Refuses to start: Linux has no webview blazify can host.
    ///
    /// # Errors
    ///
    /// Always fails with [`HostError::Unsupported`].
    pub fn start(
        _window: &impl HasWindowHandle,
        _profile_folder: &Path,
        _on_event: impl Fn(HostEvent) + 'static,
    ) -> Result<Self, HostError> {
        Err(HostError::Unsupported)
    }

    /// Hands the SDK an access token. Unreachable, as no host exists.
    ///
    /// # Errors
    ///
    /// Never returns.
    pub fn deliver_token(&self, _token: &str) -> Result<(), HostError> {
        match *self {}
    }

    /// Jumps to a position. Unreachable, as no host exists.
    ///
    /// # Errors
    ///
    /// Never returns.
    pub fn seek(&self, _position: DurationMs) -> Result<(), HostError> {
        match *self {}
    }

    /// Pauses or continues. Unreachable, as no host exists.
    ///
    /// # Errors
    ///
    /// Never returns.
    pub fn toggle_play(&self) -> Result<(), HostError> {
        match *self {}
    }

    /// Skips to the next track. Unreachable, as no host exists.
    ///
    /// # Errors
    ///
    /// Never returns.
    pub fn next(&self) -> Result<(), HostError> {
        match *self {}
    }

    /// Goes back to the previous track. Unreachable, as no host exists.
    ///
    /// # Errors
    ///
    /// Never returns.
    pub fn previous(&self) -> Result<(), HostError> {
        match *self {}
    }
}
