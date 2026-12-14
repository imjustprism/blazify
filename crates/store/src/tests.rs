//! Tests of the library database.

use super::*;

fn track(id: &str, name: &str, added_at: &str, duration_ms: u32) -> SavedTrack {
    SavedTrack {
        id: TrackId::parse(id).unwrap(),
        name: name.to_owned(),
        artists: format!("{name} artist"),
        album: format!("{name} album"),
        duration: DurationMs::new(duration_ms),
        added_at: Some(added_at.to_owned()),
        image: Some(ImageKey::parse(&format!("img{id}")).unwrap()),
    }
}

#[test]
fn saved_tracks_come_back_newest_first_and_whole() {
    let mut store = Store::in_memory().unwrap();
    let generation = store.next_generation().unwrap();
    let older = track("aaa", "Older", "2025-01-01T00:00:00Z", 1_000);
    let newer = track("bbb", "Newer", "2026-01-01T00:00:00Z", 2_000);
    store
        .upsert_saved(&[older.clone(), newer.clone()], generation)
        .unwrap();
    assert_eq!(store.saved_tracks(10).unwrap(), vec![newer.clone(), older]);
    assert_eq!(store.saved_tracks(1).unwrap(), vec![newer]);
}

#[test]
fn upsert_replaces_a_track_instead_of_adding_a_second_row() {
    let mut store = Store::in_memory().unwrap();
    let generation = store.next_generation().unwrap();
    store
        .upsert_saved(
            &[track("aaa", "Old name", "2025-01-01T00:00:00Z", 1)],
            generation,
        )
        .unwrap();
    let renamed = track("aaa", "New name", "2025-01-01T00:00:00Z", 2);
    store
        .upsert_saved(std::slice::from_ref(&renamed), generation)
        .unwrap();
    assert_eq!(store.saved_tracks(10).unwrap(), vec![renamed]);
}

#[test]
fn prune_drops_tracks_the_newest_pass_did_not_see() {
    let mut store = Store::in_memory().unwrap();
    let first = store.next_generation().unwrap();
    let kept = track("aaa", "Kept", "2025-01-01T00:00:00Z", 1);
    let unliked = track("bbb", "Unliked", "2025-02-01T00:00:00Z", 2);
    store.upsert_saved(&[kept.clone(), unliked], first).unwrap();
    let second = store.next_generation().unwrap();
    assert_ne!(first, second);
    store
        .upsert_saved(std::slice::from_ref(&kept), second)
        .unwrap();
    store.prune_saved(second).unwrap();
    assert_eq!(store.saved_tracks(10).unwrap(), vec![kept]);
}

#[test]
fn a_corrupt_duration_is_a_named_error() {
    let store = Store::in_memory().unwrap();
    store
        .connection
        .execute_batch(
            "INSERT INTO track VALUES ('aaa', 'n', 'a', 'b', -5, NULL);
             INSERT INTO saved VALUES ('aaa', '2025-01-01T00:00:00Z', 1);",
        )
        .unwrap();
    assert!(matches!(
        store.saved_tracks(10),
        Err(StoreError::BadDuration(-5))
    ));
}

#[test]
fn the_saved_total_is_kept_until_it_is_forgotten() {
    let mut store = Store::in_memory().unwrap();
    assert_eq!(store.saved_total().unwrap(), None);
    store.set_saved_total(Some(3_737)).unwrap();
    store.set_saved_total(Some(3_738)).unwrap();
    assert_eq!(store.saved_total().unwrap(), Some(3_738));
    store.set_saved_total(None).unwrap();
    assert_eq!(store.saved_total().unwrap(), None);
}

fn collection(context: ContextId, name: &str) -> Collection {
    let snapshot = match context {
        ContextId::Playlist(_) => Some(SnapshotId::parse(&format!("snap{name}")).unwrap()),
        ContextId::Album(_) => None,
    };
    Collection {
        id: CollectionId::Context(context),
        name: name.to_owned(),
        detail: format!("{name} detail"),
        image: Some(ImageKey::parse(&format!("img{name}")).unwrap()),
        track_count: 12,
        snapshot,
    }
}

#[test]
fn collections_come_back_in_order_and_a_new_set_replaces_the_old() {
    let mut store = Store::in_memory().unwrap();
    assert_eq!(store.collections().unwrap(), Vec::new());
    let playlist = collection(ContextId::Playlist(PlaylistId::parse("ppp").unwrap()), "P");
    let album = collection(ContextId::Album(AlbumId::parse("aaa").unwrap()), "A");
    store
        .replace_collections(&[playlist.clone(), album.clone()])
        .unwrap();
    assert_eq!(
        store.collections().unwrap(),
        vec![playlist.clone(), album.clone()]
    );
    store
        .replace_collections(&[album.clone(), playlist.clone()])
        .unwrap();
    assert_eq!(store.collections().unwrap(), vec![album, playlist]);
}

