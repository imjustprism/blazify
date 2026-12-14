//! The engine: the threads that own the store and the Spotify clients, take
//! commands from the UI and send back snapshots.

mod auth;
mod browse;
mod images;
mod library;
mod player;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use blazify_model::{ClientId, Collection, ContextId, ImageKey, Playback, SavedTrack};
pub use blazify_soloist::ApiKey as SoloistApiKey;
pub use blazify_spotify_web::AccessToken;
use blazify_spotify_web::{Client, RetryAfter, WebError, credentials};
use blazify_store::{Store, StoreError};

pub use images::image_path;
pub use player::{LocalDevice, PlayerCommand, Visibility};

/// Events the UI may leave unread before a thread waits for it.
const EVENT_QUEUE_LEN: usize = 64;
/// The library database file inside the data folder.
const DATABASE_FILE: &str = "library.sqlite";
/// The cover image folder inside the data folder.
const IMAGE_FOLDER: &str = "covers";
/// The in-app player's browser profile folder inside the data folder.
const PLAYER_PROFILE_FOLDER: &str = "player";

/// The folder inside the data folder that holds Soloist and its data.
const SOLOIST_FOLDER: &str = "soloist";
/// Something the listener asked for.
#[derive(Debug)]
pub enum Command {
    /// Log in with this client id, then sync.
    Connect(ClientId),
    /// Read the liked songs from Spotify again.
    Sync,
    /// Control playback.
    Player(PlayerCommand),
    /// Read the tracks of this playlist or album.
    Open(ContextId),
}

/// Where the library stands, for the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No login is stored.
    Disconnected,
    /// The browser is open and the engine waits for the login.
    WaitingForLogin,
    /// Liked songs are being read.
    Syncing {
        /// Tracks read so far.
        loaded: u32,
        /// Tracks Spotify says there are.
        total: u32,
    },
    /// The library matches Spotify as of the last sync.
    Ready,
    /// Signing in failed, with a message for the listener. No login is stored.
    SignInFailed(String),
    /// The last sync failed, with a message for the listener. The login stays.
    Failed(String),
}

/// Something the UI must show or do.
#[derive(Debug, Clone)]
pub enum Event {
    /// The liked songs, newest first. Replaces the list on screen.
    Library(Arc<[SavedTrack]>),
    /// The library's new status.
    Status(Status),
    /// Open this link in the listener's browser.
    OpenBrowser(String),
    /// What the listener's device is doing, `None` when no device is active.
    Playback {
        /// The device's state.
        playback: Option<Playback>,
        /// When Spotify answered, the anchor for the progress bar.
        observed_at: Instant,
    },
    /// A playback command failed, with a message for the listener.
    PlayerNotice(String),
    /// Soloist has no Spotify session: the listener must pick Blazify once
    /// in a Spotify app on this network.
    NeedsPairing,
    /// These covers are now on disk.
    ImagesReady(Vec<ImageKey>),
    /// The listener's playlists and saved albums. Replaces the list on screen.
    Collections(Arc<[Collection]>),
    /// The tracks of a playlist or album the listener opened.
    Tracks {
        /// The playlist or album.
        context: ContextId,
        /// Its tracks, in its own order.
        tracks: Arc<[SavedTrack]>,
    },
    /// The access token the in-app player asked for.
    LocalToken(AccessToken),
}

/// Says why the engine could not start.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// The library database could not be opened.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The cover folder could not be created.
    #[error("cannot create the cover folder {}: {source}", folder.display())]
    ImageFolder {
        /// The folder that was to be created.
        folder: PathBuf,
        /// What the file system reported.
        source: std::io::Error,
    },
    /// The keychain could not be read or written.
    #[error(transparent)]
    Keychain(#[from] WebError),
    /// A worker thread could not be started.
    #[error("an engine thread could not start: {0}")]
    Thread(std::io::Error),
}

/// Says why one unit of engine work failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WorkError {
    /// Spotify or the keychain failed.
    #[error(transparent)]
    Web(#[from] WebError),
    /// The library database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// No login is stored, or Spotify no longer accepts it.
    #[error("not connected to Spotify")]
    NotConnected,
    /// The UI is gone, so the thread stops.
    #[error("the window closed")]
    UiClosed,
}

/// The UI's handle to the engine.
#[derive(Debug)]
pub struct Engine {
    /// Where library commands go.
    library: mpsc::Sender<library::LibraryCommand>,
    /// Where player commands go.
    player: mpsc::Sender<PlayerCommand>,
    /// Where browse commands go.
    browse: mpsc::Sender<browse::BrowseCommand>,
    /// Where events come from.
    events: async_channel::Receiver<Event>,
    /// The folder the library, the covers and Soloist live in.
    data_folder: PathBuf,
    /// The folder covers are kept in.
    image_folder: PathBuf,
    /// The folder the in-app player keeps its browser profile in.
    player_profile_folder: PathBuf,
    /// Whether Soloist is the player, instead of the in-app player.
    plays_with_soloist: bool,
}

