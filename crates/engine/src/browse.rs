//! The browse thread: reads the listener's playlists and saved albums, and
//! the tracks of the one the listener opens.

use std::sync::Arc;
use std::sync::mpsc;
use std::thread::{self, ScopedJoinHandle};

use blazify_model::{Collection, CollectionId, ContextId, ImageKey, SavedTrack, SnapshotId};
use blazify_spotify_web::{AccessToken, Client, CollectionPage, WebError};
use blazify_store::Store;

use crate::auth::Auth;
use crate::library::covers;
use crate::{Event, WorkError};

/// Items per page of every paged endpoint.
const PAGE_LEN: u32 = 50;
/// Most pages read of the playlists and of the saved albums, 1,000 of each.
const MAX_COLLECTION_PAGES: u32 = 20;
/// Most pages read of one playlist or album, 10,000 tracks.
const MAX_TRACK_PAGES: u32 = 200;
/// Track pages read at the same time.
const PARALLEL_PAGES: usize = 4;
/// Opened collections kept in memory, so going back to one is instant.
const MAX_OPENED: usize = 8;

/// Something the listener asked the browse thread to do.
#[derive(Debug)]
pub(crate) enum BrowseCommand {
    /// Read the playlists and saved albums again.
    Refresh,
    /// Read the tracks of this playlist or album.
    Open(ContextId),
}

/// How opening a list ended.
#[derive(Debug)]
enum Opening {
    /// The tracks were sent to the UI.
    Done,
    /// Other commands came in first. They are to be done in place of the rest of the list.
    Interrupted(Vec<BrowseCommand>),
}

/// Reads one page of collections.
type CollectionReader = fn(&Client, &AccessToken, u32) -> Result<CollectionPage, WebError>;

