//! Runs on its own thread with tokio: login, API calls and controlling
//! Spotify's Soloist player, which does the actual playback.

use crate::api::{Api, PlaylistInfo, TrackInfo, BASE};
use crate::auth;
use crate::soloist::{self, Event, Soloist};
use anyhow::{anyhow, Result};
use eframe::egui;
use librespot::core::{authentication::Credentials, config::SessionConfig, session::Session};
use librespot_oauth::{OAuthClient, OAuthToken};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub type Shared = Arc<Mutex<State>>;

#[derive(Clone, PartialEq)]
pub enum Status {
    /// No client ID set up yet
    Setup,
    LoggingIn,
    /// User pressed "log out"
    LoggedOut,
    Ready,
    Error(String),
}

/// State of the Soloist player
#[derive(Clone, PartialEq)]
pub enum SoloStatus {
    /// soloist.exe or API key missing
    NotConfigured(String),
    /// Being downloaded from Spotify
    Installing,
    Starting,
    /// Running, but has to be picked once as a device in the Spotify app
    NeedsPairing,
    Ready,
    Error(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Repeat {
    Off,
    All,
    One,
}

#[derive(Clone, PartialEq)]
pub enum ViewKind {
    Home,
    Playlist(String),
    Liked,
}

pub struct View {
    pub kind: ViewKind,
    pub title: String,
    pub subtitle: String,
    pub cover: Option<String>,
    pub tracks: Vec<TrackInfo>,
    pub loading: bool,
}

pub struct State {
    pub status: Status,
    pub solo: SoloStatus,
    pub user: String,
    pub playlists: Vec<PlaylistInfo>,
    pub playlists_loaded: bool,
    pub view: View,
    pub search_results: Vec<TrackInfo>,
    pub searching: bool,
    pub now: Option<TrackInfo>,
    pub playing: bool,
    pub pos_base_ms: u32,
    pub pos_started: Option<Instant>,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub error: Option<String>,
    /// Bumped whenever the track or play/pause changes (for the media controls)
    pub change_counter: u64,
}

impl State {
    pub fn new() -> Self {
        Self {
            status: Status::LoggingIn,
            solo: SoloStatus::Starting,
            user: String::new(),
            playlists: Vec::new(),
            playlists_loaded: false,
            view: View {
                kind: ViewKind::Home,
                title: "Startseite".into(),
                subtitle: String::new(),
                cover: None,
                tracks: Vec::new(),
                loading: false,
            },
            search_results: Vec::new(),
            searching: false,
            now: None,
            playing: false,
            pos_base_ms: 0,
            pos_started: None,
            volume: 70,
            shuffle: false,
            repeat: Repeat::Off,
            error: None,
            change_counter: 0,
        }
    }

    pub fn position_ms(&self) -> u32 {
        let extra = self
            .pos_started
            .map(|t| t.elapsed().as_millis() as u32)
            .unwrap_or(0);
        let pos = self.pos_base_ms.saturating_add(extra);
        match &self.now {
            Some(t) if t.duration_ms > 0 => pos.min(t.duration_ms),
            _ => pos,
        }
    }
}

pub enum Cmd {
    OpenPlaylist(PlaylistInfo),
    OpenLiked,
    Search(String),
    /// Track list, start index, optional context URI (e.g. spotify:playlist:...)
    Play(Vec<TrackInfo>, usize, Option<String>),
    TogglePause,
    Resume,
    Pause,
    Next,
    Prev,
    Seek(u32),
    Volume(u8),
    ToggleShuffle,
    CycleRepeat,
    RestartSoloist,
    ReinstallSoloist,
    Retry,
    Logout,
}

fn update(shared: &Shared, ctx: &egui::Context, f: impl FnOnce(&mut State)) {
    if let Ok(mut s) = shared.lock() {
        f(&mut s);
    }
    ctx.request_repaint();
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

const LOGGED_OUT: &str = "logged out";

pub fn spawn(ctx: egui::Context, shared: Shared) -> UnboundedSender<Cmd> {
    let (tx, mut rx) = unbounded_channel();
    std::thread::Builder::new()
        .name("mintify-backend".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("Tokio-Runtime");
            rt.block_on(async move {
                loop {
                    if auth::client_id().is_none() {
                        update(&shared, &ctx, |s| s.status = Status::Setup);
                        if !wait_retry(&mut rx).await {
                            return;
                        }
                        continue;
                    }
                    match run(&mut rx, &ctx, &shared).await {
                        Ok(()) => break, // window was closed
                        Err(e) => {
                            crate::applog::log(format!("Backend-Fehler: {e:#}"));
                            let logged_out = e.to_string() == LOGGED_OUT;
                            update(&shared, &ctx, |s| {
                                s.status = if logged_out {
                                    Status::LoggedOut
                                } else {
                                    Status::Error(format!("{e:#}"))
                                };
                                s.playing = false;
                                s.pos_started = None;
                            });
                            if !wait_retry(&mut rx).await {
                                return;
                            }
                        }
                    }
                }
            });
        })
        .expect("Backend-Thread");
    tx
}

/// Waits for "retry". false = app is shutting down.
async fn wait_retry(rx: &mut UnboundedReceiver<Cmd>) -> bool {
    loop {
        match rx.recv().await {
            Some(Cmd::Retry) => return true,
            Some(_) => {}
            None => return false,
        }
    }
}

/// librespot session, only used for metadata now (tracks of other people's playlists).
async fn connect_session(access_token: &str) -> Result<Session> {
    let session = Session::new(SessionConfig::default(), None);
    session
        .connect(Credentials::with_access_token(access_token), false)
        .await
        .map_err(|e| anyhow!("Verbindung zu Spotify fehlgeschlagen: {e}"))?;
    Ok(session)
}

async fn next_solo(rx: &mut Option<UnboundedReceiver<Event>>) -> Option<Event> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

async fn run(rx: &mut UnboundedReceiver<Cmd>, ctx: &egui::Context, shared: &Shared) -> Result<()> {
    update(shared, ctx, |s| s.status = Status::LoggingIn);

    let client_id = auth::client_id().ok_or_else(|| anyhow!("Keine Client-ID eingetragen"))?;

    // 1) login for metadata (librespot)
    let oauth = auth::client()?;
    let token = auth::login(&oauth).await?;

    // 2) login for playlists/search/playback control through your own developer app
    let web_oauth = auth::web_client(&client_id)?;
    let web_token = auth::web_login(&web_oauth).await?;
    let api = Api::new(web_token.access_token.clone());

    crate::applog::log("Login ok, verbinde Session");
    let session = connect_session(&token.access_token).await?;
    crate::applog::log("Session verbunden");

    let mut eng = Engine {
        ctx: ctx.clone(),
        shared: shared.clone(),
        oauth,
        token,
        web_oauth,
        web_token,
        api,
        session,
        solo: None,
        solo_rx: None,
        device_id: None,
        activated: false,
        last_tracks: Vec::new(),
    };

    update(shared, ctx, |s| s.status = Status::Ready);
    eng.load_home();
    eng.start_soloist().await;

    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            cmd = rx.recv() => match cmd {
                None => {
                    soloist::shutdown();
                    return Ok(());
                }
                Some(Cmd::Logout) => {
                    if let Some(s) = &eng.solo {
                        s.simple("pause");
                    }
                    auth::logout();
                    update(shared, ctx, |s| {
                        s.now = None;
                        s.playing = false;
                        s.pos_started = None;
                        s.playlists.clear();
                        s.user.clear();
                        s.error = None;
                    });
                    return Err(anyhow!(LOGGED_OUT));
                }
                Some(c) => eng.handle(c).await,
            },
            ev = next_solo(&mut eng.solo_rx) => {
                if let Some(ev) = ev {
                    eng.on_solo(ev).await;
                }
            },
            _ = tick.tick() => eng.maintain().await?,
        }
    }
}

