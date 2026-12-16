//! Small Spotify Web API client (playlists, liked songs, search, library, artists).

use anyhow::{anyhow, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub const BASE: &str = "https://api.spotify.com/v1";

#[derive(Clone, Debug, Default)]
pub struct ArtistRef {
    /// Spotify ID, empty if unknown (then the artist is looked up by name)
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct TrackInfo {
    pub uri: String,
    pub name: String,
    pub artists: String,
    pub artist_refs: Vec<ArtistRef>,
    pub album: String,
    pub album_id: Option<String>,
    pub cover: Option<String>,
    pub cover_small: Option<String>,
    pub duration_ms: u32,
}

#[derive(Clone, Debug)]
pub struct PlaylistInfo {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub owner_id: String,
    pub collaborative: bool,
    pub cover: Option<String>,
    pub total: u32,
}

#[derive(Clone, Debug)]
pub struct AlbumInfo {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    /// "2021 · Album" etc.
    pub info: String,
}

pub struct ArtistPage {
    pub name: String,
    pub image: Option<String>,
    pub top: Vec<TrackInfo>,
    pub albums: Vec<AlbumInfo>,
}

pub struct AlbumPage {
    pub name: String,
    pub artists: String,
    pub cover: Option<String>,
    pub tracks: Vec<TrackInfo>,
}

// JSON types, only the fields we actually use

#[derive(Deserialize)]
struct Image {
    url: String,
}

#[derive(Deserialize)]
struct Artist {
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Option<Vec<Image>>,
}

#[derive(Deserialize, Default)]
struct Album {
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Option<Vec<Image>>,
    #[serde(default)]
    release_date: String,
    #[serde(default)]
    album_type: String,
    #[serde(default)]
    artists: Vec<Artist>,
    tracks: Option<Page<Track>>,
}

#[derive(Deserialize)]
struct Track {
    uri: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    artists: Vec<Artist>,
    #[serde(default)]
    album: Option<Album>,
    #[serde(default)]
    is_local: bool,
    #[serde(rename = "type", default)]
    kind: String,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Page<T> {
    #[serde(default)]
    items: Vec<T>,
    next: Option<String>,
}

/// Playlist and library entries call the field "track" or "item" depending on the API version.
#[derive(Deserialize)]
struct Item {
    track: Option<Track>,
    item: Option<Track>,
}

#[derive(Deserialize)]
struct Owner {
    display_name: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
struct Total {
    #[serde(default)]
    total: u32,
}

#[derive(Deserialize)]
struct Playlist {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Option<Vec<Image>>,
    owner: Option<Owner>,
    #[serde(default)]
    collaborative: bool,
    tracks: Option<Total>,
    items: Option<Total>,
}

#[derive(Deserialize)]
struct SearchResp {
    tracks: Option<Page<Track>>,
    artists: Option<Page<Artist>>,
}

#[derive(Deserialize)]
struct Me {
    display_name: Option<String>,
    id: Option<String>,
}

fn convert(t: Track) -> Option<TrackInfo> {
    if t.is_local || !(t.kind.is_empty() || t.kind == "track") {
        return None;
    }
    let uri = t.uri?;
    if !uri.starts_with("spotify:track:") {
        return None;
    }
    let album = t.album.unwrap_or_default();
    let images = album.images.unwrap_or_default();
    let artist_refs: Vec<ArtistRef> = t
        .artists
        .into_iter()
        .map(|a| ArtistRef {
            id: a.id.unwrap_or_default(),
            name: a.name,
        })
        .collect();
    Some(TrackInfo {
        uri,
        name: t.name,
        artists: join_names(&artist_refs),
        artist_refs,
        album: album.name,
        album_id: album.id,
        cover: images.first().map(|i| i.url.clone()),
        cover_small: images.last().map(|i| i.url.clone()),
        duration_ms: t.duration_ms as u32,
    })
}

pub fn join_names(artists: &[ArtistRef]) -> String {
    artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn first_image(images: Option<Vec<Image>>) -> Option<String> {
    images.unwrap_or_default().into_iter().next().map(|i| i.url)
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    token: Arc<RwLock<String>>,
}

impl Api {
    pub fn new(token: String) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .unwrap_or_default(),
            token: Arc::new(RwLock::new(token)),
        }
    }

    pub fn set_token(&self, token: String) {
        *self.token.write().unwrap() = token;
    }

    async fn get<T: DeserializeOwned>(&self, url: &str, query: &[(&str, String)]) -> Result<T> {
        for _ in 0..3 {
            let token = self.token.read().unwrap().clone();
            let resp = match self
                .http
                .get(url)
                .query(query)
                .bearer_auth(token)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    crate::applog::log(format!("GET {url} -> Netzwerkfehler: {e}"));
                    return Err(e.into());
                }
            };
            crate::applog::log(format!("GET {url} -> {}", resp.status()));
            if resp.status().as_u16() == 429 {
                let wait = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(2)
                    .min(30);
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                crate::applog::log(format!(
                    "  Antwort: {}",
                    body.chars().take(500).collect::<String>()
                ));
                return Err(anyhow!(friendly_error(status.as_u16(), &body)));
            }
            let text = resp.text().await?;
            return serde_json::from_str::<T>(&text).map_err(|e| {
                crate::applog::log(format!(
                    "  JSON-Fehler: {e} | {}",
                    text.chars().take(300).collect::<String>()
                ));
                anyhow!("Antwort nicht lesbar: {e}")
            });
        }
        Err(anyhow!("Spotify-API: zu viele Anfragen, bitte kurz warten"))
    }

    /// PUT with a JSON body (e.g. start playback)
    pub async fn put_json(&self, url: &str, body: serde_json::Value) -> Result<()> {
        self.send(reqwest::Method::PUT, url, &[], Some(body)).await
    }

    /// Request without an interesting answer (PUT/POST/DELETE)
    async fn send(
        &self,
        method: reqwest::Method,
        url: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
    ) -> Result<()> {
        let token = self.token.read().unwrap().clone();
        let mut req = self
            .http
            .request(method.clone(), url)
            .query(query)
            .bearer_auth(token);
        req = match body {
            Some(b) => req.json(&b),
            // Spotify wants a length header even without a body
            None => req.header(reqwest::header::CONTENT_LENGTH, "0"),
        };
        let resp = req.send().await?;
        let status = resp.status();
        crate::applog::log(format!("{method} {url} -> {status}"));
        if status.is_success() {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        crate::applog::log(format!(
            "  Antwort: {}",
            text.chars().take(500).collect::<String>()
        ));
        Err(anyhow!(friendly_error(status.as_u16(), &text)))
    }

    /// ID of a Spotify Connect device by name
    pub async fn device_id(&self, name: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Device {
            id: Option<String>,
            #[serde(default)]
            name: String,
        }
        #[derive(Deserialize)]
        struct Devices {
            #[serde(default)]
            devices: Vec<Device>,
        }
        let d: Devices = self.get(&format!("{BASE}/me/player/devices"), &[]).await?;
        Ok(d.devices
            .into_iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
            .and_then(|d| d.id))
    }

    /// (display name, user id)
    pub async fn me(&self) -> Result<(String, String)> {
        let me: Me = self.get(&format!("{BASE}/me"), &[]).await?;
        let id = me.id.unwrap_or_default();
        Ok((me.display_name.unwrap_or_else(|| id.clone()), id))
    }

    pub async fn playlists(&self) -> Result<Vec<PlaylistInfo>> {
        let mut out = Vec::new();
        let mut url = format!("{BASE}/me/playlists?limit=50");
        loop {
            let page: Page<Option<Playlist>> = self.get(&url, &[]).await?;
            for p in page.items.into_iter().flatten() {
                let (owner, owner_id) = match p.owner {
                    Some(o) => (o.display_name.unwrap_or_default(), o.id.unwrap_or_default()),
                    None => (String::new(), String::new()),
                };
                out.push(PlaylistInfo {
                    id: p.id,
                    name: p.name,
                    owner,
                    owner_id,
                    collaborative: p.collaborative,
                    cover: p
                        .images
                        .unwrap_or_default()
                        .into_iter()
                        .next()
                        .map(|i| i.url),
                    total: p.tracks.or(p.items).map(|t| t.total).unwrap_or(0),
                });
            }
            match page.next {
                Some(n) if out.len() < 1000 => url = n,
                _ => break,
            }
        }
        Ok(out)
    }

    async fn collect_items(&self, first_url: String, max: usize) -> Result<Vec<TrackInfo>> {
        let mut out = Vec::new();
        let mut url = first_url;
        loop {
            let page: Page<Option<Item>> = self.get(&url, &[]).await?;
            for it in page.items.into_iter().flatten() {
                if let Some(t) = it.track.or(it.item).and_then(convert) {
                    out.push(t);
                }
            }
            match page.next {
                Some(n) if out.len() < max => url = n,
                _ => break,
            }
        }
        Ok(out)
    }

    pub async fn playlist_tracks(&self, id: &str) -> Result<Vec<TrackInfo>> {
        // new endpoint first, old one as fallback
        match self
            .collect_items(format!("{BASE}/playlists/{id}/items?limit=100"), 5000)
            .await
        {
            Ok(t) => Ok(t),
            Err(_) => {
                self.collect_items(format!("{BASE}/playlists/{id}/tracks?limit=100"), 5000)
                    .await
            }
        }
    }

    pub async fn liked(&self) -> Result<Vec<TrackInfo>> {
        self.collect_items(format!("{BASE}/me/tracks?limit=50"), 3000)
            .await
    }

    pub async fn search(&self, q: &str) -> Result<Vec<TrackInfo>> {
        let mut out = Vec::new();
        // small pages work with every API limit
        for offset in [0, 10, 20] {
            let resp: SearchResp = self
                .get(
                    &format!("{BASE}/search"),
                    &[
                        ("q", q.to_string()),
                        ("type", "track".to_string()),
                        ("limit", "10".to_string()),
                        ("offset", offset.to_string()),
                    ],
                )
                .await?;
            let Some(page) = resp.tracks else { break };
            let n = page.items.len();
            out.extend(page.items.into_iter().filter_map(convert));
            if n < 10 {
                break;
            }
        }
        Ok(out)
    }

    // Library

    /// Adds tracks (or albums, artists ...) to "Your Library"
    pub async fn save(&self, uris: &[String]) -> Result<()> {
        let q = [("uris", uris.join(","))];
        self.send(
            reqwest::Method::PUT,
            &format!("{BASE}/me/library"),
            &q,
            None,
        )
        .await
    }

    pub async fn unsave(&self, uris: &[String]) -> Result<()> {
        let q = [("uris", uris.join(","))];
        self.send(
            reqwest::Method::DELETE,
            &format!("{BASE}/me/library"),
            &q,
            None,
        )
        .await
    }

    /// Which of these URIs are saved. Same order as the input.
    pub async fn saved(&self, uris: &[String]) -> Result<Vec<bool>> {
        let mut out = Vec::with_capacity(uris.len());
        for chunk in uris.chunks(40) {
            let flags: Vec<bool> = self
                .get(
                    &format!("{BASE}/me/library/contains"),
                    &[("uris", chunk.join(","))],
                )
                .await?;
            out.extend(flags);
        }
        Ok(out)
    }

    pub async fn add_to_playlist(&self, playlist_id: &str, uris: &[String]) -> Result<()> {
        self.send(
            reqwest::Method::POST,
            &format!("{BASE}/playlists/{playlist_id}/items"),
            &[],
            Some(serde_json::json!({ "uris": uris })),
        )
        .await
    }

    // Artists and albums

    /// Finds an artist by name (for tracks where we only know the name)
    pub async fn find_artist(&self, name: &str) -> Result<Option<String>> {
        let resp: SearchResp = self
            .get(
                &format!("{BASE}/search"),
                &[
                    ("q", name.to_string()),
                    ("type", "artist".to_string()),
                    ("limit", "5".to_string()),
                ],
            )
            .await?;
        let artists = resp.artists.map(|p| p.items).unwrap_or_default();
        // exact name first, otherwise the best hit
        let exact = artists
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
            .and_then(|a| a.id.clone());
        Ok(exact.or_else(|| artists.into_iter().next().and_then(|a| a.id)))
    }

    pub async fn artist(&self, id: &str) -> Result<ArtistPage> {
        let artist: Artist = self.get(&format!("{BASE}/artists/{id}"), &[]).await?;
        let top = match self.artist_top_tracks(id).await {
            Ok(t) if !t.is_empty() => t,
            _ => self
                .artist_tracks_by_search(id, &artist.name)
                .await
                .unwrap_or_default(),
        };
        let albums = self.artist_albums(id).await.unwrap_or_else(|e| {
            crate::applog::log(format!("Alben von {id}: {e:#}"));
            Vec::new()
        });
        Ok(ArtistPage {
            name: artist.name,
            image: first_image(artist.images),
            top,
            albums,
        })
    }

    async fn artist_top_tracks(&self, id: &str) -> Result<Vec<TrackInfo>> {
        #[derive(Deserialize)]
        struct Top {
            #[serde(default)]
            tracks: Vec<Track>,
        }
        let top: Top = self
            .get(
                &format!("{BASE}/artists/{id}/top-tracks"),
                &[("market", "from_token".to_string())],
            )
            .await?;
        Ok(top.tracks.into_iter().filter_map(convert).collect())
    }

    /// Fallback when top tracks aren't available for developer apps
    async fn artist_tracks_by_search(&self, id: &str, name: &str) -> Result<Vec<TrackInfo>> {
        let found = self.search(&format!("artist:\"{name}\"")).await?;
        Ok(found
            .into_iter()
            .filter(|t| t.artist_refs.iter().any(|a| a.id == id))
            .take(20)
            .collect())
    }

    async fn artist_albums(&self, id: &str) -> Result<Vec<AlbumInfo>> {
        let mut out = Vec::new();
        let mut url = format!("{BASE}/artists/{id}/albums?include_groups=album,single&limit=10");
        loop {
            let page: Page<Option<Album>> = self.get(&url, &[]).await?;
            for a in page.items.into_iter().flatten() {
                let Some(album_id) = a.id else { continue };
                let year: String = a.release_date.chars().take(4).collect();
                let kind = match a.album_type.as_str() {
                    "single" => "Single",
                    "compilation" => "Compilation",
                    _ => "Album",
                };
                out.push(AlbumInfo {
                    id: album_id,
                    name: a.name,
                    cover: first_image(a.images),
                    info: if year.is_empty() {
                        kind.to_string()
                    } else {
                        format!("{year} · {kind}")
                    },
                });
            }
            match page.next {
                Some(n) if out.len() < 40 => url = n,
                _ => break,
            }
        }
        Ok(out)
    }

    pub async fn album(&self, id: &str) -> Result<AlbumPage> {
        let album: Album = self.get(&format!("{BASE}/albums/{id}"), &[]).await?;
        let mut raw: Vec<Track> = Vec::new();
        let mut next = match album.tracks {
            Some(page) => {
                raw.extend(page.items);
                page.next
            }
            None => Some(format!("{BASE}/albums/{id}/tracks?limit=50")),
        };
        while let Some(url) = next.take() {
            let page: Page<Track> = self.get(&url, &[]).await?;
            raw.extend(page.items);
            if raw.len() < 500 {
                next = page.next;
            }
        }
        let cover = album
            .images
            .as_ref()
            .and_then(|i| i.first())
            .map(|i| i.url.clone());
        let cover_small = album
            .images
            .as_ref()
            .and_then(|i| i.last())
            .map(|i| i.url.clone());
        let artists = album
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        // album tracks come without album info, fill it in
        let tracks = raw
            .into_iter()
            .filter_map(convert)
            .map(|mut t| {
                t.album = album.name.clone();
                t.album_id = Some(id.to_string());
                t.cover = cover.clone();
                t.cover_small = cover_small.clone();
                t
            })
            .collect();
        Ok(AlbumPage {
            name: album.name,
            artists,
            cover,
            tracks,
        })
    }
}

/// Turns a Spotify error answer into something readable.
/// The raw answer always ends up in mintify.log.
fn friendly_error(status: u16, body: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_default();
    match status {
        401 => "Spotify-Anmeldung wird gerade erneuert – versuch es gleich nochmal.".into(),
        403 if message.to_lowercase().contains("premium") => {
            "Für die Wiedergabe brauchst du Spotify Premium.".into()
        }
        403 => "Spotify erlaubt das für deine Developer-App nicht (Dev-Mode-Limit).".into(),
        404 if message.to_lowercase().contains("device") => {
            "Player nicht gefunden – warte kurz, bis Mintify bereit ist.".into()
        }
        404 => "Nicht gefunden (evtl. gelöscht oder nicht öffentlich).".into(),
        429 => "Zu viele Anfragen – Spotify bremst gerade, kurz warten.".into(),
        500..=599 => "Spotify-Server hat gerade Probleme – versuch es gleich nochmal.".into(),
        _ if !message.is_empty() => format!("Spotify: {message}"),
        _ => format!("Spotify-Fehler {status}"),
    }
}