#[test]
fn list_tracks_come_back_in_list_order_with_their_snapshot() {
    let mut store = Store::in_memory().unwrap();
    let playlist = ContextId::Playlist(PlaylistId::parse("ppp").unwrap());
    let album = ContextId::Album(AlbumId::parse("ppp").unwrap());
    assert_eq!(store.context_tracks(&playlist).unwrap(), None);
    let snapshot = SnapshotId::parse("AAAA+/=").unwrap();
    let newer = track("bbb", "Newer", "2026-01-01T00:00:00Z", 2_000);
    let older = track("aaa", "Older", "2025-01-01T00:00:00Z", 1_000);
    store
        .replace_context_tracks(&playlist, Some(&snapshot), &[older.clone(), newer.clone()])
        .unwrap();
    store
        .replace_context_tracks(&album, None, std::slice::from_ref(&newer))
        .unwrap();
    assert_eq!(
        store.context_tracks(&playlist).unwrap(),
        Some(StoredTracks {
            snapshot: Some(snapshot),
            tracks: vec![older, newer.clone()],
        })
    );
    assert_eq!(
        store.context_tracks(&album).unwrap(),
        Some(StoredTracks {
            snapshot: None,
            tracks: vec![newer],
        })
    );
}

#[test]
fn an_empty_list_is_stored_and_told_apart_from_a_list_never_read() {
    let mut store = Store::in_memory().unwrap();
    let playlist = ContextId::Playlist(PlaylistId::parse("ppp").unwrap());
    store.replace_context_tracks(&playlist, None, &[]).unwrap();
    assert_eq!(
        store.context_tracks(&playlist).unwrap(),
        Some(StoredTracks {
            snapshot: None,
            tracks: Vec::new(),
        })
    );
}

#[test]
fn tracks_of_a_list_that_left_the_library_are_dropped() {
    let mut store = Store::in_memory().unwrap();
    let kept = ContextId::Playlist(PlaylistId::parse("kept").unwrap());
    let gone = ContextId::Playlist(PlaylistId::parse("gone").unwrap());
    let song = track("aaa", "Song", "2025-01-01T00:00:00Z", 1);
    for context in [&kept, &gone] {
        store
            .replace_context_tracks(context, None, std::slice::from_ref(&song))
            .unwrap();
    }
    store
        .replace_collections(&[collection(kept.clone(), "Kept")])
        .unwrap();
    assert!(store.context_tracks(&kept).unwrap().is_some());
    assert_eq!(store.context_tracks(&gone).unwrap(), None);
}

#[test]
fn upgrading_from_the_last_schema_keeps_the_liked_songs() {
    let path = std::env::temp_dir().join(format!(
        "blazify-store-upgrade-{}.sqlite",
        std::process::id()
    ));
    if path.exists() {
        std::fs::remove_file(&path).unwrap();
    }
    {
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE track (id TEXT PRIMARY KEY, name TEXT NOT NULL,
                     artists TEXT NOT NULL, album TEXT NOT NULL,
                     duration_ms INTEGER NOT NULL, image_key TEXT) WITHOUT ROWID;
                 CREATE TABLE saved (track_id TEXT PRIMARY KEY REFERENCES track(id),
                     added_at TEXT NOT NULL, generation INTEGER NOT NULL) WITHOUT ROWID;
                 CREATE TABLE collection (position INTEGER PRIMARY KEY, kind TEXT NOT NULL,
                     id TEXT NOT NULL, name TEXT NOT NULL, detail TEXT NOT NULL,
                     image_key TEXT, track_count INTEGER NOT NULL);
                 INSERT INTO track VALUES ('aaa', 'Kept', 'a', 'b', 1, NULL);
                 INSERT INTO saved VALUES ('aaa', '2025-01-01T00:00:00Z', 1);
                 PRAGMA user_version = 3;",
            )
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.saved_tracks(10).unwrap().len(), 1);
    assert_eq!(store.collections().unwrap(), Vec::new());
    drop(store);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_collection_of_unknown_kind_is_a_named_error() {
    let store = Store::in_memory().unwrap();
    store
        .connection
        .execute_batch(
            "INSERT INTO collection (kind, id, name, detail, image_key, track_count)
             VALUES ('show', 'aaa', 'n', 'd', NULL, 1);",
        )
        .unwrap();
    assert!(matches!(
        store.collections(),
        Err(StoreError::BadCollectionKind(kind)) if kind == "show"
    ));
}

#[test]
fn the_last_sync_moment_is_kept_apart_from_the_blocked_until_moment() {
    let mut store = Store::in_memory().unwrap();
    assert_eq!(store.last_sync_unix_seconds().unwrap(), None);
    store.set_last_sync_unix_seconds(1_797_200_000).unwrap();
    store.set_blocked_until_unix_seconds(1_797_300_000).unwrap();
    assert_eq!(store.last_sync_unix_seconds().unwrap(), Some(1_797_200_000));
}

#[test]
fn the_blocked_until_moment_is_kept() {
    let mut store = Store::in_memory().unwrap();
    assert_eq!(store.blocked_until_unix_seconds().unwrap(), None);
    store.set_blocked_until_unix_seconds(1_797_300_000).unwrap();
    assert_eq!(
        store.blocked_until_unix_seconds().unwrap(),
        Some(1_797_300_000)
    );
}
