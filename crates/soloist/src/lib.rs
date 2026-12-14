//! Spotify Soloist as blazify's player: Spotify's own headless client, run
//! as a child process and driven over its local WebSocket API.
//!
//! Soloist plays the sound and is a Spotify Connect device. Blazify sends it
//! commands and shows what it reports. The executable comes from Spotify and
//! is not part of blazify.

mod install;
mod link;
mod process;
mod protocol;

use std::fmt;
use std::path::Path;

pub use install::unpack;
pub use protocol::{Control, Options, PlayState, Position, SoloistEvent};

/// The file name of the Soloist executable, in the archive and on disk.
pub const PROGRAM_NAME: &str = if cfg!(windows) {
    "soloist.exe"
} else {
    "soloist"
};

/// Where Spotify publishes the Soloist build for this system, `None` where it
/// publishes none. Windows builds are zip archives, the others tar.gz.
pub const ARCHIVE_URL: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz")
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some("https://soloist-builds.spotifycdn.com/soloist_release_arm64.tar.gz")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz")
} else {
    None
};

/// Longest API key accepted, in bytes.
const MAX_API_KEY_LEN_BYTES: usize = 512;

/// Says why Soloist could not be started or reached.
#[derive(Debug, thiserror::Error)]
pub enum SoloistError {
    /// The text is not usable as an API key.
    #[error("a soloist api key is 1 to {MAX_API_KEY_LEN_BYTES} visible ASCII characters")]
    BadApiKey,
    /// The port file of an earlier run could not be removed.
    #[error("cannot remove soloist's old port file: {source}")]
    StalePortFile {
        /// What the file system reported.
        source: std::io::Error,
    },
    /// The executable could not be started or watched.
    #[error("cannot start soloist: {0}")]
    Spawn(std::io::Error),
    /// The release archive is not a zip file or holds no executable.
    #[cfg(windows)]
    #[error("the soloist archive cannot be read: {0}")]
    Archive(zip::result::ZipError),
    /// The release archive is not a tar.gz file.
    #[cfg(not(windows))]
    #[error("the soloist archive cannot be read: {0}")]
    Archive(std::io::Error),
    /// The release archive holds no executable.
    #[cfg(not(windows))]
    #[error("the soloist archive holds no {PROGRAM_NAME}")]
    MissingProgram,
    /// The executable in the archive is larger than blazify accepts.
    #[error("the soloist executable in the archive is {len_bytes} bytes, too large")]
    ProgramTooLarge {
        /// Its size.
        len_bytes: u64,
    },
    /// The executable could not be written.
    #[error("cannot install soloist: {0}")]
    Install(std::io::Error),
    /// Soloist did not take the API key.
    #[error("soloist refused the api key (exit code {code:?})")]
    KeyRefused {
        /// The exit code, `None` when the system gave none.
        code: Option<i32>,
    },
    /// The build is older than 90 days and refuses to run.
    #[error("this soloist build has expired")]
    Expired,
    /// The process ended before it listened.
    #[error(
        "soloist stopped right after it started (exit code {code:?}), check the api key and \
         that no other soloist uses the same folder"
    )]
    Exited {
        /// The exit code, `None` when the system gave none.
        code: Option<i32>,
    },
    /// The process runs but never wrote its port file.
    #[error("soloist did not open its local port in time")]
    NoPort,
    /// The connection thread could not start.
    #[error("cannot start the soloist connection thread: {0}")]
    Thread(std::io::Error),
    /// The local port did not accept the connection.
    #[error("cannot connect to soloist: {0}")]
    Connect(std::io::Error),
    /// The local port took too long to accept the connection and the handshake.
    #[error("soloist did not answer on its local port within {seconds} s")]
    HandshakeTimeout {
        /// How long blazify waited, in seconds.
        seconds: u64,
    },
    /// The WebSocket failed.
    #[error("the soloist connection broke: {0}")]
    Socket(async_tungstenite::tungstenite::Error),
    /// The connection is closed.
    #[error("soloist is not connected")]
    NotConnected,
    /// Too many commands wait for the connection. The newest one was dropped.
    #[error("soloist is busy, try again in a moment")]
    QueueFull,
}

/// The listener's Soloist API key. Its text is never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// Returns the API key held in `text`, without surrounding white space.
    ///
    /// # Errors
    ///
    /// Fails when the text is empty, too long, or holds a character that is
    /// not a visible ASCII character.
    pub fn parse(text: &str) -> Result<Self, SoloistError> {
        let text = text.trim();
        let fits = !text.is_empty() && text.len() <= MAX_API_KEY_LEN_BYTES;
        if fits && text.bytes().all(|byte| byte.is_ascii_graphic()) {
            Ok(Self(text.to_owned()))
        } else {
            Err(SoloistError::BadApiKey)
        }
    }

    /// Returns the key text, for the keychain and Soloist's own key setup only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ApiKey(hidden)")
    }
}

/// A running Soloist with an open connection. Dropping it stops Soloist.
#[derive(Debug)]
pub struct Soloist {
    /// The connection. Declared first, so it closes before the process stops.
    link: link::Link,
    /// The process.
    _daemon: process::Daemon,
}

impl Soloist {
    /// Starts Soloist and connects to it.
    ///
    /// This blocks until Soloist listens, which takes about a second.
    ///
    /// # Arguments
    ///
    /// * `home` - the folder that holds the Soloist executable, its data and
    ///   its cache. The same folder across starts keeps the device paired.
    /// * `device_name` - the name the device shows under in Spotify.
    /// * `api_key` - the listener's Soloist API key.
    /// * `on_event` - called on the connection thread for every event,
    ///   [`SoloistEvent::Closed`] last.
    ///
    /// # Errors
    ///
    /// Fails when Soloist cannot start or does not listen. No process is
    /// left running in that case.
    pub fn start(
        home: &Path,
        device_name: &str,
        api_key: &ApiKey,
        on_event: impl FnMut(SoloistEvent) + Send + 'static,
    ) -> Result<Self, SoloistError> {
        let daemon = process::Daemon::start(home, device_name, api_key)?;
        let link = link::Link::open(daemon.port, on_event)?;
        Ok(Self {
            link,
            _daemon: daemon,
        })
    }

    /// Sends `control` to Soloist. The effect arrives later as an event.
    ///
    /// # Errors
    ///
    /// Fails when the connection is gone or too many commands wait.
    pub fn send(&self, control: Control) -> Result<(), SoloistError> {
        self.link.send(control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_api_key_is_trimmed_checked_and_never_printed() {
        let key = ApiKey::parse("  abc-DEF_123\r\n").unwrap();
        assert_eq!(key.expose(), "abc-DEF_123");
        assert_eq!(format!("{key:?}"), "ApiKey(hidden)");
        assert!(ApiKey::parse("   ").is_err());
        assert!(ApiKey::parse("two words").is_err());
        assert!(ApiKey::parse(&"k".repeat(MAX_API_KEY_LEN_BYTES + 1)).is_err());
    }
}
