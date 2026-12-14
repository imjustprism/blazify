//! The library thread: logs the listener in and copies their liked songs
//! from Spotify into the store.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use blazify_model::{ClientId, ImageKey, SavedTrack};
use blazify_spotify_web::credentials::Credentials;
use blazify_spotify_web::{
    AccessToken, Client, Pkce, SavedPage, WebError, authorize_url, bind_callback_listener,
    wait_for_code,
};
use blazify_store::Store;

use crate::auth::Auth;
use crate::browse::BrowseCommand;
use crate::{Event, Status, WorkError};

/// Most liked songs kept and shown.
const MAX_SAVED_TRACKS: u32 = 100_000;
/// Tracks per page of the liked songs endpoint.
const PAGE_LEN: u32 = 50;
/// Times one page is asked again after Spotify says to slow down.
const MAX_RATE_LIMIT_RETRIES: u32 = 3;
/// Longest `Retry-After` a sync sleeps through before it gives up for now.
const MAX_RETRY_AFTER: Duration = Duration::from_mins(2);
/// How old the last sync may get before the library is read again, at
/// launch or while the app stays open.
const SYNC_INTERVAL: Duration = Duration::from_hours(24);
/// Shortest pause between two syncs the library starts on its own, so a
/// failing sync is not tried again at once.
const SYNC_RETRY: Duration = Duration::from_hours(1);

/// The kind of work a failure is reported for.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Signing in through the browser.
    SignIn,
    /// Reading the library.
    Sync,
}

/// How much of the liked songs a sync reads.
#[derive(Debug, Clone, Copy)]
enum SyncDepth {
    /// Read the first page, and the rest only when it shows a change.
    Quick,
    /// Read every page.
    Full,
}

/// Something the listener asked the library to do.
#[derive(Debug)]
pub(crate) enum LibraryCommand {
    /// Log in with this client id, then sync.
    Connect(ClientId),
    /// Read the liked songs from Spotify again.
    Sync,
}

/// The state of the library thread.
pub(crate) struct LibraryWorker {
    /// The library database.
    store: Store,
    /// The shared login.
    auth: Arc<Auth>,
    /// The Spotify client of this thread.
    client: Client,
    /// Where events for the UI go.
    events: async_channel::Sender<Event>,
    /// Where the covers the library needs are asked for.
    images: mpsc::Sender<Vec<ImageKey>>,
    /// Where the browse thread is told to read the playlists and albums again.
    browse: mpsc::Sender<BrowseCommand>,
    /// Whether a login is stored, so a sync can run without the listener.
    is_signed_in: bool,
    /// When the last sync started, `None` before the first.
    last_attempt: Option<Instant>,
}

/// Returns how long until the library is due for a sync, zero when it is due.
///
/// # Arguments
///
/// * `last_sync` - the Unix second the last sync completed, `None` before the first.
/// * `now` - the current Unix second.
fn time_to_next_sync(last_sync: Option<u64>, now: u64) -> Duration {
    last_sync.map_or(Duration::ZERO, |last| {
        SYNC_INTERVAL.saturating_sub(Duration::from_secs(now.saturating_sub(last)))
    })
}

/// Returns the covers of `tracks`, each once, in list order.
pub(crate) fn covers(tracks: &[SavedTrack]) -> Vec<ImageKey> {
    let mut seen = HashSet::new();
    tracks
        .iter()
        .filter_map(|track| track.image.as_ref())
        .filter(|key| seen.insert(*key))
        .cloned()
        .collect()
}

impl LibraryWorker {
    /// Returns a worker over `store` that reports to `events`.
    pub(crate) fn new(
        store: Store,
        auth: Arc<Auth>,
        events: async_channel::Sender<Event>,
        images: mpsc::Sender<Vec<ImageKey>>,
        browse: mpsc::Sender<BrowseCommand>,
        client: Client,
    ) -> Self {
        Self {
            store,
            auth,
            client,
            events,
            images,
            browse,
            is_signed_in: false,
            last_attempt: None,
        }
    }

    /// Sends an event to the UI.
    fn emit(&self, event: Event) -> Result<(), WorkError> {
        self.events
            .send_blocking(event)
            .map_err(|_| WorkError::UiClosed)
    }

    /// Sends the current liked songs to the UI and asks for their covers.
    fn emit_library(&self) -> Result<(), WorkError> {
        let tracks = self.store.saved_tracks(MAX_SAVED_TRACKS)?;
        if self.images.send(covers(&tracks)).is_err() {
            eprintln!("blazify: the cover thread stopped, covers will be missing");
        }
        self.emit(Event::Library(tracks.into()))
    }

