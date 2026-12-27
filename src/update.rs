//! Update check against the latest GitHub release.
//!
//! Runs on its own small thread: checks shortly after start and then every
//! few hours. "Update now" downloads the installer from the release, starts
//! it silently and quits Mintify; the installer starts Mintify again afterwards.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const LATEST: &str = "https://api.github.com/repos/mikeywav/mintify/releases/latest";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Release {
    /// "0.1.6" (without the "v")
    pub version: String,
    pub notes: String,
    pub page: String,
    /// Download link of the Setup .exe, if the release has one
    pub installer: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    /// 0.0..1.0
    Downloading(f32),
    Error(String),
}

pub struct UpdateState {
    pub available: Option<Release>,
    pub phase: Phase,
}

pub enum UpdateCmd {
    Check,
    Install,
    Skip(String),
    SetAuto(bool),
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct UpdateSettings {
    /// Check automatically
    pub auto: bool,
    /// Version the user chose to skip
    pub skipped: String,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto: true,
            skipped: String::new(),
        }
    }
}

fn settings_file() -> PathBuf {
    crate::auth::config_dir().join("update.json")
}

pub fn load_settings() -> UpdateSettings {
    std::fs::read_to_string(settings_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(s: &UpdateSettings) {
    let _ = std::fs::create_dir_all(crate::auth::config_dir());
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(settings_file(), json);
    }
}

pub struct Updater {
    pub state: Arc<Mutex<UpdateState>>,
    tx: UnboundedSender<UpdateCmd>,
}

impl Updater {
    pub fn send(&self, cmd: UpdateCmd) {
        let _ = self.tx.send(cmd);
    }
}

/// "v0.1.10" -> [0, 1, 10]
fn parse_version(v: &str) -> Vec<u32> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-'])
        .map_while(|p| p.parse().ok())
        .collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, b) = (parse_version(candidate), parse_version(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn spawn(ctx: eframe::egui::Context) -> Updater {
    let state = Arc::new(Mutex::new(UpdateState {
        available: None,
        phase: Phase::Idle,
    }));
    let (tx, rx) = unbounded_channel();
    let shared = state.clone();
    let _ = std::thread::Builder::new()
        .name("mintify-update".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(run(rx, shared, ctx));
        });
    Updater { state, tx }
}

async fn run(
    mut rx: UnboundedReceiver<UpdateCmd>,
    state: Arc<Mutex<UpdateState>>,
    ctx: eframe::egui::Context,
) {
    let set = |f: &dyn Fn(&mut UpdateState)| {
        if let Ok(mut s) = state.lock() {
            f(&mut s);
        }
        ctx.request_repaint();
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("Mintify/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default();
    let mut settings = load_settings();

    // first check a little after start, then every 6 hours
    let mut wait = Duration::from_secs(10);
    loop {
        let cmd = tokio::select! {
            c = rx.recv() => match c {
                Some(c) => Some(c),
                None => return, // window closed
            },
            _ = tokio::time::sleep(wait) => None,
        };
        match cmd {
            // timer
            None => {
                wait = Duration::from_secs(6 * 3600);
                if settings.auto {
                    check(&client, &settings, false, &set).await;
                }
            }
            Some(UpdateCmd::Check) => check(&client, &settings, true, &set).await,
            Some(UpdateCmd::SetAuto(on)) => {
                settings.auto = on;
                save_settings(&settings);
            }
            Some(UpdateCmd::Skip(version)) => {
                settings.skipped = version;
                save_settings(&settings);
                set(&|s| s.available = None);
            }
            Some(UpdateCmd::Install) => {
                let release = state.lock().ok().and_then(|s| s.available.clone());
                if let Some(r) = release {
                    install(&client, &r, &set).await;
                }
            }
        }
    }
}

/// `manual`: the user pressed the button, so a skipped version is shown anyway
async fn check(
    client: &reqwest::Client,
    settings: &UpdateSettings,
    manual: bool,
    set: &dyn Fn(&dyn Fn(&mut UpdateState)),
) {
    set(&|s| s.phase = Phase::Checking);
    match latest(client).await {
        Ok(r) => {
            let newer = is_newer(&r.version, CURRENT);
            let skipped = !manual && r.version == settings.skipped;
            crate::applog::log(format!(
                "Update-Check: neueste {} (installiert {CURRENT})",
                r.version
            ));
            set(&|s| {
                if newer && !skipped {
                    s.available = Some(r.clone());
                    s.phase = Phase::Idle;
                } else {
                    s.available = None;
                    s.phase = Phase::UpToDate;
                }
            });
        }
        Err(e) => {
            crate::applog::log(format!("Update-Check fehlgeschlagen: {e:#}"));
            let msg = format!("Update-Check fehlgeschlagen: {e}");
            set(&|s| {
                s.phase = if manual {
                    Phase::Error(msg.clone())
                } else {
                    Phase::Idle
                }
            });
        }
    }
}

async fn latest(client: &reqwest::Client) -> anyhow::Result<Release> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
    }
    #[derive(Deserialize)]
    struct Resp {
        tag_name: String,
        #[serde(default)]
        body: Option<String>,
        html_url: String,
        #[serde(default)]
        assets: Vec<Asset>,
    }
    let r: Resp = client
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let installer = r
        .assets
        .into_iter()
        .find(|a| {
            let n = a.name.to_lowercase();
            n.ends_with(".exe") && n.contains("setup")
        })
        .map(|a| a.browser_download_url);
    Ok(Release {
        version: r.tag_name.trim_start_matches(['v', 'V']).to_string(),
        notes: r.body.unwrap_or_default().trim().to_string(),
        page: r.html_url,
        installer,
    })
}

async fn install(client: &reqwest::Client, r: &Release, set: &dyn Fn(&dyn Fn(&mut UpdateState))) {
    let Some(url) = &r.installer else {
        open_url(&r.page);
        return;
    };
    set(&|s| s.phase = Phase::Downloading(0.0));
    let path = std::env::temp_dir().join(format!("Mintify-Setup-{}.exe", r.version));
    if let Err(e) = download(client, url, &path, set).await {
        crate::applog::log(format!("Update-Download: {e:#}"));
        let msg = format!("Download fehlgeschlagen: {e}");
        set(&|s| s.phase = Phase::Error(msg.clone()));
        return;
    }
    crate::applog::log(format!("Starte Installer {}", path.display()));
    // silent: no wizard pages, just a progress window; the installer starts Mintify again
    let started = std::process::Command::new(&path)
        .args(["/SILENT", "/SP-", "/NOCANCEL", "/CLOSEAPPLICATIONS"])
        .spawn();
    match started {
        Ok(_) => {
            crate::soloist::shutdown();
            std::process::exit(0);
        }
        Err(e) => {
            let msg = format!("Installer konnte nicht starten: {e}");
            set(&|s| s.phase = Phase::Error(msg.clone()));
        }
    }
}

async fn download(
    client: &reqwest::Client,
    url: &str,
    path: &PathBuf,
    set: &dyn Fn(&dyn Fn(&mut UpdateState)),
) -> anyhow::Result<()> {
    let mut resp = client.get(url).send().await?.error_for_status()?;
    let total = resp.content_length().unwrap_or(0) as f32;
    let mut data = Vec::with_capacity(total as usize);
    while let Some(chunk) = resp.chunk().await? {
        data.extend_from_slice(&chunk);
        if total > 0.0 {
            let p = data.len() as f32 / total;
            set(&|s| s.phase = Phase::Downloading(p));
        }
    }
    if data.len() < 100_000 {
        anyhow::bail!("Datei unvollständig");
    }
    std::fs::write(path, data)?;
    Ok(())
}

pub fn open_url(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.1.6", "0.1.5"));
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("v0.1.5", "0.1.5"));
        assert!(!is_newer("0.1.4", "0.1.5"));
    }
}
