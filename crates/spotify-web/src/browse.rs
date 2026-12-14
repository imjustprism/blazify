//! Reading the listener's playlists and saved albums, and playing from them.

use blazify_model::{
    AlbumId, Collection, CollectionId, ContextId, DeviceId, PlaylistId, SavedTrack, SnapshotId,
    TrackId,
};
use serde::{Deserialize, Serialize};

use crate::api::{Client, SavedPage, WireImage, WireNamed, WirePage, WireTrack, small_image};
use crate::{AccessToken, WebError};

/// The root of the Web API.
const API_URL: &str = "https://api.spotify.com/v1";
/// Name of the playlist and album endpoints in errors.
const BROWSE_ENDPOINT: &str = "the Spotify library";
/// The object type of a track, as opposed to a podcast episode.
const TRACK_KIND: &str = "track";

/// One page of the listener's playlists or saved albums.
#[derive(Debug)]
pub struct CollectionPage {
    /// The collections of this page, in Spotify's order.
    pub collections: Vec<Collection>,
    /// Whether another page follows.
    pub has_next: bool,
}

/// A playlist in the listener's library.
#[derive(Deserialize)]
struct WirePlaylist {
    /// The playlist id.
    id: String,
    /// The playlist name.
    name: String,
    /// The covers, absent for a playlist with none.
    images: Option<Vec<WireImage>>,
    /// Who made it.
    owner: Option<WireOwner>,
    /// How many items it holds.
    items: Option<WireCount>,
    /// Its version, new on every change.
    snapshot_id: Option<String>,
}

/// The owner of a playlist.
#[derive(Deserialize)]
struct WireOwner {
    /// The owner's shown name.
    display_name: Option<String>,
}

/// A count of items.
#[derive(Deserialize)]
struct WireCount {
    /// The count.
    total: u32,
}

/// One saved album row.
#[derive(Deserialize)]
struct WireSavedAlbum {
    /// The album.
    album: WireAlbumEntry,
}

/// An album in the listener's library.
#[derive(Deserialize)]
struct WireAlbumEntry {
    /// The album id.
    id: String,
    /// The album title.
    name: String,
    /// The covers, widest first.
    #[serde(default)]
    images: Vec<WireImage>,
    /// The album artists.
    #[serde(default)]
    artists: Vec<WireNamed>,
    /// How many tracks it holds.
    #[serde(default)]
    total_tracks: u32,
}

/// One row of a playlist.
#[derive(Deserialize)]
struct WirePlaylistEntry {
    /// When it was added.
    added_at: Option<String>,
    /// The track or episode.
    item: Option<WireTrack>,
    /// The track or episode, under the name older replies use.
    track: Option<WireTrack>,
}

/// The body of a request to play a playlist or album from one of its tracks.
#[derive(Serialize)]
struct PlayContextBody {
    /// The playlist or album URI.
    context_uri: String,
    /// Where in it to start.
    offset: PlayOffset,
}

/// The track a context starts playing from.
#[derive(Serialize)]
struct PlayOffset {
    /// The track URI.
    uri: String,
}

/// Turns a playlists reply into a page.
fn playlist_page(wire: WirePage<Option<WirePlaylist>>) -> CollectionPage {
    let has_next = wire.next.is_some();
    let collections = wire
        .items
        .into_iter()
        .flatten()
        .filter_map(|playlist| {
            let id = PlaylistId::parse(&playlist.id).ok()?;
            let owner = playlist.owner.and_then(|owner| owner.display_name);
            Some(Collection {
                id: CollectionId::Context(ContextId::Playlist(id)),
                name: playlist.name,
                detail: owner.map_or_else(
                    || "Playlist".to_owned(),
                    |owner| format!("Playlist · {owner}"),
                ),
                image: small_image(&playlist.images.unwrap_or_default()),
                track_count: playlist.items.map_or(0, |items| items.total),
                snapshot: playlist
                    .snapshot_id
                    .and_then(|text| SnapshotId::parse(&text).ok()),
            })
        })
        .collect();
    CollectionPage {
        collections,
        has_next,
    }
}

/// Turns a saved albums reply into a page.
fn album_page(wire: WirePage<WireSavedAlbum>) -> CollectionPage {
    let has_next = wire.next.is_some();
    let collections = wire
        .items
        .into_iter()
        .filter_map(|saved| {
            let album = saved.album;
            let id = AlbumId::parse(&album.id).ok()?;
            let artists: Vec<&str> = album
                .artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect();
            Some(Collection {
                id: CollectionId::Context(ContextId::Album(id)),
                name: album.name,
                detail: format!("Album · {}", artists.join(", ")),
                image: small_image(&album.images),
                track_count: album.total_tracks,
                snapshot: None,
            })
        })
        .collect();
    CollectionPage {
        collections,
        has_next,
    }
}

/// Turns one track object into a row, `None` for an episode or a local file.
fn track_row(track: WireTrack, added_at: Option<String>) -> Option<SavedTrack> {
    if track.kind.as_deref().is_some_and(|kind| kind != TRACK_KIND) {
        return None;
    }
    let parts = track.into_parts()?;
    Some(SavedTrack {
        id: parts.id,
        name: parts.name,
        artists: parts.artists,
        album: parts.album,
        duration: parts.duration,
        added_at,
        image: parts.image,
    })
}

/// Turns a playlist items reply into a page of tracks.
fn playlist_tracks(wire: WirePage<WirePlaylistEntry>) -> SavedPage {
    SavedPage {
        total: wire.total,
        has_next: wire.next.is_some(),
        tracks: wire
            .items
            .into_iter()
            .filter_map(|entry| track_row(entry.item.or(entry.track)?, entry.added_at))
            .collect(),
    }
}

