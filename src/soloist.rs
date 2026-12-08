//! Playback through Spotify's official "Soloist" player (soloist.exe).
//! Mintify starts it hidden in the background, controls it through its local
//! WebSocket API and stops it again when Mintify quits.

use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message;

/// Name Mintify shows up with in the Spotify device list
pub const DEVICE_NAME: &str = "Mintify";
const WS_ADDR: &str = "127.0.0.1:47811";

static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static EXPIRED: AtomicBool = AtomicBool::new(false);

/// Official download from Spotify. Soloist can't be bundled with an installer,
/// so Mintify fetches it from Spotify on first launch.
const DOWNLOAD_URL: &str =
    "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";

/// Redownload when the installed copy is older than this (builds expire after 90 days)
const MAX_AGE_DAYS: u64 = 75;

fn managed_dir() -> PathBuf {
    crate::auth::config_dir().join("soloist")
}

fn managed_exe() -> PathBuf {
    managed_dir().join("soloist.exe")
}

fn stamp_file() -> PathBuf {
    managed_dir().join("installed.txt")
}

/// Did the last start fail because the build expired?
pub fn was_expired() -> bool {
    EXPIRED.swap(false, Ordering::SeqCst)
}

/// Should the copy managed by Mintify be updated?
pub fn managed_outdated() -> bool {
    if !managed_exe().is_file() {
        return false;
    }
    let installed = std::fs::read_to_string(stamp_file())
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    now.saturating_sub(installed) > MAX_AGE_DAYS * 24 * 3600
}

/// Downloads and unpacks the current Soloist build from Spotify.
pub async fn install() -> Result<PathBuf> {
    crate::applog::log(format!("Lade Soloist herunter: {DOWNLOAD_URL}"));
    shutdown();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?;
    let resp = client.get(DOWNLOAD_URL).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("Download fehlgeschlagen: {}", resp.status()));
    }
    let bytes = resp.bytes().await?;
    let dir = managed_dir();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| anyhow!("Archiv beschaedigt: {e}"))?;
        for i in 0..zip.len() {
            let mut file = zip.by_index(i).map_err(|e| anyhow!("Archiv: {e}"))?;
            if file.is_dir() {
                continue;
            }
            // flatten everything into the soloist folder
            let Some(name) = file
                .enclosed_name()
                .and_then(|p| p.file_name().map(|n| n.to_owned()))
            else {
                continue;
            };
            let mut out = std::fs::File::create(dir.join(name))?;
            std::io::copy(&mut file, &mut out)?;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        std::fs::write(dir.join("installed.txt"), now.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| anyhow!("Entpacken: {e}"))??;

    let exe = managed_exe();
    if !exe.is_file() {
        return Err(anyhow!("soloist.exe nicht im Download gefunden"));
    }
    crate::applog::log("Soloist installiert");
    Ok(exe)
}

pub fn data_dir() -> PathBuf {
    crate::auth::config_dir().join("soloist-data")
}

fn cache_dir() -> PathBuf {
    crate::auth::config_dir().join("soloist-cache")
}

pub fn log_file() -> PathBuf {
    crate::auth::config_dir().join("soloist.log")
}

/// Finds soloist.exe: configured path, then Mintify's own copy, then the one Spotifast downloaded.
pub fn find_exe(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
    {
        if p.is_file() {
            return Some(p);
        }
    }
    let mut candidates = vec![managed_exe(), crate::auth::config_dir().join("soloist.exe")];
    if let Some(local) = dirs::data_local_dir() {
        candidates.push(
            local
                .join("paolino")
                .join("spotifast")
                .join("data")
                .join("soloist"),
        );
    }
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
        if c.is_dir() {
            if let Some(f) = find_in_dir(&c, 3) {
                return Some(f);
            }
        }
    }
    None
}

fn find_in_dir(dir: &Path, depth: u32) -> Option<PathBuf> {
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        let is_exe = p
            .file_name()
            .map(|n| n.eq_ignore_ascii_case("soloist.exe") || n.eq_ignore_ascii_case("soloist"))
            .unwrap_or(false);
        if p.is_file() && is_exe {
            return Some(p);
        }
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    if depth == 0 {
        return None;
    }
    // newest first
    subdirs.sort_by_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    subdirs.into_iter().find_map(|d| find_in_dir(&d, depth - 1))
}

fn spawn(exe: &Path, key: &str) -> Result<()> {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::create_dir_all(cache_dir());

    let mut cmd = Command::new(exe);
    cmd.arg("--device-name")
        .arg(DEVICE_NAME)
        .arg("--api-key")
        .arg(key)
        .arg("--data-dir")
        .arg(data_dir())
        .arg("--cache-dir")
        .arg(cache_dir())
        .arg("--ws")
        .arg(WS_ADDR)
        .stdin(Stdio::null());
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    match std::fs::File::create(log_file()) {
        Ok(f) => {
            if let Ok(f2) = f.try_clone() {
                cmd.stdout(f2);
            }
            cmd.stderr(f);
        }
        Err(_) => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|e| anyhow!("soloist.exe konnte nicht gestartet werden: {e}"))?;
    crate::applog::log(format!("Soloist gestartet: {}", exe.display()));
    if let Ok(mut c) = CHILD.lock() {
        *c = Some(child);
    }
    Ok(())
}