    /// Reports a failed unit of work as a status, as a failed sign-in when
    /// `step` is [`Step::SignIn`].
    ///
    /// Returns `false` when the UI is gone and the thread must stop.
    fn report(&mut self, step: Step, result: Result<(), WorkError>) -> bool {
        if let Some(remaining) = self.client.blocked_for() {
            let until = crate::now_unix_seconds().saturating_add(remaining.as_secs());
            if let Err(error) = self.store.set_blocked_until_unix_seconds(until) {
                eprintln!("blazify: the request limit could not be stored: {error}");
            }
        }
        let status = match result {
            Ok(()) => return true,
            Err(WorkError::UiClosed) => return false,
            Err(WorkError::NotConnected | WorkError::Web(WebError::LoginExpired)) => {
                self.is_signed_in = false;
                Status::Disconnected
            }
            Err(error @ (WorkError::Web(_) | WorkError::Store(_))) => match step {
                Step::SignIn => Status::SignInFailed(error.to_string()),
                Step::Sync => Status::Failed(error.to_string()),
            },
        };
        self.emit(Event::Status(status)).is_ok()
    }

    /// Shows the stored library, then syncs when a login is stored and the
    /// last sync is older than [`SYNC_INTERVAL`].
    fn startup(&mut self) -> Result<(), WorkError> {
        self.emit_library()?;
        self.is_signed_in = self.auth.load()?;
        if !self.is_signed_in {
            return self.emit(Event::Status(Status::Disconnected));
        }
        if self.wait_before_sync()?.is_zero() {
            return self.sync(SyncDepth::Quick);
        }
        if self.store.collections()?.is_empty() {
            self.refresh_collections();
        }
        self.emit(Event::Status(Status::Ready))
    }

    /// Returns how long until the library syncs on its own.
    fn wait_before_sync(&self) -> Result<Duration, WorkError> {
        let due = time_to_next_sync(
            self.store.last_sync_unix_seconds()?,
            crate::now_unix_seconds(),
        );
        let retry = self
            .last_attempt
            .map_or(Duration::ZERO, |at| SYNC_RETRY.saturating_sub(at.elapsed()));
        Ok(due.max(retry))
    }

    /// Tells the browse thread to read the playlists and albums again.
    fn refresh_collections(&self) {
        if self.browse.send(BrowseCommand::Refresh).is_err() {
            eprintln!("blazify: the browse thread stopped, playlists will be missing");
        }
    }

    /// Records that a sync completed and tells the UI.
    fn finish_sync(&mut self) -> Result<(), WorkError> {
        self.store
            .set_last_sync_unix_seconds(crate::now_unix_seconds())?;
        self.emit(Event::Status(Status::Ready))
    }

    /// Logs in through the browser with `client_id` and stores the login.
    fn connect(&mut self, client_id: ClientId) -> Result<(), WorkError> {
        let pkce = Pkce::generate()?;
        let listener = bind_callback_listener()?;
        self.emit(Event::Status(Status::WaitingForLogin))?;
        self.emit(Event::OpenBrowser(authorize_url(&client_id, &pkce)))?;
        let code = wait_for_code(&listener, &pkce)?;
        let tokens = self.client.exchange_code(&client_id, &code, &pkce)?;
        let Some(refresh_token) = tokens.refresh else {
            return Err(WebError::LoginExpired.into());
        };
        self.auth.connect(
            Credentials {
                client_id,
                refresh_token,
            },
            tokens.access,
        )?;
        Ok(())
    }

    /// Says whether the first page of the liked songs shows the same list the
    /// store holds: the same total, and the same newest tracks. Liked songs
    /// come newest first, so a like changes the first page, and an unlike
    /// changes the total.
    fn is_unchanged(&self, first: &SavedPage) -> Result<bool, WorkError> {
        if self.store.saved_total()? != Some(first.total) {
            return Ok(false);
        }
        let limit = u32::try_from(first.tracks.len()).unwrap_or(u32::MAX);
        let stored = self.store.saved_tracks(limit)?;
        let key = |track: &'_ SavedTrack| (track.id.as_str().to_owned(), track.added_at.clone());
        let stored: HashSet<_> = stored.iter().map(key).collect();
        Ok(stored.len() == first.tracks.len()
            && first
                .tracks
                .iter()
                .all(|track| stored.contains(&key(track))))
    }