/// Turns an album tracks reply into a page of tracks. They carry no album and no cover.
fn album_tracks(wire: WirePage<WireTrack>) -> SavedPage {
    SavedPage {
        total: wire.total,
        has_next: wire.next.is_some(),
        tracks: wire
            .items
            .into_iter()
            .filter_map(|track| track_row(track, None))
            .collect(),
    }
}

/// Returns the Spotify URI of a playlist or album.
fn context_uri(context: &ContextId) -> String {
    match context {
        ContextId::Playlist(id) => format!("spotify:playlist:{}", id.as_str()),
        ContextId::Album(id) => format!("spotify:album:{}", id.as_str()),
    }
}

impl Client {
    /// Reads the page of the listener's playlists that starts at `offset`.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the token is rejected or Spotify asks to
    /// slow down.
    pub fn playlists(&self, access: &AccessToken, offset: u32) -> Result<CollectionPage, WebError> {
        self.page(
            &format!("{API_URL}/me/playlists"),
            offset,
            access,
            BROWSE_ENDPOINT,
        )
        .map(playlist_page)
    }

    /// Reads the page of the listener's saved albums that starts at `offset`.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the token is rejected or Spotify asks to
    /// slow down.
    pub fn saved_albums(
        &self,
        access: &AccessToken,
        offset: u32,
    ) -> Result<CollectionPage, WebError> {
        self.page(
            &format!("{API_URL}/me/albums"),
            offset,
            access,
            BROWSE_ENDPOINT,
        )
        .map(album_page)
    }

    /// Reads the page of tracks of a playlist or album that starts at `offset`.
    ///
    /// Album tracks come without album title and cover.
    ///
    /// # Errors
    ///
    /// Fails when the request fails, the token is rejected or Spotify asks to
    /// slow down.
    pub fn context_tracks(
        &self,
        access: &AccessToken,
        context: &ContextId,
        offset: u32,
    ) -> Result<SavedPage, WebError> {
        match context {
            ContextId::Playlist(id) => self
                .page(
                    &format!("{API_URL}/playlists/{}/items", id.as_str()),
                    offset,
                    access,
                    BROWSE_ENDPOINT,
                )
                .map(playlist_tracks),
            ContextId::Album(id) => self
                .page(
                    &format!("{API_URL}/albums/{}/tracks", id.as_str()),
                    offset,
                    access,
                    BROWSE_ENDPOINT,
                )
                .map(album_tracks),
        }
    }

    /// Starts playing a playlist or album from `start`, on `device` or on the active device.
    ///
    /// # Errors
    ///
    /// Fails with [`WebError::NoActiveDevice`] when no device is given and
    /// none is active, and when the request fails or is refused.
    pub fn play_context(
        &self,
        access: &AccessToken,
        context: &ContextId,
        start: &TrackId,
        device: Option<&DeviceId>,
    ) -> Result<(), WebError> {
        let body = PlayContextBody {
            context_uri: context_uri(context),
            offset: PlayOffset {
                uri: format!("spotify:track:{}", start.as_str()),
            },
        };
        self.play(access, &body, device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_parse_and_a_missing_entry_is_skipped() {
        let wire = serde_json::from_str(
            r#"{"total": 2, "next": "more", "items": [
                {"id": "37i9dQZF1DXcBWIGoYBM5M", "name": "Mix", "images": null,
                 "owner": {"display_name": "Ann"}, "items": {"total": 12},
                 "snapshot_id": "AAAAEb9Wq4Ow+lX2/0kLFc0sY9Ng"},
                null]}"#,
        )
        .unwrap();
        let page = playlist_page(wire);
        assert!(page.has_next);
        assert_eq!(
            page.collections,
            vec![Collection {
                id: CollectionId::Context(ContextId::Playlist(
                    PlaylistId::parse("37i9dQZF1DXcBWIGoYBM5M").unwrap()
                )),
                name: "Mix".to_owned(),
                detail: "Playlist · Ann".to_owned(),
                image: None,
                track_count: 12,
                snapshot: Some(SnapshotId::parse("AAAAEb9Wq4Ow+lX2/0kLFc0sY9Ng").unwrap()),
            }]
        );
    }

    #[test]
    fn playlist_rows_keep_tracks_and_drop_episodes_and_local_files() {
        let wire = serde_json::from_str(
            r#"{"total": 3, "next": null, "items": [
                {"added_at": "2026-03-01T10:00:00Z", "item": {"type": "track",
                 "id": "4uLU6hMCjMI75M1A2tKUQC", "name": "First", "duration_ms": 1000}},
                {"added_at": null, "item": {"type": "episode",
                 "id": "5uLU6hMCjMI75M1A2tKUQC", "name": "Talk", "duration_ms": 2000}},
                {"added_at": null, "track": {"type": "track", "id": null, "name": "File",
                 "duration_ms": 3000}}]}"#,
        )
        .unwrap();
        let page = playlist_tracks(wire);
        let names: Vec<&str> = page
            .tracks
            .iter()
            .map(|track| track.name.as_str())
            .collect();
        assert_eq!(names, vec!["First"]);
        assert_eq!(
            page.tracks[0].added_at.as_deref(),
            Some("2026-03-01T10:00:00Z")
        );
        assert_eq!(page.total, 3);
    }

    #[test]
    fn context_uris_name_their_kind() {
        let playlist = ContextId::Playlist(PlaylistId::parse("abc").unwrap());
        let album = ContextId::Album(AlbumId::parse("xyz").unwrap());
        assert_eq!(context_uri(&playlist), "spotify:playlist:abc");
        assert_eq!(context_uri(&album), "spotify:album:xyz");
    }
}