/// Stops Soloist (when Mintify quits)
pub fn shutdown() {
    if let Ok(mut c) = CHILD.lock() {
        if let Some(mut child) = c.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn exit_code() -> Option<i32> {
    let mut guard = CHILD.lock().ok()?;
    let child = guard.as_mut()?;
    match child.try_wait() {
        Ok(Some(status)) => {
            let code = status.code().unwrap_or(-1);
            *guard = None;
            Some(code)
        }
        _ => None,
    }
}

fn explain_exit(code: i32) -> anyhow::Error {
    if code == 10 {
        EXPIRED.store(true, Ordering::SeqCst);
    }
    match code {
        10 => anyhow!(
            "Der Soloist-Build ist abgelaufen (Spotify laesst jeden Build nur 90 Tage laufen). \
             Lade eine neue Version herunter oder aktualisiere Spotifast."
        ),
        _ => anyhow!(
            "Soloist hat sich beendet (Code {code}). Pruefe API-Key und Pfad. Details: {}",
            log_file().display()
        ),
    }
}

pub enum Event {
    /// Logged in (paired) and whether Mintify is currently the active Spotify device
    Auth {
        logged_in: bool,
        is_active: bool,
    },
    Active(bool),
    State(Value),
    TrackChanged(Value),
    Status(String),
    Position(Value),
    Volume(u8),
    Options(Value),
    Error(String),
    Closed,
}

fn parse(v: Value) -> Option<Event> {
    let kind = v.get("type").and_then(Value::as_str)?.to_string();
    // fields can be at the top level or under "data"
    let d = if v.get("data").map_or(false, Value::is_object) {
        v["data"].clone()
    } else {
        v
    };
    let logged_in = d.get("logged_in").and_then(Value::as_bool).unwrap_or(false);
    let is_active = d.get("is_active").and_then(Value::as_bool).unwrap_or(false);
    Some(match kind.as_str() {
        "auth_state" => Event::Auth {
            logged_in,
            is_active,
        },
        "device_changed" => Event::Active(is_active),
        "playback_state" => Event::State(d),
        "track_changed" => Event::TrackChanged(d.get("item").cloned().unwrap_or(Value::Null)),
        "playback_changed" => Event::Status(
            d.get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        ),
        "position_sync" => Event::Position(d.get("position").cloned().unwrap_or(Value::Null)),
        "volume_changed" => Event::Volume(
            d.get("volume")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(100) as u8,
        ),
        "options_changed" => Event::Options(d.get("options").cloned().unwrap_or(Value::Null)),
        "error" => Event::Error(
            d.get("message")
                .and_then(Value::as_str)
                .unwrap_or("Unbekannter Fehler")
                .to_string(),
        ),
        _ => return None,
    })
}

#[derive(Clone)]
pub struct Soloist {
    tx: UnboundedSender<Value>,
}

impl Soloist {
    pub fn cmd(&self, name: &str, extra: Value) {
        let mut v = json!({ "type": "command", "command": name });
        if let (Some(obj), Value::Object(more)) = (v.as_object_mut(), extra) {
            obj.extend(more);
        }
        let _ = self.tx.send(v);
    }

    pub fn simple(&self, name: &str) {
        self.cmd(name, Value::Null);
    }
}

/// Connects to a running Soloist, or starts one and then connects.
pub async fn connect(exe: &Path, key: &str) -> Result<(Soloist, UnboundedReceiver<Event>)> {
    let url = format!("ws://{WS_ADDR}");
    let ws = match tokio_tungstenite::connect_async(url.as_str()).await {
        Ok((ws, _)) => {
            crate::applog::log("Soloist laeuft schon, verbinde");
            ws
        }
        Err(_) => {
            spawn(exe, key)?;
            let mut found = None;
            let mut last_err = String::new();
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Some(code) = exit_code() {
                    return Err(explain_exit(code));
                }
                match tokio_tungstenite::connect_async(url.as_str()).await {
                    Ok((ws, _)) => {
                        found = Some(ws);
                        break;
                    }
                    Err(e) => last_err = e.to_string(),
                }
            }
            found.ok_or_else(|| {
                anyhow!(
                    "Soloist antwortet nicht ({last_err}). Details: {}",
                    log_file().display()
                )
            })?
        }
    };

    let (mut sink, mut stream) = ws.split();
    let (tx, mut out_rx) = unbounded_channel::<Value>();
    let (ev_tx, ev_rx) = unbounded_channel::<Event>();

    tokio::spawn(async move {
        while let Some(v) = out_rx.recv().await {
            if sink
                .send(Message::Text(v.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    tokio::spawn(async move {
        while let Some(Ok(msg)) = stream.next().await {
            if let Message::Text(text) = msg {
                if let Ok(v) = serde_json::from_str::<Value>(text.as_str()) {
                    if let Some(ev) = parse(v) {
                        if ev_tx.send(ev).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        let _ = ev_tx.send(Event::Closed);
    });

    let solo = Soloist { tx };
    solo.simple("get_auth_state");
    solo.simple("get_state");
    Ok((solo, ev_rx))
}
