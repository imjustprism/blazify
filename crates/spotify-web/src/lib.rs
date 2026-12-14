//! The Spotify Web API client: `OAuth` with PKCE, the liked songs reader and
//! the keychain entries that hold the listener's credentials.

mod api;
mod auth;
mod browse;
pub mod credentials;

pub use api::{Client, Device, SavedPage, Setting, Tokens, Transport};
pub use auth::{AuthCode, Pkce, authorize_url, bind_callback_listener, wait_for_code};
pub use browse::CollectionPage;

use std::fmt;
use std::time::Duration;

/// The longest wait blazify takes from a `Retry-After` header. Spotify asks
/// for close to a day at times. A longer or broken value is cut to this, so a
/// hostile header can neither overflow the clock nor shut the Web API for good.
const MAX_RETRY_AFTER: Duration = Duration::from_hours(48);

/// How long Spotify asked blazify to wait, at most [`MAX_RETRY_AFTER`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RetryAfter(Duration);

impl RetryAfter {
    /// Returns the wait of `requested`, cut to [`MAX_RETRY_AFTER`].
    #[must_use]
    pub fn new(requested: Duration) -> Self {
        Self(requested.min(MAX_RETRY_AFTER))
    }

    /// Returns the wait.
    #[must_use]
    pub const fn duration(self) -> Duration {
        self.0
    }
}

impl fmt::Display for RetryAfter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&wait_text(self.0.as_secs()))
    }
}

/// Returns `seconds` as a length of time a listener reads at a glance.
fn wait_text(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    if hours > 0 {
        format!("{hours} h {minutes} min")
    } else if minutes > 0 {
        format!("{minutes} min")
    } else {
        format!("{seconds} s")
    }
}

/// Says why a call to Spotify or to the keychain failed.
#[derive(Debug, thiserror::Error)]
pub enum WebError {
    /// The request did not complete: no network, a timeout or a broken reply.
    #[error("the request to {endpoint} failed: {source}")]
    Transport {
        /// The endpoint that was called.
        endpoint: &'static str,
        /// What the HTTP client reported.
        source: ureq::Error,
    },
    /// Spotify answered with a status that is not success.
    #[error("{endpoint} answered HTTP {status}")]
    Status {
        /// The endpoint that was called.
        endpoint: &'static str,
        /// The HTTP status code.
        status: u16,
    },
    /// Spotify asked to slow down.
    #[error("Spotify limits requests for another {retry_after}")]
    RateLimited {
        /// How long to wait, from the `Retry-After` header.
        retry_after: RetryAfter,
    },
    /// The stored login is no longer accepted. The listener must connect again.
    #[error("Spotify no longer accepts the stored login, connect again")]
    LoginExpired,
    /// Spotify answered with something that is not the expected JSON.
    #[error("{endpoint} sent a reply blazify cannot read: {source}")]
    BadReply {
        /// Which endpoint answered.
        endpoint: &'static str,
        /// What did not parse.
        source: serde_json::Error,
    },
    /// No device is active, so there is nothing to send the command to.
    #[error("no Spotify device is active, open Spotify on any device")]
    NoActiveDevice,
    /// The system could not give random bytes.
    #[error("the system random source failed: {0}")]
    Random(getrandom::Error),
    /// The login callback socket failed.
    #[error("the login callback on 127.0.0.1:{port} failed: {source}")]
    Callback {
        /// The loopback port the callback listens on.
        port: u16,
        /// The socket error.
        source: std::io::Error,
    },
    /// Nobody finished the login in the browser in time.
    #[error("no login arrived within {seconds} s")]
    LoginTimedOut {
        /// How long the callback waited, in seconds.
        seconds: u64,
    },
    /// Spotify sent the browser back with an error instead of a code.
    #[error("Spotify refused the login: {0}")]
    LoginRefused(String),
    /// The keychain refused to read or write an entry.
    #[error("the system keychain failed for {entry}: {source}")]
    Keychain {
        /// The keychain entry name.
        entry: &'static str,
        /// What the keychain reported.
        source: keyring::Error,
    },
}

/// A short-lived token that authorizes Web API calls. Never logged.
#[derive(Clone)]
pub struct AccessToken(String);

/// A long-lived token that buys new access tokens. Never logged.
#[derive(Clone)]
pub struct RefreshToken(String);

impl AccessToken {
    /// Returns the token text, for an `Authorization` header or for Spotify's own player.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl RefreshToken {
    /// Wraps a refresh token read from the keychain or from Spotify.
    fn new(text: String) -> Self {
        Self(text)
    }

    /// Returns the token text for a token request or the keychain.
    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(redacted)")
    }
}

impl fmt::Debug for RefreshToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RefreshToken(redacted)")
    }
}
