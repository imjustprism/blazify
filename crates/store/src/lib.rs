//! The local `SQLite` database: the one place the listener's library is kept
//! and the only thing a view reads.

use std::path::Path;

use blazify_model::{
    AlbumId, Collection, CollectionId, ContextId, DurationMs, IdError, ImageKey, PlaylistId,
    SavedTrack, SnapshotId, TrackId,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

/// The schema version this build reads and writes.
const SCHEMA_VERSION: i64 = 4;
/// The last schema whose liked songs this build keeps: only the playlist
/// and album tables changed since.
const LIKED_SONGS_SCHEMA_VERSION: i64 = 3;
/// Drops the playlist and album tables, which the next sync fills again.
const DROP_BROWSE_TABLES: &str = "
DROP TABLE IF EXISTS collection;
DROP TABLE IF EXISTS context_track;
DROP TABLE IF EXISTS context_version;
";
/// Drops every table of an older schema. The database is a copy of what
/// Spotify holds, so the next sync fills it again.
const DROP_OLD_SCHEMA: &str = "
DROP TABLE IF EXISTS saved;
DROP TABLE IF EXISTS track;
DROP TABLE IF EXISTS meta;
";
/// The `collection.kind` of a playlist.
const PLAYLIST_KIND: &str = "playlist";
/// The `collection.kind` of a saved album.
const ALBUM_KIND: &str = "album";
/// The `meta` key of the liked songs total of the last complete sync.
const SAVED_TOTAL_KEY: &str = "saved_total";
/// The `meta` key of the Unix second until which Spotify refuses requests.
const BLOCKED_UNTIL_KEY: &str = "web_api_blocked_until_unix_seconds";
/// The `meta` key of the Unix second the last sync completed.
const LAST_SYNC_KEY: &str = "last_sync_unix_seconds";
/// The tables and indexes of [`SCHEMA_VERSION`].
const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS track (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    artists     TEXT NOT NULL,
    album       TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    image_key   TEXT
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS saved (
    track_id   TEXT PRIMARY KEY REFERENCES track(id),
    added_at   TEXT NOT NULL,
    generation INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS saved_by_added_at ON saved(added_at DESC);
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS collection (
    position    INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL,
    id          TEXT NOT NULL,
    name        TEXT NOT NULL,
    detail      TEXT NOT NULL,
    image_key   TEXT,
    track_count INTEGER NOT NULL,
    snapshot    TEXT
);
CREATE TABLE IF NOT EXISTS context_track (
    kind        TEXT NOT NULL,
    context_id  TEXT NOT NULL,
    position    INTEGER NOT NULL,
    id          TEXT NOT NULL,
    name        TEXT NOT NULL,
    artists     TEXT NOT NULL,
    album       TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    added_at    TEXT,
    image_key   TEXT,
    PRIMARY KEY (kind, context_id, position)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS context_version (
    kind       TEXT NOT NULL,
    context_id TEXT NOT NULL,
    snapshot   TEXT,
    PRIMARY KEY (kind, context_id)
) WITHOUT ROWID;
";

/// Says why a store operation failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// `SQLite` refused the statement or could not reach the file.
    #[error("the library database failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A row holds a track id that is not a valid id.
    #[error("the library database holds a bad track id {text:?}: {source}")]
    BadTrackId {
        /// The id text read from the row.
        text: String,
        /// Why the text is not an id.
        source: IdError,
    },
    /// A row holds a duration outside 0 to `u32::MAX` milliseconds.
    #[error("the library database holds a bad duration {0} ms")]
    BadDuration(i64),
    /// A collection row holds a kind other than a playlist or an album.
    #[error("the library database holds a collection of unknown kind {0:?}")]
    BadCollectionKind(String),
    /// A collection row holds an id that is not a valid id.
    #[error("the library database holds a bad collection id {text:?}: {source}")]
    BadCollectionId {
        /// The id text read from the row.
        text: String,
        /// Why the text is not an id.
        source: IdError,
    },
    /// A row holds a playlist snapshot id that is not a valid id.
    #[error("the library database holds a bad snapshot id {text:?}: {source}")]
    BadSnapshotId {
        /// The id text read from the row.
        text: String,
        /// Why the text is not an id.
        source: IdError,
    },
    /// A collection row holds a track count outside 0 to `u32::MAX`.
    #[error("the library database holds a bad track count {0}")]
    BadTrackCount(i64),
}

/// One sync pass over the liked songs. Rows a pass did not touch are pruned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generation(i64);

/// The tracks of one playlist or album as last stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTracks {
    /// The playlist version the tracks were read at, `None` for an album.
    pub snapshot: Option<SnapshotId>,
    /// The tracks, in the list's own order.
    pub tracks: Vec<SavedTrack>,
}

/// Returns the `kind` and id columns that name `context`.
fn context_key(context: &ContextId) -> (&'static str, &str) {
    match context {
        ContextId::Playlist(id) => (PLAYLIST_KIND, id.as_str()),
        ContextId::Album(id) => (ALBUM_KIND, id.as_str()),
    }
}

/// Returns the playlist or album named by the `kind` and id columns.
fn parse_context(kind: String, id_text: String) -> Result<ContextId, StoreError> {
    match kind.as_str() {
        PLAYLIST_KIND => PlaylistId::parse(&id_text).map(ContextId::Playlist),
        ALBUM_KIND => AlbumId::parse(&id_text).map(ContextId::Album),
        _ => return Err(StoreError::BadCollectionKind(kind)),
    }
    .map_err(|source| StoreError::BadCollectionId {
        text: id_text,
        source,
    })
}

/// Returns the snapshot id of a nullable column holding `text`.
fn parse_snapshot(text: Option<String>) -> Result<Option<SnapshotId>, StoreError> {
    text.map(|text| {
        SnapshotId::parse(&text).map_err(|source| StoreError::BadSnapshotId { text, source })
    })
    .transpose()
}

/// Reads a track from a row whose first seven columns are its id, name,
/// artists, album, duration in milliseconds, added time and cover key.
fn track_from_row(row: &Row<'_>) -> Result<SavedTrack, StoreError> {
    let id_text: String = row.get(0)?;
    let duration_ms: i64 = row.get(4)?;
    let id = TrackId::parse(&id_text).map_err(|source| StoreError::BadTrackId {
        text: id_text,
        source,
    })?;
    let duration = u32::try_from(duration_ms)
        .map(DurationMs::new)
        .map_err(|_| StoreError::BadDuration(duration_ms))?;
    Ok(SavedTrack {
        id,
        name: row.get(1)?,
        artists: row.get(2)?,
        album: row.get(3)?,
        duration,
        added_at: row.get(5)?,
        image: row
            .get::<_, Option<String>>(6)?
            .and_then(|key| ImageKey::parse(&key).ok()),
    })
}

/// The open library database.
#[derive(Debug)]
pub struct Store {
    /// The one connection, used by the engine thread only.
    connection: Connection,
}

impl Store {
    /// Opens the database file at `path`, creating it and its tables when missing.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be opened or the schema cannot be applied.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::with_connection(Connection::open(path)?)
    }

    /// Opens an empty database that lives in memory.
    ///
    /// # Errors
    ///
    /// Fails when the schema cannot be applied.
    pub fn in_memory() -> Result<Self, StoreError> {
        Self::with_connection(Connection::open_in_memory()?)
    }

    /// Applies the schema to `connection` and wraps it.
    fn with_connection(connection: Connection) -> Result<Self, StoreError> {
        let stored_version: i64 =
            connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if stored_version == LIKED_SONGS_SCHEMA_VERSION {
            connection.execute_batch(DROP_BROWSE_TABLES)?;
        } else if stored_version != SCHEMA_VERSION {
            connection.execute_batch(DROP_OLD_SCHEMA)?;
            connection.execute_batch(DROP_BROWSE_TABLES)?;
        }
        connection.execute_batch(SCHEMA)?;
        if stored_version != SCHEMA_VERSION {
            connection.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(Self { connection })
    }

    /// Returns the generation for a new sync pass, one past the newest stored.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn next_generation(&self) -> Result<Generation, StoreError> {
        let newest: i64 = self.connection.query_row(
            "SELECT COALESCE(MAX(generation), 0) FROM saved",
            [],
            |row| row.get(0),
        )?;
        Ok(Generation(newest.saturating_add(1)))
    }

    /// Writes `tracks` as liked songs seen in `generation`, in one transaction.
    ///
    /// # Errors
    ///
    /// Fails when a statement fails. Nothing is written in that case.
    pub fn upsert_saved(
        &mut self,
        tracks: &[SavedTrack],
        generation: Generation,
    ) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        {
            let mut upsert_track = transaction.prepare_cached(
                "INSERT INTO track (id, name, artists, album, duration_ms, image_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, artists = excluded.artists,
                     album = excluded.album, duration_ms = excluded.duration_ms,
                     image_key = excluded.image_key",
            )?;
            let mut upsert_saved = transaction.prepare_cached(
                "INSERT INTO saved (track_id, added_at, generation) VALUES (?1, ?2, ?3)
                 ON CONFLICT(track_id) DO UPDATE SET added_at = excluded.added_at,
                     generation = excluded.generation",
            )?;
            for track in tracks {
                upsert_track.execute(params![
                    track.id.as_str(),
                    track.name,
                    track.artists,
                    track.album,
                    i64::from(track.duration.as_ms()),
                    track.image.as_ref().map(ImageKey::as_str),
                ])?;
                upsert_saved.execute(params![track.id.as_str(), track.added_at, generation.0])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Removes liked songs that the pass `generation` did not see.
    ///
    /// # Errors
    ///
    /// Fails when the statement fails.
    pub fn prune_saved(&mut self, generation: Generation) -> Result<(), StoreError> {
        self.connection.execute(
            "DELETE FROM saved WHERE generation <> ?1",
            params![generation.0],
        )?;
        Ok(())
    }

    /// Returns the `meta` value of `key`, `None` when it is not stored.
    fn meta(&self, key: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Stores `value` as the `meta` value of `key`.
    fn set_meta(&mut self, key: &str, value: i64) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Stores the Unix second `seconds` as the `meta` value of `key`.
    fn set_unix_seconds(&mut self, key: &str, seconds: u64) -> Result<(), StoreError> {
        self.set_meta(key, i64::try_from(seconds).unwrap_or(i64::MAX))
    }

    /// Returns the Unix second stored under `key`, `None` when there is none.
    fn unix_seconds(&self, key: &str) -> Result<Option<u64>, StoreError> {
        Ok(self
            .meta(key)?
            .and_then(|seconds| u64::try_from(seconds).ok()))
    }

    /// Returns how many liked songs Spotify reported at the end of the last
    /// complete sync, `None` when no sync has completed since the last change.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn saved_total(&self) -> Result<Option<u32>, StoreError> {
        Ok(self
            .meta(SAVED_TOTAL_KEY)?
            .and_then(|total| u32::try_from(total).ok()))
    }

    /// Records the total of a sync that just completed, or forgets it with
    /// `None` when a sync starts to change the liked songs.
    ///
    /// # Errors
    ///
    /// Fails when the statement fails.
    pub fn set_saved_total(&mut self, total: Option<u32>) -> Result<(), StoreError> {
        if let Some(total) = total {
            return self.set_meta(SAVED_TOTAL_KEY, i64::from(total));
        }
        self.connection
            .execute("DELETE FROM meta WHERE key = ?1", params![SAVED_TOTAL_KEY])?;
        Ok(())
    }

    /// Returns the Unix second until which Spotify refuses requests, `None`
    /// when no such moment is stored.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn blocked_until_unix_seconds(&self) -> Result<Option<u64>, StoreError> {
        self.unix_seconds(BLOCKED_UNTIL_KEY)
    }

    /// Stores the Unix second until which Spotify refuses requests.
    ///
    /// # Errors
    ///
    /// Fails when the statement fails.
    pub fn set_blocked_until_unix_seconds(&mut self, until: u64) -> Result<(), StoreError> {
        self.set_unix_seconds(BLOCKED_UNTIL_KEY, until)
    }

    /// Returns the Unix second the last sync completed, `None` before the first.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn last_sync_unix_seconds(&self) -> Result<Option<u64>, StoreError> {
        self.unix_seconds(LAST_SYNC_KEY)
    }

    /// Stores the Unix second a sync completed.
    ///
    /// # Errors
    ///
    /// Fails when the statement fails.
    pub fn set_last_sync_unix_seconds(&mut self, at: u64) -> Result<(), StoreError> {
        self.set_unix_seconds(LAST_SYNC_KEY, at)
    }

    /// Returns up to `limit` liked songs, newest first.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or a row does not parse.
    pub fn saved_tracks(&self, limit: u32) -> Result<Vec<SavedTrack>, StoreError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT track.id, track.name, track.artists, track.album, track.duration_ms,
                    saved.added_at, track.image_key
             FROM saved JOIN track ON track.id = saved.track_id
             ORDER BY saved.added_at DESC, saved.track_id
             LIMIT ?1",
        )?;
        let mut rows = statement.query(params![limit])?;
        let mut tracks = Vec::new();
        while let Some(row) = rows.next()? {
            tracks.push(track_from_row(row)?);
        }
        Ok(tracks)
    }

    /// Replaces the stored playlists and saved albums with `collections`,
    /// in their order, in one transaction, and drops the stored tracks of
    /// those no longer among them. The liked songs entry is not a stored
    /// collection and is skipped.
    ///
    /// # Errors
    ///
    /// Fails when a statement fails. Nothing is written in that case.
    pub fn replace_collections(&mut self, collections: &[Collection]) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM collection", [])?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO collection (kind, id, name, detail, image_key, track_count, snapshot)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for collection in collections {
                let (kind, id) = match &collection.id {
                    CollectionId::Liked => continue,
                    CollectionId::Context(context) => context_key(context),
                };
                insert.execute(params![
                    kind,
                    id,
                    collection.name,
                    collection.detail,
                    collection.image.as_ref().map(ImageKey::as_str),
                    collection.track_count,
                    collection.snapshot.as_ref().map(SnapshotId::as_str),
                ])?;
            }
        }
        transaction.execute_batch(
            "DELETE FROM context_track
             WHERE (kind, context_id) NOT IN (SELECT kind, id FROM collection);
             DELETE FROM context_version
             WHERE (kind, context_id) NOT IN (SELECT kind, id FROM collection);",
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Returns the stored playlists and saved albums, in the order they were stored.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or a row does not parse.
    pub fn collections(&self) -> Result<Vec<Collection>, StoreError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT kind, id, name, detail, image_key, track_count, snapshot
             FROM collection ORDER BY position",
        )?;
        let mut rows = statement.query([])?;
        let mut collections = Vec::new();
        while let Some(row) = rows.next()? {
            let context = parse_context(row.get(0)?, row.get(1)?)?;
            let track_count: i64 = row.get(5)?;
            collections.push(Collection {
                id: CollectionId::Context(context),
                name: row.get(2)?,
                detail: row.get(3)?,
                image: row
                    .get::<_, Option<String>>(4)?
                    .and_then(|key| ImageKey::parse(&key).ok()),
                track_count: u32::try_from(track_count)
                    .map_err(|_| StoreError::BadTrackCount(track_count))?,
                snapshot: parse_snapshot(row.get(6)?)?,
            });
        }
        Ok(collections)
    }

    /// Replaces the stored tracks of `context` with `tracks`, read at the
    /// playlist version `snapshot`, in one transaction.
    ///
    /// # Errors
    ///
    /// Fails when a statement fails. Nothing is written in that case.
    pub fn replace_context_tracks(
        &mut self,
        context: &ContextId,
        snapshot: Option<&SnapshotId>,
        tracks: &[SavedTrack],
    ) -> Result<(), StoreError> {
        let (kind, context_id) = context_key(context);
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "DELETE FROM context_track WHERE kind = ?1 AND context_id = ?2",
            params![kind, context_id],
        )?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO context_track (kind, context_id, position, id, name, artists,
                     album, duration_ms, added_at, image_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for (position, track) in (0_i64..).zip(tracks) {
                insert.execute(params![
                    kind,
                    context_id,
                    position,
                    track.id.as_str(),
                    track.name,
                    track.artists,
                    track.album,
                    i64::from(track.duration.as_ms()),
                    track.added_at,
                    track.image.as_ref().map(ImageKey::as_str),
                ])?;
            }
        }
        transaction.execute(
            "INSERT INTO context_version (kind, context_id, snapshot) VALUES (?1, ?2, ?3)
             ON CONFLICT(kind, context_id) DO UPDATE SET snapshot = excluded.snapshot",
            params![kind, context_id, snapshot.map(SnapshotId::as_str)],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Returns the stored tracks of `context`, `None` when they were never stored.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or a row does not parse.
    pub fn context_tracks(&self, context: &ContextId) -> Result<Option<StoredTracks>, StoreError> {
        let (kind, context_id) = context_key(context);
        let snapshot: Option<Option<String>> = self
            .connection
            .query_row(
                "SELECT snapshot FROM context_version WHERE kind = ?1 AND context_id = ?2",
                params![kind, context_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(snapshot) = snapshot else {
            return Ok(None);
        };
        let mut statement = self.connection.prepare_cached(
            "SELECT id, name, artists, album, duration_ms, added_at, image_key
             FROM context_track WHERE kind = ?1 AND context_id = ?2 ORDER BY position",
        )?;
        let mut rows = statement.query(params![kind, context_id])?;
        let mut tracks = Vec::new();
        while let Some(row) = rows.next()? {
            tracks.push(track_from_row(row)?);
        }
        Ok(Some(StoredTracks {
            snapshot: parse_snapshot(snapshot)?,
            tracks,
        }))
    }
}

#[cfg(test)]
mod tests;
