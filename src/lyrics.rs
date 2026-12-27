//! Lyrics from LRCLIB (https://lrclib.net), a free and open lyrics database.
//! Synced lyrics come as LRC ("[01:23.45] line"), which we turn into timed lines.

use crate::api::TrackInfo;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Line {
    pub time_ms: u32,
    /// Empty text = instrumental break (shown as animated dots)
    pub text: String,
}

#[derive(Clone, Debug)]
pub enum Lyrics {
    Synced(Vec<Line>),
    Plain(Vec<String>),
    Instrumental,
    NotFound,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

const BASE: &str = "https://lrclib.net/api";

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            // LRCLIB asks apps to identify themselves
            .user_agent(concat!(
                "Mintify/",
                env!("CARGO_PKG_VERSION"),
                " (https://github.com/mikeywav/mintify)"
            ))
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default()
    })
}

fn cache() -> &'static Mutex<HashMap<String, Lyrics>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Lyrics>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lyrics for a track. Never fails: problems end up as `NotFound` (and in the log).
pub async fn fetch(t: &TrackInfo) -> Lyrics {
    if let Some(hit) = cache().lock().ok().and_then(|c| c.get(&t.uri).cloned()) {
        return hit;
    }
    let result = match lookup(t).await {
        Ok(Some(entry)) => convert(entry),
        Ok(None) => Lyrics::NotFound,
        Err(e) => {
            crate::applog::log(format!("Lyrics für {}: {e:#}", t.uri));
            // don't cache network errors, next try may work
            return Lyrics::NotFound;
        }
    };
    if let Ok(mut c) = cache().lock() {
        if c.len() > 200 {
            c.clear();
        }
        c.insert(t.uri.clone(), result.clone());
    }
    result
}

fn first_artist(t: &TrackInfo) -> String {
    t.artist_refs
        .first()
        .map(|a| a.name.clone())
        .unwrap_or_else(|| t.artists.split(", ").next().unwrap_or("").to_string())
}

/// "Song - Remastered 2011" / "Song (feat. X)" -> "Song"
fn clean_title(name: &str) -> String {
    let mut s = name.to_string();
    if let Some(i) = s.find(" - ") {
        s.truncate(i);
    }
    for marker in ["(feat", "(with", "[feat", "(Feat", "(prod"] {
        if let Some(i) = s.find(marker) {
            s.truncate(i);
        }
    }
    s.trim().to_string()
}

async fn lookup(t: &TrackInfo) -> anyhow::Result<Option<Entry>> {
    let artist = first_artist(t);
    let secs = (t.duration_ms / 1000).to_string();

    // 1. exact match (fast, uses the duration to pick the right version)
    let resp = client()
        .get(format!("{BASE}/get"))
        .query(&[
            ("track_name", t.name.as_str()),
            ("artist_name", artist.as_str()),
            ("album_name", t.album.as_str()),
            ("duration", secs.as_str()),
        ])
        .send()
        .await?;
    if resp.status().is_success() {
        return Ok(Some(resp.json().await?));
    }

    // 2. search with a cleaned up title, closest duration wins, synced preferred
    let title = clean_title(&t.name);
    let found: Vec<Entry> = client()
        .get(format!("{BASE}/search"))
        .query(&[
            ("track_name", title.as_str()),
            ("artist_name", artist.as_str()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let target = t.duration_ms as f64 / 1000.0;
    let best = found
        .into_iter()
        .filter(|e| t.duration_ms == 0 || (e.duration - target).abs() < 5.0)
        .min_by_key(|e| {
            let synced = e.synced_lyrics.as_deref().is_some_and(|s| !s.is_empty());
            (
                (!synced) as u32,
                ((e.duration - target).abs() * 10.0) as u32,
            )
        });
    Ok(best)
}

fn convert(e: Entry) -> Lyrics {
    if let Some(lines) = e.synced_lyrics.as_deref().map(parse_lrc) {
        if !lines.is_empty() {
            return Lyrics::Synced(lines);
        }
    }
    if let Some(plain) = e.plain_lyrics.filter(|p| !p.trim().is_empty()) {
        return Lyrics::Plain(plain.lines().map(|l| l.trim().to_string()).collect());
    }
    if e.instrumental {
        Lyrics::Instrumental
    } else {
        Lyrics::NotFound
    }
}

/// "[01:23.45]" -> 83450
fn parse_tag(tag: &str) -> Option<u32> {
    let (min, rest) = tag.split_once(':')?;
    let min: u32 = min.trim().parse().ok()?;
    let secs: f64 = rest.trim().replace(',', ".").parse().ok()?;
    Some(min * 60_000 + (secs * 1000.0).round() as u32)
}

pub fn parse_lrc(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        // a line can carry several time tags: "[00:10.00][01:10.00]text"
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else { break };
            match parse_tag(&stripped[..end]) {
                Some(ms) => times.push(ms),
                None => break, // [ar:...], [offset:...] etc.
            }
            rest = stripped[end + 1..].trim();
        }
        for ms in times {
            lines.push(Line {
                time_ms: ms,
                text: rest.to_string(),
            });
        }
    }
    lines.sort_by_key(|l| l.time_ms);
    // drop doubled empty lines
    lines.dedup_by(|b, a| a.text.is_empty() && b.text.is_empty());
    // intro before the first line: show the dots from the start
    if lines
        .first()
        .is_some_and(|l| l.time_ms > 3000 && !l.text.is_empty())
    {
        lines.insert(
            0,
            Line {
                time_ms: 0,
                text: String::new(),
            },
        );
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc() {
        let l = parse_lrc("[ar:Someone]\n[00:05.20]Hello\n[00:07.00][00:20.50]Again\n[00:10.00]\n");
        let got: Vec<(u32, &str)> = l.iter().map(|l| (l.time_ms, l.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (0, ""),
                (5200, "Hello"),
                (7000, "Again"),
                (10000, ""),
                (20500, "Again")
            ]
        );
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Song - Remastered 2011"), "Song");
        assert_eq!(clean_title("Song (feat. X)"), "Song");
    }
}
