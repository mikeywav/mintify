//! Fallback: load playlist tracks through librespot.
//! Needed because developer apps only get the tracks of playlists you own
//! (followed playlists and Spotify mixes come back empty from the Web API).

use crate::api::{ArtistRef, TrackInfo};
use anyhow::{anyhow, Result};
use librespot::core::{session::Session, spotify_uri::SpotifyUri};
use librespot::metadata::{Metadata, Playlist, Track};
use std::sync::Arc;
use tokio::sync::Semaphore;

fn to_info(t: Track) -> Option<TrackInfo> {
    let uri = t.id.to_uri().ok()?;
    if !uri.starts_with("spotify:track:") {
        return None;
    }
    let covers = &t.album.covers;
    let cover = covers
        .iter()
        .max_by_key(|i| i.width)
        .and_then(|i| i.id.to_base16().ok())
        .map(|h| format!("https://i.scdn.co/image/{h}"));
    let cover_small = covers
        .iter()
        .min_by_key(|i| i.width)
        .and_then(|i| i.id.to_base16().ok())
        .map(|h| format!("https://i.scdn.co/image/{h}"));
    // artist IDs stay empty here, clicking a name looks the artist up by name
    let artist_refs: Vec<ArtistRef> = t
        .artists
        .iter()
        .map(|a| ArtistRef {
            id: String::new(),
            name: a.name.clone(),
        })
        .collect();
    Some(TrackInfo {
        uri,
        name: t.name.clone(),
        artists: crate::api::join_names(&artist_refs),
        artist_refs,
        album: t.album.name.clone(),
        album_id: None,
        cover,
        cover_small,
        duration_ms: t.duration.max(0) as u32,
    })
}

/// Track info for a single URI (used when Soloist only reports the ID).
pub async fn track_info(session: &Session, uri: &str) -> Option<TrackInfo> {
    let id = SpotifyUri::from_uri(uri).ok()?;
    let track = Track::get(session, &id).await.ok()?;
    to_info(track)
}

pub async fn playlist_tracks(session: &Session, playlist_id: &str) -> Result<Vec<TrackInfo>> {
    let uri = SpotifyUri::from_uri(&format!("spotify:playlist:{playlist_id}"))
        .map_err(|e| anyhow!("Playlist-ID ungueltig: {e:?}"))?;
    let playlist = Playlist::get(session, &uri)
        .await
        .map_err(|e| anyhow!("Playlist laden: {e}"))?;
    let ids: Vec<SpotifyUri> = playlist.tracks().cloned().collect();
    crate::applog::log(format!(
        "librespot-Fallback: {} Titel in Playlist",
        ids.len()
    ));

    // fetch up to 16 tracks at once
    let limit = Arc::new(Semaphore::new(16));
    let mut set = tokio::task::JoinSet::new();
    for (i, id) in ids.into_iter().enumerate() {
        let session = session.clone();
        let limit = limit.clone();
        set.spawn(async move {
            let _permit = limit.acquire().await.ok();
            let track = Track::get(&session, &id).await.ok();
            (i, track.and_then(to_info))
        });
    }
    let mut found: Vec<(usize, TrackInfo)> = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok((i, Some(info))) = res {
            found.push((i, info));
        }
    }
    found.sort_by_key(|(i, _)| *i);
    Ok(found.into_iter().map(|(_, t)| t).collect())
}