    /// Copies the liked songs from Spotify into the store.
    fn sync(&mut self, depth: SyncDepth) -> Result<(), WorkError> {
        self.last_attempt = Some(Instant::now());
        let access = self.auth.access(&self.client)?;
        self.refresh_collections();
        let mut page = self.saved_page(&access, 0)?;
        let unchanged = match depth {
            SyncDepth::Quick => self.is_unchanged(&page)?,
            SyncDepth::Full => false,
        };
        if unchanged {
            return self.finish_sync();
        }
        let had_library = self.store.saved_total()?.is_some();
        self.store.set_saved_total(None)?;
        let generation = self.store.next_generation()?;
        let total = page.total;
        let mut offset = 0_u32;
        loop {
            self.store.upsert_saved(&page.tracks, generation)?;
            if offset == 0 && !had_library {
                self.emit_library()?;
            }
            offset = offset.saturating_add(PAGE_LEN);
            self.emit(Event::Status(Status::Syncing {
                loaded: offset.min(total),
                total,
            }))?;
            if !page.has_next || offset >= MAX_SAVED_TRACKS {
                break;
            }
            page = self.saved_page(&access, offset)?;
        }
        self.store.prune_saved(generation)?;
        self.store.set_saved_total(Some(total))?;
        self.emit_library()?;
        self.finish_sync()
    }

    /// Reads one page, waiting and asking again when Spotify says to slow down.
    fn saved_page(&self, access: &AccessToken, offset: u32) -> Result<SavedPage, WebError> {
        let mut retries = 0_u32;
        loop {
            match self.client.saved_tracks(access, offset) {
                Err(WebError::RateLimited { retry_after })
                    if retries < MAX_RATE_LIMIT_RETRIES
                        && retry_after.duration() <= MAX_RETRY_AFTER =>
                {
                    retries += 1;
                    thread::sleep(retry_after.duration());
                }
                result => return result,
            }
        }
    }

    /// Signs in with `client_id`, then reads the whole library.
    ///
    /// Returns `false` when the UI is gone and the thread must stop.
    fn sign_in_and_sync(&mut self, client_id: ClientId) -> bool {
        match self.connect(client_id) {
            Ok(()) => {
                self.is_signed_in = true;
                let synced = self.sync(SyncDepth::Full);
                self.report(Step::Sync, synced)
            }
            failed @ Err(_) => self.report(Step::SignIn, failed),
        }
    }

    /// Waits for the next command, syncing on its own whenever the library
    /// falls due while signed in.
    ///
    /// Returns `None` when the engine or the UI is gone.
    fn next_command(
        &mut self,
        commands: &mpsc::Receiver<LibraryCommand>,
    ) -> Option<LibraryCommand> {
        loop {
            if !self.is_signed_in {
                return commands.recv().ok();
            }
            let wait = match self.wait_before_sync() {
                Ok(wait) => wait,
                Err(error) => {
                    if !self.report(Step::Sync, Err(error)) {
                        return None;
                    }
                    SYNC_RETRY
                }
            };
            match commands.recv_timeout(wait) {
                Ok(command) => return Some(command),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let synced = self.sync(SyncDepth::Quick);
                    if !self.report(Step::Sync, synced) {
                        return None;
                    }
                }
            }
        }
    }

    /// Runs until the UI closes.
    pub(crate) fn run(mut self, commands: &mpsc::Receiver<LibraryCommand>) {
        let started = self.startup();
        if !self.report(Step::Sync, started) {
            return;
        }
        while let Some(first) = self.next_command(commands) {
            let mut batch: Vec<_> = std::iter::once(first).chain(commands.try_iter()).collect();
            batch.dedup_by(|later, earlier| {
                matches!(
                    (later, earlier),
                    (LibraryCommand::Sync, LibraryCommand::Sync)
                )
            });
            for command in batch {
                let ran = match command {
                    LibraryCommand::Sync => {
                        let synced = self.sync(SyncDepth::Quick);
                        self.report(Step::Sync, synced)
                    }
                    LibraryCommand::Connect(client_id) => self.sign_in_and_sync(client_id),
                };
                if !ran {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sync_falls_due_a_day_after_the_last_one() {
        let last = 1_797_200_000;
        assert_eq!(time_to_next_sync(None, last), Duration::ZERO);
        assert_eq!(
            time_to_next_sync(Some(last), last),
            Duration::from_hours(24)
        );
        assert_eq!(
            time_to_next_sync(Some(last), last + 3_600),
            Duration::from_hours(23)
        );
        assert_eq!(time_to_next_sync(Some(last), last + 86_400), Duration::ZERO);
        assert_eq!(
            time_to_next_sync(Some(last), last + 900_000),
            Duration::ZERO
        );
        assert_eq!(
            time_to_next_sync(Some(last + 60), last),
            Duration::from_hours(24),
            "a clock set back counts as a sync just now"
        );
    }
}