struct Engine {
    ctx: egui::Context,
    shared: Shared,
    oauth: OAuthClient,
    token: OAuthToken,
    web_oauth: OAuthClient,
    web_token: OAuthToken,
    api: Api,
    session: Session,
    solo: Option<Soloist>,
    solo_rx: Option<UnboundedReceiver<Event>>,
    device_id: Option<String>,
    activated: bool,
    /// Last played list, used to look up track info (covers etc.)
    last_tracks: Vec<TrackInfo>,
}

impl Engine {
    fn set(&self, f: impl FnOnce(&mut State)) {
        update(&self.shared, &self.ctx, f);
    }

    fn error(&self, msg: String) {
        crate::applog::log(format!("FEHLER: {msg}"));
        self.set(|s| s.error = Some(msg));
    }

    // Soloist

    async fn start_soloist(&mut self) {
        self.solo = None;
        self.solo_rx = None;
        self.device_id = None;
        self.activated = false;

        let cfg = auth::load_config();
        let key = cfg.soloist_key.clone().unwrap_or_default();
        if key.trim().is_empty() {
            self.set(|s| s.solo = SoloStatus::NotConfigured("Soloist-API-Key fehlt".into()));
            return;
        }
        // download or update the player from Spotify if needed
        let mut exe = soloist::find_exe(cfg.soloist_path.as_deref());
        if exe.is_none() || soloist::managed_outdated() {
            match self.install_soloist().await {
                Some(p) => exe = Some(p),
                None if exe.is_none() => return,
                None => {}
            }
        }
        let Some(mut exe) = exe else { return };

        for attempt in 0..2 {
            self.set(|s| s.solo = SoloStatus::Starting);
            match soloist::connect(&exe, key.trim()).await {
                Ok((solo, rx)) => {
                    crate::applog::log("Mit Soloist verbunden");
                    self.solo = Some(solo);
                    self.solo_rx = Some(rx);
                    return;
                }
                Err(e) => {
                    crate::applog::log(format!("Soloist: {e:#}"));
                    // expired build: download a fresh one and try once more
                    if attempt == 0 && soloist::was_expired() {
                        if let Some(p) = self.install_soloist().await {
                            exe = p;
                            continue;
                        }
                        return;
                    }
                    self.set(|s| s.solo = SoloStatus::Error(format!("{e:#}")));
                    return;
                }
            }
        }
    }