/// Returns the wall clock in Unix seconds, 0 for a clock set before 1970.
pub(crate) fn now_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Starts a named engine thread.
fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), EngineError> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(drop)
        .map_err(EngineError::Thread)
}

impl Engine {
    /// Opens the library inside `data_folder` and starts the engine threads.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be opened, the cover folder cannot be
    /// created, the keychain cannot be used or a thread cannot start.
    ///
    /// # Arguments
    ///
    /// * `data_folder` - where the library, the covers and Soloist live.
    /// * `new_soloist_api_key` - a Soloist API key to store before starting,
    ///   `None` to use the stored one.
    pub fn start(
        data_folder: &Path,
        new_soloist_api_key: Option<&SoloistApiKey>,
    ) -> Result<Self, EngineError> {
        if let Some(api_key) = new_soloist_api_key {
            credentials::save_soloist_api_key(api_key.expose())?;
        }
        let soloist = player::SoloistSetup::find(&data_folder.join(SOLOIST_FOLDER))?;
        let plays_with_soloist = soloist.is_some();
        let database = data_folder.join(DATABASE_FILE);
        let store = Store::open(&database)?;
        let browse_store = Store::open(&database)?;
        let image_folder = data_folder.join(IMAGE_FOLDER);
        std::fs::create_dir_all(&image_folder).map_err(|source| EngineError::ImageFolder {
            folder: image_folder.clone(),
            source,
        })?;
        let client = Client::new();
        if let Some(until) = store.blocked_until_unix_seconds()? {
            let remaining = until.saturating_sub(now_unix_seconds());
            if remaining > 0 {
                client.block_for(RetryAfter::new(Duration::from_secs(remaining)));
            }
        }
        let auth = Arc::new(auth::Auth::default());
        let (events, event_receiver) = async_channel::bounded(EVENT_QUEUE_LEN);
        let (library, library_commands) = mpsc::channel();
        let (player, player_commands) = mpsc::channel();
        let (images, wanted_images) = mpsc::channel();
        let (browse, browse_commands) = mpsc::channel();

        let image_worker =
            images::ImageWorker::new(image_folder.clone(), events.clone(), client.clone());
        spawn("blazify-images", move || image_worker.run(&wanted_images))?;
        let player_worker = player::PlayerWorker::new(
            Arc::clone(&auth),
            events.clone(),
            soloist,
            player.clone(),
            client.clone(),
            images.clone(),
        );
        spawn("blazify-player", move || {
            player_worker.run(&player_commands);
        })?;
        let browse_worker = browse::BrowseWorker::new(
            Arc::clone(&auth),
            events.clone(),
            images.clone(),
            client.clone(),
        );
        spawn("blazify-browse", move || {
            browse_worker.run(&browse_commands, browse_store);
        })?;
        let library_worker =
            library::LibraryWorker::new(store, auth, events, images, browse.clone(), client);
        spawn("blazify-library", move || {
            library_worker.run(&library_commands);
        })?;

        Ok(Self {
            library,
            player,
            browse,
            events: event_receiver,
            image_folder,
            player_profile_folder: data_folder.join(PLAYER_PROFILE_FOLDER),
            data_folder: data_folder.to_path_buf(),
            plays_with_soloist,
        })
    }

    /// Hands a command to the thread that owns it. A command sent after that
    /// thread stopped is dropped.
    pub fn send(&self, command: Command) {
        let delivered = match command {
            Command::Connect(client_id) => self
                .library
                .send(library::LibraryCommand::Connect(client_id))
                .is_ok(),
            Command::Sync => self.library.send(library::LibraryCommand::Sync).is_ok(),
            Command::Player(command) => self.player.send(command).is_ok(),
            Command::Open(context) => self
                .browse
                .send(browse::BrowseCommand::Open(context))
                .is_ok(),
        };
        if !delivered {
            eprintln!("blazify: the engine stopped, the command was dropped");
        }
    }

    /// Returns the stream of events for the UI bridge.
    pub fn events(&self) -> async_channel::Receiver<Event> {
        self.events.clone()
    }

    /// Returns the folder the in-app player keeps its browser profile in.
    pub fn player_profile_folder(&self) -> &Path {
        &self.player_profile_folder
    }

    /// Says whether Soloist is the player. When it is not, the UI runs the in-app player.
    pub fn plays_with_soloist(&self) -> bool {
        self.plays_with_soloist
    }

    /// Returns the folder the library, the covers and Soloist live in.
    pub fn data_folder(&self) -> &Path {
        &self.data_folder
    }

    /// Returns the folder covers are kept in.
    pub fn image_folder(&self) -> &Path {
        &self.image_folder
    }
}