/// Waits for a scoped thread and hands on its result, or its panic.
fn join<T>(handle: ScopedJoinHandle<'_, T>) -> T {
    handle
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Says whether stored tracks of `context`, read at the playlist version
/// `stored`, are still the list's tracks now that it is at `current`. An
/// album's tracks do not change. A playlist without a known version is
/// read again.
fn is_current(
    context: &ContextId,
    stored: Option<&SnapshotId>,
    current: Option<&SnapshotId>,
) -> bool {
    match context {
        ContextId::Album(_) => true,
        ContextId::Playlist(_) => stored.is_some() && stored == current,
    }
}

/// The state of the browse thread.
pub(crate) struct BrowseWorker {
    /// The shared login.
    auth: Arc<Auth>,
    /// The Spotify client of this thread.
    client: Client,
    /// Where events for the UI go.
    events: async_channel::Sender<Event>,
    /// Where the covers the lists need are asked for.
    images: mpsc::Sender<Vec<ImageKey>>,
    /// The playlists and saved albums, as last read.
    collections: Vec<Collection>,
    /// The tracks of the collections opened last, oldest first.
    opened: Vec<(ContextId, Arc<[SavedTrack]>)>,
}

impl BrowseWorker {
    /// Returns a worker that reports to `events`.
    pub(crate) fn new(
        auth: Arc<Auth>,
        events: async_channel::Sender<Event>,
        images: mpsc::Sender<Vec<ImageKey>>,
        client: Client,
    ) -> Self {
        Self {
            auth,
            client,
            events,
            images,
            collections: Vec::new(),
            opened: Vec::new(),
        }
    }

    /// Sends an event to the UI.
    fn emit(&self, event: Event) -> Result<(), WorkError> {
        self.events
            .send_blocking(event)
            .map_err(|_| WorkError::UiClosed)
    }

    /// Asks the cover thread for `keys`.
    fn want_covers(&self, keys: Vec<ImageKey>) {
        if self.images.send(keys).is_err() {
            eprintln!("blazify: the cover thread stopped, covers will be missing");
        }
    }

    /// Reads every page of one kind of collection.
    fn read_collections(
        &self,
        read: CollectionReader,
        access: &AccessToken,
    ) -> Result<Vec<Collection>, WebError> {
        let mut collections = Vec::new();
        for page_index in 0..MAX_COLLECTION_PAGES {
            let page = read(&self.client, access, page_index.saturating_mul(PAGE_LEN))?;
            collections.extend(page.collections);
            if !page.has_next {
                break;
            }
        }
        Ok(collections)
    }

    /// Reads the playlists and the saved albums, both at once, and sends them to the UI.
    fn refresh(&mut self, store: &mut Store) -> Result<(), WorkError> {
        let access = self.auth.access(&self.client)?;
        let (playlists, albums) = thread::scope(|scope| {
            let playlists = scope.spawn(|| self.read_collections(Client::playlists, &access));
            let albums = self.read_collections(Client::saved_albums, &access);
            (join(playlists), albums)
        });
        let mut collections = playlists?;
        collections.extend(albums?);
        store.replace_collections(&collections)?;
        self.opened.clear();
        self.show_collections(collections)
    }

    /// Shows the playlists and saved albums kept from the last run, so the
    /// sidebar is full before Spotify answers, or while it refuses requests.
    fn show_stored(&mut self, store: &Store) -> Result<(), WorkError> {
        let stored = store.collections()?;
        if stored.is_empty() {
            return Ok(());
        }
        self.show_collections(stored)
    }

    /// Keeps `collections`, asks for their covers and sends them to the UI.
    fn show_collections(&mut self, collections: Vec<Collection>) -> Result<(), WorkError> {
        self.want_covers(
            collections
                .iter()
                .filter_map(|collection| collection.image.clone())
                .collect(),
        );
        self.collections = collections;
        self.emit(Event::Collections(self.collections.as_slice().into()))
    }

    /// Sends the tracks read so far of `context` to the UI.
    fn emit_tracks(
        &self,
        context: &ContextId,
        tracks: &Arc<[SavedTrack]>,
    ) -> Result<(), WorkError> {
        self.want_covers(covers(tracks));
        self.emit(Event::Tracks {
            context: context.clone(),
            tracks: Arc::clone(tracks),
        })
    }

    /// Reads the track pages of `context` at `offsets`, all at once, in order.
    fn read_pages(
        &self,
        access: &AccessToken,
        context: &ContextId,
        offsets: &[u32],
    ) -> Result<Vec<SavedTrack>, WebError> {
        let pages = thread::scope(|scope| {
            let handles: Vec<_> = offsets
                .iter()
                .map(|&offset| {
                    scope.spawn(move || self.client.context_tracks(access, context, offset))
                })
                .collect();
            handles.into_iter().map(join).collect::<Result<Vec<_>, _>>()
        })?;
        Ok(pages.into_iter().flat_map(|page| page.tracks).collect())
    }

    /// Returns the current version of the playlist `context`, `None` for an
    /// album or a playlist not in the library.
    fn snapshot_of(&self, context: &ContextId) -> Option<SnapshotId> {
        let id = CollectionId::Context(context.clone());
        self.collections
            .iter()
            .find(|collection| collection.id == id)?
            .snapshot
            .clone()
    }

    /// Keeps the tracks of `context` in memory, dropping the oldest list
    /// past [`MAX_OPENED`].
    fn remember(&mut self, context: &ContextId, tracks: &Arc<[SavedTrack]>) {
        if self.opened.len() >= MAX_OPENED {
            self.opened.remove(0);
        }
        self.opened.push((context.clone(), Arc::clone(tracks)));
    }

    /// Sends the tracks of `context` to the UI. Stored tracks show at once,
    /// and Spotify is asked only when the playlist changed since they were
    /// read. From Spotify the first page shows as soon as it is there and the
    /// rest a few pages at a time. Stops between pages when another command
    /// waits, so a click on the next list is not stuck behind a long one.
    fn open(
        &mut self,
        context: &ContextId,
        commands: &mpsc::Receiver<BrowseCommand>,
        store: &mut Store,
    ) -> Result<Opening, WorkError> {
        if let Some((_, tracks)) = self.opened.iter().find(|(opened, _)| opened == context) {
            self.emit_tracks(context, tracks)?;
            return Ok(Opening::Done);
        }
        let snapshot = self.snapshot_of(context);
        let stored = store.context_tracks(context)?;
        if let Some(stored) = &stored {
            let tracks: Arc<[SavedTrack]> = stored.tracks.as_slice().into();
            self.emit_tracks(context, &tracks)?;
            if is_current(context, stored.snapshot.as_ref(), snapshot.as_ref()) {
                self.remember(context, &tracks);
                return Ok(Opening::Done);
            }
        }
        let access = self.auth.access(&self.client)?;
        let first = self.client.context_tracks(&access, context, 0)?;
        let mut tracks = first.tracks;
        if first.has_next {
            if stored.is_none() {
                self.emit_tracks(context, &self.with_album(context, tracks.clone()))?;
            }
            let offsets: Vec<u32> = (1..MAX_TRACK_PAGES)
                .map(|page_index| page_index.saturating_mul(PAGE_LEN))
                .take_while(|offset| *offset < first.total)
                .collect();
            for chunk in offsets.chunks(PARALLEL_PAGES) {
                let mut newer: Vec<BrowseCommand> = commands.try_iter().collect();
                if !newer.is_empty() {
                    if !newer
                        .iter()
                        .any(|command| matches!(command, BrowseCommand::Open(_)))
                    {
                        newer.push(BrowseCommand::Open(context.clone()));
                    }
                    return Ok(Opening::Interrupted(newer));
                }
                tracks.extend(self.read_pages(&access, context, chunk)?);
            }
        }
        let tracks = self.with_album(context, tracks);
        store.replace_context_tracks(context, snapshot.as_ref(), &tracks)?;
        self.remember(context, &tracks);
        self.emit_tracks(context, &tracks)?;
        Ok(Opening::Done)
    }

    /// Gives the tracks of an album the album's title and cover, which
    /// Spotify leaves out of them. Playlist tracks pass unchanged.
    fn with_album(&self, context: &ContextId, mut tracks: Vec<SavedTrack>) -> Arc<[SavedTrack]> {
        let album = match context {
            ContextId::Album(_) => {
                let id = CollectionId::Context(context.clone());
                self.collections
                    .iter()
                    .find(|collection| collection.id == id)
            }
            ContextId::Playlist(_) => None,
        };
        if let Some(album) = album {
            for track in &mut tracks {
                track.album.clone_from(&album.name);
                track.image.clone_from(&album.image);
            }
        }
        tracks.into()
    }

    /// Reports a failed unit of work to the listener.
    ///
    /// Returns `false` when the UI is gone and the thread must stop.
    fn report(&self, result: Result<(), WorkError>) -> bool {
        match result {
            Ok(()) | Err(WorkError::NotConnected) => true,
            Err(WorkError::UiClosed) => false,
            Err(error @ (WorkError::Web(_) | WorkError::Store(_))) => {
                self.emit(Event::PlayerNotice(error.to_string())).is_ok()
            }
        }
    }

    /// Runs until the engine or the UI is gone. Of several waiting commands
    /// only the last open is done, so fast clicks do not queue up.
    /// `store` is this thread's connection to the library database, where
    /// the playlists, saved albums and their tracks are kept between runs.
    pub(crate) fn run(mut self, commands: &mpsc::Receiver<BrowseCommand>, mut store: Store) {
        let shown = self.show_stored(&store);
        if !self.report(shown) {
            return;
        }
        let mut interrupted = Vec::new();
        loop {
            if interrupted.is_empty() {
                let Ok(first) = commands.recv() else {
                    return;
                };
                interrupted.push(first);
            }
            let mut refresh = false;
            let mut open = None;
            for command in std::mem::take(&mut interrupted)
                .into_iter()
                .chain(commands.try_iter())
            {
                match command {
                    BrowseCommand::Refresh => refresh = true,
                    BrowseCommand::Open(context) => open = Some(context),
                }
            }
            if refresh {
                let refreshed = self.refresh(&mut store);
                if !self.report(refreshed) {
                    return;
                }
            }
            if let Some(context) = open {
                match self.open(&context, commands, &mut store) {
                    Ok(Opening::Interrupted(newer)) => interrupted = newer,
                    opened => {
                        if !self.report(opened.map(drop)) {
                            return;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use blazify_model::{AlbumId, PlaylistId};

    use super::*;

    #[test]
    fn stored_tracks_are_current_only_for_an_album_or_an_unchanged_playlist() {
        let playlist = ContextId::Playlist(PlaylistId::parse("ppp").unwrap());
        let album = ContextId::Album(AlbumId::parse("aaa").unwrap());
        let old = SnapshotId::parse("old").unwrap();
        let new = SnapshotId::parse("new").unwrap();
        assert!(is_current(&album, None, None));
        assert!(is_current(&playlist, Some(&old), Some(&old)));
        assert!(!is_current(&playlist, Some(&old), Some(&new)));
        assert!(!is_current(&playlist, Some(&old), None));
        assert!(!is_current(&playlist, None, Some(&new)));
        assert!(!is_current(&playlist, None, None));
    }
}