    async fn install_soloist(&mut self) -> Option<std::path::PathBuf> {
        self.set(|s| s.solo = SoloStatus::Installing);
        match soloist::install().await {
            Ok(p) => Some(p),
            Err(e) => {
                crate::applog::log(format!("Soloist-Download: {e:#}"));
                self.set(|s| {
                    s.solo = SoloStatus::Error(format!("Player-Download fehlgeschlagen: {e:#}"))
                });
                None
            }
        }
    }

    fn known_track(&self, uri: &str) -> Option<TrackInfo> {
        if let Some(t) = self.last_tracks.iter().find(|t| t.uri == uri) {
            return Some(t.clone());
        }
        let s = self.shared.lock().ok()?;
        s.view
            .tracks
            .iter()
            .chain(s.search_results.iter())
            .find(|t| t.uri == uri)
            .cloned()
    }

    /// Converts a Soloist track object into our format (field names read defensively)
    fn item_to_track(&self, item: &Value) -> Option<TrackInfo> {
        let uri = item.get("uri").and_then(Value::as_str)?.to_string();
        if let Some(t) = self.known_track(&uri) {
            return Some(t);
        }
        let s = |v: &Value| v.as_str().map(str::to_string);
        let name = item.get("name").and_then(s).unwrap_or_default();
        let artists = item
            .get("artists")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.get("name").and_then(Value::as_str).or(x.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .or_else(|| item.get("artist").and_then(s))
            .unwrap_or_default();
        let album = item
            .get("album")
            .and_then(|a| {
                a.get("name")
                    .and_then(s)
                    .or_else(|| a.as_str().map(str::to_string))
            })
            .unwrap_or_default();
        let images = item
            .get("album")
            .and_then(|a| a.get("images"))
            .or_else(|| item.get("images"))
            .and_then(Value::as_array);
        let cover = images
            .and_then(|i| i.first())
            .and_then(|i| i.get("url"))
            .and_then(s)
            .or_else(|| item.get("image_url").and_then(s));
        let cover_small = images
            .and_then(|i| i.last())
            .and_then(|i| i.get("url"))
            .and_then(s)
            .or_else(|| cover.clone());
        let duration_ms = item
            .get("duration_ms")
            .or_else(|| item.get("duration"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        Some(TrackInfo {
            uri,
            name,
            artists,
            album,
            cover,
            cover_small,
            duration_ms,
        })
    }

    /// Soloist sometimes only sends the track ID (e.g. for tracks queued from another
    /// device). Fetch the missing name/cover/length in the background.
    fn complete_track(&self, t: &TrackInfo) {
        if !t.name.is_empty() && t.duration_ms > 0 {
            return;
        }
        crate::applog::log(format!("incomplete track info for {}, fetching", t.uri));
        let session = self.session.clone();
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        let uri = t.uri.clone();
        tokio::spawn(async move {
            let Some(full) = crate::meta::track_info(&session, &uri).await else {
                crate::applog::log(format!("couldn't fetch track info for {uri}"));
                return;
            };
            update(&shared, &ctx, |s| {
                // only if this track is still playing
                if s.now.as_ref().map_or(false, |n| n.uri == uri) {
                    s.now = Some(full);
                    s.change_counter += 1;
                }
            });
        });
    }

    fn apply_position(&self, pos: &Value, playing: bool) {
        let Some(position_ms) = pos.get("position_ms").and_then(Value::as_u64) else {
            return;
        };
        let ts = pos.get("timestamp_ms").and_then(Value::as_u64).unwrap_or(0);
        let speed = pos.get("speed").and_then(Value::as_f64).unwrap_or(1.0);
        let now = now_epoch_ms();
        // add the time since the timestamp if it looks sane
        let elapsed = if playing && ts > 0 && now >= ts && now - ts < 60_000 {
            ((now - ts) as f64 * speed) as u64
        } else {
            0
        };
        let base = (position_ms + elapsed) as u32;
        self.set(|s| {
            s.pos_base_ms = base;
            s.pos_started = if playing { Some(Instant::now()) } else { None };
            s.change_counter += 1;
        });
    }

    fn apply_options(&self, o: &Value) {
        let shuffle = o.get("shuffle").and_then(Value::as_bool);
        let repeat = match o.get("repeat") {
            Some(Value::String(r)) => Some(match r.as_str() {
                "context" | "all" => Repeat::All,
                "track" | "one" => Repeat::One,
                _ => Repeat::Off,
            }),
            Some(Value::Object(r)) => {
                let t = r.get("track").and_then(Value::as_bool).unwrap_or(false);
                let c = r.get("context").and_then(Value::as_bool).unwrap_or(false);
                Some(if t {
                    Repeat::One
                } else if c {
                    Repeat::All
                } else {
                    Repeat::Off
                })
            }
            _ => None,
        };
        self.set(|s| {
            if let Some(v) = shuffle {
                s.shuffle = v;
            }
            if let Some(r) = repeat {
                s.repeat = r;
            }
        });
    }

    fn set_status(&self, status: &str) {
        let playing = status == "playing";
        self.set(|s| {
            if !playing {
                if let Some(t) = s.pos_started.take() {
                    s.pos_base_ms = s.pos_base_ms.saturating_add(t.elapsed().as_millis() as u32);
                }
            } else if s.pos_started.is_none() {
                s.pos_started = Some(Instant::now());
            }
            s.playing = playing;
            s.change_counter += 1;
        });
    }

    async fn on_solo(&mut self, ev: Event) {
        match ev {
            Event::Auth {
                logged_in,
                is_active,
            } => {
                crate::applog::log(format!(
                    "Soloist: angemeldet={logged_in}, aktiv={is_active}"
                ));
                if !logged_in {
                    self.set(|s| s.solo = SoloStatus::NeedsPairing);
                    return;
                }
                self.set(|s| s.solo = SoloStatus::Ready);
                // make Mintify the active device automatically so nobody has to switch manually
                if !is_active && !self.activated {
                    self.activated = true;
                    if let Some(solo) = &self.solo {
                        solo.simple("activate");
                    }
                }
            }
            Event::Active(active) => crate::applog::log(format!("Soloist aktiv: {active}")),
            Event::State(v) => {
                let status = v
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let playing = status == "playing";
                let track = v.get("item").and_then(|i| self.item_to_track(i));
                if let Some(t) = &track {
                    self.complete_track(t);
                }
                self.set(|s| {
                    if s.solo == SoloStatus::NeedsPairing || matches!(s.solo, SoloStatus::Starting)
                    {
                        s.solo = SoloStatus::Ready;
                    }
                    if track.is_some() {
                        s.now = track;
                    }
                    s.playing = playing;
                    s.change_counter += 1;
                });
                if let Some(vol) = v.get("volume").and_then(Value::as_u64) {
                    self.set(|s| s.volume = vol.min(100) as u8);
                }
                if let Some(o) = v.get("options") {
                    self.apply_options(o);
                }
                if let Some(p) = v.get("position") {
                    self.apply_position(p, playing);
                }
            }
            Event::TrackChanged(item) => {
                if let Some(t) = self.item_to_track(&item) {
                    self.complete_track(&t);
                    self.set(|s| {
                        s.now = Some(t);
                        s.pos_base_ms = 0;
                        s.pos_started = if s.playing {
                            Some(Instant::now())
                        } else {
                            None
                        };
                        s.change_counter += 1;
                    });
                }
            }
            Event::Status(status) => self.set_status(&status),
            Event::Position(p) => {
                let playing = self.shared.lock().map(|s| s.playing).unwrap_or(false);
                self.apply_position(&p, playing);
            }
            Event::Volume(v) => self.set(|s| s.volume = v),
            Event::Options(o) => self.apply_options(&o),
            Event::Error(msg) => self.error(format!("Soloist: {msg}")),
            Event::Closed => {
                crate::applog::log("Verbindung zu Soloist getrennt");
                self.solo = None;
                self.solo_rx = None;
                self.set(|s| {
                    s.solo = SoloStatus::Error(
                        "Soloist wurde beendet. In den Einstellungen neu starten.".into(),
                    );
                    s.playing = false;
                    s.pos_started = None;
                });
            }
        }
    }

    // Lists

    fn load_home(&self) {
        let api = self.api.clone();
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move {
            crate::applog::log("Lade Profil + Playlists");
            match api.me().await {
                Ok(name) => update(&shared, &ctx, |s| s.user = name),
                Err(e) => crate::applog::log(format!("Profil: {e:#}")),
            }
            match api.playlists().await {
                Ok(p) => {
                    crate::applog::log(format!("{} Playlists geladen", p.len()));
                    update(&shared, &ctx, |s| {
                        s.playlists = p;
                        s.playlists_loaded = true;
                    })
                }
                Err(e) => {
                    crate::applog::log(format!("Playlists: {e:#}"));
                    update(&shared, &ctx, |s| {
                        s.playlists_loaded = true;
                        s.error = Some(format!("Playlists: {e:#}"))
                    })
                }
            }
        });
    }

    fn open_list(&self, kind: ViewKind, title: String, subtitle: String, cover: Option<String>) {
        self.set(|s| {
            s.view = View {
                kind: kind.clone(),
                title,
                subtitle,
                cover,
                tracks: Vec::new(),
                loading: true,
            }
        });
        let api = self.api.clone();
        let session = self.session.clone();
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move {
            let result = match &kind {
                ViewKind::Playlist(id) => match api.playlist_tracks(id).await {
                    Ok(t) if !t.is_empty() => Ok(t),
                    other => {
                        if let Err(e) = &other {
                            crate::applog::log(format!(
                                "Web API liefert Playlist nicht ({e:#}), nutze librespot"
                            ));
                        }
                        crate::meta::playlist_tracks(&session, id).await
                    }
                },
                ViewKind::Liked => api.liked().await,
                ViewKind::Home => Ok(Vec::new()),
            };
            update(&shared, &ctx, |s| {
                // only apply if the user hasn't clicked somewhere else in the meantime
                if s.view.kind != kind {
                    return;
                }
                s.view.loading = false;
                match result {
                    Ok(t) => s.view.tracks = t,
                    Err(e) => {
                        crate::applog::log(format!("Titel laden: {e:#}"));
                        s.error = Some(format!("Titel laden: {e:#}"))
                    }
                }
            });
        });
    }

    // Playback

    fn solo_or_error(&self) -> Option<Soloist> {
        let solo = self.solo.clone();
        if solo.is_none() {
            self.error("Soloist läuft nicht – richte ihn unter ⚙ Einstellungen ein.".into());
        }
        solo
    }

    async fn find_device(&mut self) -> Result<String> {
        if let Some(d) = &self.device_id {
            return Ok(d.clone());
        }
        // right after startup the device might not be listed yet
        for _ in 0..5 {
            if let Some(d) = self.api.device_id(soloist::DEVICE_NAME).await? {
                self.device_id = Some(d.clone());
                return Ok(d);
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        Err(anyhow!(
            "Gerät „{}“ nicht in deinem Konto gefunden",
            soloist::DEVICE_NAME
        ))
    }

    async fn web_play(
        &mut self,
        tracks: &[TrackInfo],
        index: usize,
        context: Option<&str>,
    ) -> Result<()> {
        let device = self.find_device().await?;
        let body = match context {
            Some(ctx_uri) => json!({
                "context_uri": ctx_uri,
                "offset": { "uri": tracks[index].uri },
                "position_ms": 0
            }),
            None => {
                let end = (index + 100).min(tracks.len());
                let uris: Vec<&str> = tracks[index..end].iter().map(|t| t.uri.as_str()).collect();
                json!({ "uris": uris, "position_ms": 0 })
            }
        };
        let result = self
            .api
            .put_json(&format!("{BASE}/me/player/play?device_id={device}"), body)
            .await;
        if result.is_err() {
            self.device_id = None; // look it up again next time
        }
        result
    }

    async fn play(&mut self, tracks: Vec<TrackInfo>, index: usize, context: Option<String>) {
        if tracks.is_empty() {
            return;
        }
        let Some(solo) = self.solo_or_error() else {
            return;
        };
        let index = index.min(tracks.len() - 1);
        let track = tracks[index].clone();
        crate::applog::log(format!("Spiele {} ({})", track.name, track.uri));
        self.last_tracks = tracks.clone();
        self.set(|s| {
            s.now = Some(track.clone());
            s.playing = true;
            s.pos_base_ms = 0;
            s.pos_started = Some(Instant::now());
            s.change_counter += 1;
        });
        if let Err(e) = self.web_play(&tracks, index, context.as_deref()).await {
            // fallback: start just this track directly through Soloist
            crate::applog::log(format!(
                "Wiedergabe ueber Web API fehlgeschlagen ({e:#}), starte direkt"
            ));
            solo.cmd("play", json!({ "uri": track.uri }));
        }
    }

    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::OpenPlaylist(p) => {
                let sub = format!("{} · {} Titel", p.owner, p.total);
                self.open_list(
                    ViewKind::Playlist(p.id.clone()),
                    p.name.clone(),
                    sub,
                    p.cover.clone(),
                );
            }
            Cmd::OpenLiked => {
                self.open_list(
                    ViewKind::Liked,
                    "Lieblingssongs".into(),
                    String::new(),
                    None,
                );
            }
            Cmd::Search(q) => {
                self.set(|s| s.searching = true);
                let api = self.api.clone();
                let shared = self.shared.clone();
                let ctx = self.ctx.clone();
                tokio::spawn(async move {
                    let r = api.search(&q).await;
                    update(&shared, &ctx, |s| {
                        s.searching = false;
                        match r {
                            Ok(t) => s.search_results = t,
                            Err(e) => s.error = Some(format!("Suche: {e:#}")),
                        }
                    });
                });
            }
            Cmd::Play(tracks, index, context) => self.play(tracks, index, context).await,
            Cmd::TogglePause => {
                let playing = self.shared.lock().map(|s| s.playing).unwrap_or(false);
                if let Some(solo) = self.solo_or_error() {
                    solo.simple(if playing { "pause" } else { "play" });
                    self.set_status(if playing { "paused" } else { "playing" });
                }
            }
            Cmd::Resume => {
                if let Some(solo) = self.solo_or_error() {
                    solo.simple("play");
                    self.set_status("playing");
                }
            }
            Cmd::Pause => {
                if let Some(solo) = self.solo_or_error() {
                    solo.simple("pause");
                    self.set_status("paused");
                }
            }
            Cmd::Next => {
                if let Some(solo) = self.solo_or_error() {
                    solo.simple("skip_next");
                }
            }
            Cmd::Prev => {
                if let Some(solo) = self.solo_or_error() {
                    solo.simple("skip_prev");
                }
            }
            Cmd::Seek(ms) => {
                if let Some(solo) = self.solo_or_error() {
                    solo.cmd("seek", json!({ "position_ms": ms }));
                    let playing = self.shared.lock().map(|s| s.playing).unwrap_or(false);
                    self.set(|s| {
                        s.pos_base_ms = ms;
                        s.pos_started = if playing { Some(Instant::now()) } else { None };
                        s.change_counter += 1;
                    });
                }
            }
            Cmd::Volume(v) => {
                self.set(|s| s.volume = v);
                if let Some(solo) = &self.solo {
                    solo.cmd("set_volume", json!({ "volume": v }));
                }
            }
            Cmd::ToggleShuffle => {
                let on = !self.shared.lock().map(|s| s.shuffle).unwrap_or(false);
                if let Some(solo) = self.solo_or_error() {
                    solo.cmd("set_shuffle", json!({ "enabled": on }));
                    self.set(|s| s.shuffle = on);
                }
            }
            Cmd::CycleRepeat => {
                let next = match self.shared.lock().map(|s| s.repeat).unwrap_or(Repeat::Off) {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                };
                if let Some(solo) = self.solo_or_error() {
                    match next {
                        Repeat::Off => {
                            solo.cmd("set_repeat_track", json!({ "enabled": false }));
                            solo.cmd("set_repeat_context", json!({ "enabled": false }));
                        }
                        Repeat::All => {
                            solo.cmd("set_repeat_track", json!({ "enabled": false }));
                            solo.cmd("set_repeat_context", json!({ "enabled": true }));
                        }
                        Repeat::One => {
                            solo.cmd("set_repeat_context", json!({ "enabled": true }));
                            solo.cmd("set_repeat_track", json!({ "enabled": true }));
                        }
                    }
                    self.set(|s| s.repeat = next);
                }
            }
            Cmd::RestartSoloist => {
                soloist::shutdown();
                self.start_soloist().await;
            }
            Cmd::ReinstallSoloist => {
                if self.install_soloist().await.is_some() {
                    // use our own copy
                    let mut cfg = auth::load_config();
                    cfg.soloist_path = None;
                    auth::save_config(&cfg);
                    self.start_soloist().await;
                }
            }
            Cmd::Retry | Cmd::Logout => {}
        }
    }

    /// Every 30s: refresh tokens before they expire.
    /// Returns an error only when the login is gone and the user has to sign in again.
    async fn maintain(&mut self) -> Result<()> {
        let soon = Instant::now() + Duration::from_secs(300);
        if self.token.expires_at <= soon {
            match auth::refresh(&self.oauth, &self.token).await {
                Ok(t) => self.token = t,
                Err(auth::RefreshError::Expired(e)) => {
                    crate::applog::log(format!("Login expired: {e}"));
                    return Err(anyhow!("Deine Spotify-Anmeldung ist abgelaufen. Bitte melde dich neu an."));
                }
                Err(auth::RefreshError::Temporary(e)) => {
                    // only bother the user once the token is really dead
                    if self.token.expires_at <= Instant::now() {
                        self.error("Keine Verbindung zu Spotify – versuche es gleich nochmal …".into());
                    }
                    crate::applog::log(format!("Refresh postponed: {e}"));
                }
            }
        }
        if self.session.is_invalid() {
            if let Ok(s) = connect_session(&self.token.access_token).await {
                self.session = s;
            }
        }
        if self.web_token.expires_at <= soon {
            match auth::web_refresh(&self.web_oauth, &self.web_token).await {
                Ok(t) => {
                    self.api.set_token(t.access_token.clone());
                    self.web_token = t;
                }
                Err(auth::RefreshError::Expired(e)) => {
                    crate::applog::log(format!("Web login expired: {e}"));
                    return Err(anyhow!("Deine Spotify-Anmeldung ist abgelaufen. Bitte melde dich neu an."));
                }
                Err(auth::RefreshError::Temporary(e)) => {
                    if self.web_token.expires_at <= Instant::now() {
                        self.error("Keine Verbindung zu Spotify – versuche es gleich nochmal …".into());
                    }
                    crate::applog::log(format!("Web refresh postponed: {e}"));
                }
            }
        }
        Ok(())
    }
}
