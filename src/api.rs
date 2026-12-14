//! Small Spotify Web API client (playlists, liked songs, search).

use anyhow::{anyhow, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub const BASE: &str = "https://api.spotify.com/v1";

#[derive(Clone, Debug)]
pub struct TrackInfo {
    pub uri: String,
    pub name: String,
    pub artists: String,
    pub album: String,
    pub cover: Option<String>,
    pub cover_small: Option<String>,
    pub duration_ms: u32,
}

#[derive(Clone, Debug)]
pub struct PlaylistInfo {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub cover: Option<String>,
    pub total: u32,
}

// JSON types, only the fields we actually use

#[derive(Deserialize)]
struct Image {
    url: String,
}

#[derive(Deserialize)]
struct Artist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize, Default)]
struct Album {
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Option<Vec<Image>>,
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
    tracks: Option<Total>,
    items: Option<Total>,
}

#[derive(Deserialize)]
struct SearchResp {
    tracks: Option<Page<Track>>,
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
    Some(TrackInfo {
        uri,
        name: t.name,
        artists: t
            .artists
            .into_iter()
            .map(|a| a.name)
            .collect::<Vec<_>>()
            .join(", "),
        album: album.name,
        cover: images.first().map(|i| i.url.clone()),
        cover_small: images.last().map(|i| i.url.clone()),
        duration_ms: t.duration_ms as u32,
    })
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
        let token = self.token.read().unwrap().clone();
        let resp = self
            .http
            .put(url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        crate::applog::log(format!("PUT {url} -> {status}"));
        if status.is_success() {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        crate::applog::log(format!("  Antwort: {}", text.chars().take(500).collect::<String>()));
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

    pub async fn me(&self) -> Result<String> {
        let me: Me = self.get(&format!("{BASE}/me"), &[]).await?;
        Ok(me.display_name.or(me.id).unwrap_or_default())
    }

    pub async fn playlists(&self) -> Result<Vec<PlaylistInfo>> {
        let mut out = Vec::new();
        let mut url = format!("{BASE}/me/playlists?limit=50");
        loop {
            let page: Page<Option<Playlist>> = self.get(&url, &[]).await?;
            for p in page.items.into_iter().flatten() {
                out.push(PlaylistInfo {
                    id: p.id,
                    name: p.name,
                    owner: p.owner.and_then(|o| o.display_name).unwrap_or_default(),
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
