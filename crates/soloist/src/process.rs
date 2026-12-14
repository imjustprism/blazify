//! The Soloist child process: handed the listener's API key, started, found
//! through the port file it writes, and stopped when blazify lets go of it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::{ApiKey, PROGRAM_NAME, SoloistError};

/// The file in Soloist's data folder that holds its WebSocket port while it runs.
const PORT_FILE: &str = "ws.port";
/// Soloist's data folder inside its home folder.
const DATA_FOLDER: &str = "data";
/// Soloist's playback cache folder inside its home folder.
const CACHE_FOLDER: &str = "cache";
/// The file inside Soloist's home folder that holds what Soloist printed
/// during its last run. A new run starts it again, so it stays small.
const LOG_FILE: &str = "soloist.log";
/// The address Soloist is told to listen on: loopback only, and a port the
/// system picks, because the WebSocket has no authentication of its own.
const LISTEN_ON: &str = "127.0.0.1:0";
/// The volume Soloist starts at, in percent. Its own default is 40, which
/// reads as a fault. The system mixer sets the loudness.
const FULL_VOLUME: &str = "100";
/// Largest playback cache Soloist may keep, in MB.
const CACHE_LIMIT_MB: &str = "1024";
/// Longest wait for Soloist to store the API key.
const KEY_SETUP_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for Soloist to write its port file.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Pause between two looks for the port file.
const START_POLL: Duration = Duration::from_millis(25);
/// The exit code of a Soloist build older than 90 days.
const EXIT_EXPIRED: i32 = 10;
/// Longest port file read, in bytes. A port is at most five digits.
const MAX_PORT_FILE_BYTES: u64 = 16;

/// A running Soloist process. Dropping it stops the process.
#[derive(Debug)]
pub(crate) struct Daemon {
    /// The child process.
    child: Child,
    /// The loopback port its WebSocket listens on.
    pub(crate) port: u16,
}

/// Returns the port in `text`, `None` while the file is still being written.
fn parse_port(text: &str) -> Option<u16> {
    text.trim().parse().ok().filter(|port| *port != 0)
}

/// Reads the port file, `None` while it is missing or incomplete.
fn read_port(file: &Path) -> Option<u16> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(MAX_PORT_FILE_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    parse_port(&text)
}

/// Returns a command for the Soloist executable that opens no console window.
fn soloist(home: &Path) -> Command {
    let mut command = Command::new(home.join(PROGRAM_NAME));
    command.stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// The Windows flag that starts a console program without a console window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Waits until `child` exits, and stops it when it takes longer than `timeout`.
fn wait(child: &mut Child, timeout: Duration) -> Result<ExitStatus, SoloistError> {
    let give_up_at = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(SoloistError::Spawn)? {
            return Ok(status);
        }
        if Instant::now() >= give_up_at {
            return child
                .kill()
                .and_then(|()| child.wait())
                .map_err(SoloistError::Spawn);
        }
        thread::sleep(START_POLL);
    }
}

/// Has Soloist store `api_key` in its data folder. The key goes through
/// standard input, so it never shows in a process list.
fn store_api_key(home: &Path, data: &Path, api_key: &ApiKey) -> Result<(), SoloistError> {
    let mut child = soloist(home)
        .arg("setup-api-key")
        .arg("--data-dir")
        .arg(data)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(SoloistError::Spawn)?;
    if let Some(mut input) = child.stdin.take() {
        writeln!(input, "{}", api_key.expose()).map_err(SoloistError::Spawn)?;
    }
    let status = wait(&mut child, KEY_SETUP_TIMEOUT)?;
    if status.success() {
        Ok(())
    } else {
        Err(SoloistError::KeyRefused {
            code: status.code(),
        })
    }
}

impl Daemon {
    /// Stores the API key, starts Soloist and waits until its WebSocket listens.
    ///
    /// # Arguments
    ///
    /// * `home` - the folder that holds the Soloist executable and its data
    ///   and cache folders. The same folder across starts keeps the device
    ///   paired.
    /// * `device_name` - the name the device shows under in Spotify.
    /// * `api_key` - the listener's Soloist API key.
    ///
    /// # Errors
    ///
    /// Fails when the process cannot start, exits early, or does not listen
    /// in time. In each case no process is left running.
    pub(crate) fn start(
        home: &Path,
        device_name: &str,
        api_key: &ApiKey,
    ) -> Result<Self, SoloistError> {
        let data: PathBuf = home.join(DATA_FOLDER);
        let port_file = data.join(PORT_FILE);
        match std::fs::remove_file(&port_file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(SoloistError::StalePortFile { source }),
        }
        store_api_key(home, &data, api_key)?;
        let mut command = soloist(home);
        command
            .arg("--device-name")
            .arg(device_name)
            .arg("--data-dir")
            .arg(&data)
            .arg("--cache-dir")
            .arg(home.join(CACHE_FOLDER))
            .arg("--cache-size")
            .arg(CACHE_LIMIT_MB)
            .arg("--initial-volume")
            .arg(FULL_VOLUME)
            .arg("--ws")
            .arg(LISTEN_ON)
            .stdin(Stdio::null());
        let log = std::fs::File::create(home.join(LOG_FILE))
            .and_then(|log| Ok((log.try_clone()?, log)))
            .map_err(SoloistError::Spawn)?;
        command.stdout(log.0).stderr(log.1);
        let child = command.spawn().map_err(SoloistError::Spawn)?;
        let mut daemon = Self { child, port: 0 };
        let give_up_at = Instant::now() + START_TIMEOUT;
        loop {
            if let Some(port) = read_port(&port_file) {
                daemon.port = port;
                return Ok(daemon);
            }
            if let Some(status) = daemon.child.try_wait().map_err(SoloistError::Spawn)? {
                return Err(match status.code() {
                    Some(EXIT_EXPIRED) => SoloistError::Expired,
                    code => SoloistError::Exited { code },
                });
            }
            if Instant::now() >= give_up_at {
                return Err(SoloistError::NoPort);
            }
            thread::sleep(START_POLL);
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill().and_then(|()| self.child.wait().map(drop)) {
            eprintln!("blazify: soloist could not be stopped: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_is_read_only_when_it_is_whole() {
        assert_eq!(parse_port("49731\n"), Some(49_731));
        assert_eq!(parse_port(""), None);
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("70000"), None);
        assert_eq!(parse_port("127.0.0.1"), None);
    }
}
