//! UI: sidebar, track list, search, player bar and mini player.

use crate::api::{ArtistRef, TrackInfo};
use crate::backend::{self, Cmd, Repeat, Shared, SoloStatus, State, Status, ViewKind};
use crate::theme;
use crate::{icon, media, tray};
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Vec2};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

#[derive(PartialEq, Clone, Copy)]
enum Page {
    List,
    Search,
    Settings,
    Lyrics,
}

pub struct MintifyApp {
    shared: Shared,
    tx: UnboundedSender<Cmd>,
    logo: egui::TextureHandle,
    tray: Option<tray_icon::TrayIcon>,
    page: Page,
    search_text: String,
    seek_drag: Option<f32>,
    mini: bool,
    client_id_input: String,
    solo_path_input: String,
    solo_key_input: String,
    icon_msg: Option<String>,
    appearance: theme::Appearance,
    edit_palette: theme::Palette,
    new_theme_name: String,
    theme_msg: Option<String>,
    theme_list: Vec<String>,
    /// Measured width of the controls (for centering)
    controls_w: f32,
    hwnd: Option<isize>,
    /// Error text shown in the banner and since when (hidden after a few seconds)
    banner: Option<(String, Instant)>,
    /// Same for success messages
    notice: Option<(String, Instant)>,
    /// Page to go back to when the lyrics are closed
    prev_page: Page,
    /// What's shown in the main area and since when (for the fade-in)
    transition: (u64, Instant),
    /// Current track and since when (cover fade-in)
    cover_anim: (String, Instant),
    lyrics: LyricsUi,
    updater: crate::update::Updater,
    /// "Später" pressed for this version in this session
    update_dismissed: Option<String>,
    update_auto: bool,
}

/// Scroll state of the lyrics page
#[derive(Default)]
struct LyricsUi {
    /// Track we asked lyrics for
    requested: String,
    /// Animated scroll position (follows the active line)
    scroll: f32,
    /// Extra offset from the mouse wheel, fades back after a few seconds
    user_offset: f32,
    user_at: Option<Instant>,
    /// Word-wrapped lines: (track, width, rows per line)
    rows: Option<(String, f32, Vec<Vec<String>>)>,
}

fn window_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        _ => None,
    }
}

impl MintifyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        theme::install_starter_themes();
        let appearance = theme::load_appearance();
        let palette = theme::resolve(&appearance);
        theme::apply(&cc.egui_ctx, &palette, appearance.layout.ui_scale);
        theme::set_animation(
            &cc.egui_ctx,
            appearance.layout.animations,
            appearance.layout.anim_speed,
        );

        let shared: Shared = Arc::new(Mutex::new(State::new()));
        let tx = backend::spawn(cc.egui_ctx.clone(), shared.clone());

        let hwnd = window_hwnd(cc);
        let tray = match tray::create(hwnd, tx.clone(), cc.egui_ctx.clone()) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("Tray-Icon nicht verfuegbar: {e:#}");
                None
            }
        };
        media::spawn(hwnd, tx.clone(), shared.clone());
        crate::taskbar::install(hwnd, tx.clone());

        let logo = cc.egui_ctx.load_texture(
            "mintify-logo",
            egui::ColorImage::from_rgba_unmultiplied([64, 64], &icon::rgba(64)),
            egui::TextureOptions::LINEAR,
        );
        let cfg = crate::auth::load_config();

        Self {
            shared,
            tx,
            logo,
            tray,
            page: Page::List,
            search_text: String::new(),
            seek_drag: None,
            mini: false,
            client_id_input: String::new(),
            solo_path_input: cfg.soloist_path.unwrap_or_default(),
            solo_key_input: cfg.soloist_key.unwrap_or_default(),
            icon_msg: None,
            appearance,
            edit_palette: palette,
            new_theme_name: String::new(),
            theme_msg: None,
            theme_list: theme::list_themes(),
            controls_w: 230.0,
            hwnd,
            banner: None,
            notice: None,
            prev_page: Page::List,
            transition: (0, Instant::now()),
            cover_anim: (String::new(), Instant::now()),
            lyrics: LyricsUi::default(),
            updater: crate::update::spawn(cc.egui_ctx.clone()),
            update_dismissed: None,
            update_auto: crate::update::load_settings().auto,
        }
    }

    /// Applies a new icon everywhere: window, tray and sidebar
    fn apply_icon(&mut self, ctx: &egui::Context) {
        let big = icon::rgba(64);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(
            egui::IconData {
                rgba: big.clone(),
                width: 64,
                height: 64,
            },
        ))));
        if let Some(t) = &self.tray {
            if let Ok(i) = tray_icon::Icon::from_rgba(icon::rgba(32), 32, 32) {
                let _ = t.set_icon(Some(i));
            }
        }
        self.logo = ctx.load_texture(
            "mintify-logo",
            egui::ColorImage::from_rgba_unmultiplied([64, 64], &big),
            egui::TextureOptions::LINEAR,
        );
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    fn set_mini(&mut self, ctx: &egui::Context, mini: bool) {
        self.mini = mini;
        if mini {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(400.0, 128.0)));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::Normal,
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1100.0, 720.0)));
        }
    }
}

fn context_uri(kind: &ViewKind) -> Option<String> {
    match kind {
        ViewKind::Playlist(id) => Some(format!("spotify:playlist:{id}")),
        ViewKind::Album(id) => Some(format!("spotify:album:{id}")),
        _ => None,
    }
}

/// Artists of a track, also for tracks where we only have the joined names
fn artist_list(t: &TrackInfo) -> Vec<ArtistRef> {
    if !t.artist_refs.is_empty() {
        return t.artist_refs.clone();
    }
    t.artists
        .split(", ")
        .filter(|n| !n.is_empty())
        .map(|n| ArtistRef {
            id: String::new(),
            name: n.to_string(),
        })
        .collect()
}

/// Text that works like a link: hand cursor and underline on hover
fn link_label(ui: &mut egui::Ui, text: &str, size: f32, color: Color32) -> egui::Response {
    let resp = ui
        .add(egui::Label::new(RichText::new(text).size(size).color(color)).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        let r = resp.rect;
        ui.painter()
            .hline(r.x_range(), r.bottom() - 1.0, egui::Stroke::new(1.0, color));
    }
    resp
}

/// Comma separated, clickable artist names. Returns the clicked artist.
fn artist_links(ui: &mut egui::Ui, t: &TrackInfo, size: f32) -> Option<ArtistRef> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        let clip = ui.max_rect().intersect(ui.clip_rect());
        ui.set_clip_rect(clip);
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, a) in artist_list(t).into_iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new(", ").size(size).color(theme::secondary()));
            }
            if link_label(ui, &a.name, size, theme::secondary()).clicked() {
                clicked = Some(a);
            }
        }
    });
    clicked
}

/// Heart for liking a track. Pops up briefly when the state changes.
fn heart_button(ui: &mut egui::Ui, key: &str, liked: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size * 1.5), Sense::click());
    let t = ui
        .ctx()
        .animate_bool_with_time(egui::Id::new(("heart", key)), liked, theme::anim(0.3));
    // 0 -> 1 -> 0 while the animation runs
    let pop = 4.0 * t * (1.0 - t);
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::anim(0.12));
    let (text, color) = if liked {
        ("♥", theme::accent())
    } else {
        ("♡", theme::secondary().lerp_to_gamma(theme::text(), hover))
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(size * (1.0 + 0.45 * pop + 0.08 * hover)),
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if liked {
            "Aus Lieblingssongs entfernen"
        } else {
            "Zu Lieblingssongs hinzufügen"
        })
}

/// Playlists the user may add tracks to
fn own_playlists(st: &State) -> Vec<crate::api::PlaylistInfo> {
    st.playlists
        .iter()
        .filter(|p| st.user_id.is_empty() || p.owner_id == st.user_id || p.collaborative)
        .cloned()
        .collect()
}

/// Playlist list for the "add to playlist" menus
fn playlist_picker(ui: &mut egui::Ui, st: &State, uri: &str, cmds: &mut Vec<Cmd>) {
    let lists = own_playlists(st);
    if lists.is_empty() {
        ui.label(RichText::new("Keine eigenen Playlists").color(theme::secondary()));
        return;
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for p in lists {
                if ui.button(&p.name).clicked() {
                    cmds.push(Cmd::AddToPlaylist(p.id.clone(), vec![uri.to_string()]));
                }
            }
        });
}

/// Right-click menu of a track
fn track_menu(ui: &mut egui::Ui, st: &State, t: &TrackInfo, cmds: &mut Vec<Cmd>, nav: &mut bool) {
    let liked = st.liked.contains(&t.uri);
    let like_text = if liked {
        "♥  Aus Lieblingssongs entfernen"
    } else {
        "♡  Zu Lieblingssongs hinzufügen"
    };
    if ui.button(like_text).clicked() {
        cmds.push(Cmd::SetLiked(t.uri.clone(), !liked));
    }
    ui.menu_button("+  Zur Playlist hinzufügen", |ui| {
        playlist_picker(ui, st, &t.uri, cmds);
    });
    ui.separator();
    for a in artist_list(t) {
        if ui.button(format!("👤  {}", a.name)).clicked() {
            cmds.push(Cmd::OpenArtist {
                id: a.id.clone(),
                name: a.name.clone(),
            });
            *nav = true;
        }
    }
    if let Some(album_id) = &t.album_id {
        if ui.button("💿  Zum Album").clicked() {
            cmds.push(Cmd::OpenAlbum(album_id.clone()));
            *nav = true;
        }
    }
    ui.separator();
    if ui.button("🔗  Link kopieren").clicked() {
        if let Some(id) = t.uri.strip_prefix("spotify:track:") {
            ui.ctx()
                .copy_text(format!("https://open.spotify.com/track/{id}"));
        }
    }
}

fn fmt_time(ms: u32) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Splits a lyrics line into rows that fit `width`
fn wrap_words(painter: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> Vec<String> {
    let measure = |s: &str| {
        painter
            .layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in text.split_whitespace() {
        let candidate = if row.is_empty() {
            word.to_string()
        } else {
            format!("{row} {word}")
        };
        if !row.is_empty() && measure(&candidate) > width {
            rows.push(std::mem::take(&mut row));
            row = word.to_string();
        } else {
            row = candidate;
        }
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

fn cover(ui: &mut egui::Ui, url: Option<&str>, size: f32) {
    cover_rounded(ui, url, size, 4.0);
}

fn cover_rounded(ui: &mut egui::Ui, url: Option<&str>, size: f32, radius: f32) {
    let size = Vec2::splat(size);
    match url {
        Some(u) => {
            ui.add(
                egui::Image::new(u.to_string())
                    .fit_to_exact_size(size)
                    .corner_radius(radius),
            );
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter()
                .rect_filled(rect, radius, theme::surface_hover());
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional(size.y * 0.4),
                theme::secondary(),
            );
        }
    }
}

/// Round icon button without a frame
fn icon_button(ui: &mut egui::Ui, text: &str, size: f32, active: bool) -> egui::Response {
    let color = if active {
        theme::accent()
    } else {
        theme::text()
    };
    ui.add(egui::Button::new(RichText::new(text).size(size).color(color)).frame(false))
}

fn play_button(ui: &mut egui::Ui, playing: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let ctx = ui.ctx().clone();
    let hover =
        ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::anim(0.12));
    // 0 = play triangle, 1 = pause bars, morphs in between
    let m = ctx.animate_bool_with_time(resp.id.with("morph"), playing, theme::anim(0.2));
    let fill = theme::accent().lerp_to_gamma(theme::accent_hover(), hover);
    let radius = size / 2.0 * (1.0 + 0.05 * hover);
    ui.painter().circle_filled(rect.center(), radius, fill);
    let c = rect.center();
    let r = size * 0.22;
    // triangle cut into two quads, so each half can turn into one bar
    let play_l = [(-0.6, -1.0), (0.2, -0.55), (0.2, 0.55), (-0.6, 1.0)];
    let play_r = [(0.2, -0.55), (1.0, 0.0), (1.0, 0.0), (0.2, 0.55)];
    let pause_l = [(-0.62, -0.85), (-0.18, -0.85), (-0.18, 0.85), (-0.62, 0.85)];
    let pause_r = [(0.18, -0.85), (0.62, -0.85), (0.62, 0.85), (0.18, 0.85)];
    for (a, b) in [(play_l, pause_l), (play_r, pause_r)] {
        let pts: Vec<egui::Pos2> = a
            .iter()
            .zip(b.iter())
            .map(|(p, q)| {
                let x = p.0 + (q.0 - p.0) * m;
                let y = p.1 + (q.1 - p.1) * m;
                c + egui::vec2(x * r, y * r)
            })
            .collect();
        ui.painter().add(egui::Shape::convex_polygon(
            pts,
            theme::on_accent(),
            egui::Stroke::NONE,
        ));
    }
    resp.on_hover_text(if playing { "Pause" } else { "Abspielen" })
}

impl eframe::App for MintifyApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // close -> minimize to tray
        if ctx.input(|i| i.viewport().close_requested()) && self.tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::hide_window(self.hwnd, ctx);
        }
        // nothing to draw while hidden in the tray (saves CPU during playback)
        if tray::is_hidden(self.hwnd) {
            return;
        }

        let shared = self.shared.clone();
        let st = shared.lock().unwrap();
        if st.playing {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        crate::taskbar::set_playing(st.playing);

        match &st.status {
            Status::Setup => {
                egui::CentralPanel::default().show(ctx, |ui| self.setup_screen(ui));
                return;
            }
            Status::LoggingIn => {
                egui::CentralPanel::default().show(ctx, |ui| self.login_screen(ui, None));
                return;
            }
            Status::Error(msg) => {
                let msg = msg.clone();
                egui::CentralPanel::default().show(ctx, |ui| self.login_screen(ui, Some(&msg)));
                return;
            }
            Status::LoggedOut => {
                egui::CentralPanel::default().show(ctx, |ui| self.logged_out_screen(ui));
                return;
            }
            Status::Ready => {}
        }

        if self.mini {
            egui::CentralPanel::default().show(ctx, |ui| self.mini_player(ui, ctx, &st));
            return;
        }

        let mut dismiss_error = false;
        let mut dismiss_notice = false;
        let layout = self.appearance.layout.clone();
        let player_panel = if layout.player_top {
            egui::TopBottomPanel::top("player")
        } else {
            egui::TopBottomPanel::bottom("player")
        };
        player_panel
            .exact_height(92.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::panel())
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| self.player_bar(ui, ctx, &st));

        let side_panel = if layout.sidebar_right {
            egui::SidePanel::right("sidebar")
        } else {
            egui::SidePanel::left("sidebar")
        };
        side_panel
            .exact_width(layout.sidebar_width.clamp(160.0, 420.0))
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::panel())
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| self.sidebar(ui, &st));

        // fade + slide in whenever the page or the opened list changes
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.page as u8).hash(&mut h);
            if self.page == Page::List {
                st.view.title.hash(&mut h);
                st.view.loading.hash(&mut h);
            }
            h.finish()
        };
        if key != self.transition.0 {
            self.transition = (key, Instant::now());
        }
        let fade_t = self.transition.1.elapsed().as_secs_f32() / theme::anim(0.22);
        let fade = theme::ease_out(fade_t);
        if fade_t < 1.0 {
            ctx.request_repaint();
        }
        let lyrics_page = self.page == Page::Lyrics;

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::window())
                    .inner_margin(egui::Margin::same(if lyrics_page { 0 } else { 20 })),
            )
            .show(ctx, |ui| {
                ui.multiply_opacity(fade);
                if lyrics_page {
                    self.lyrics_view(ui, ctx, &st);
                    return;
                }
                ui.add_space((1.0 - fade) * 14.0);
                // keep the banner for 8s, then clear it on its own
                let mut visible_error = None;
                if let Some(err) = &st.error {
                    match &self.banner {
                        Some((text, since)) if text == err => {
                            if since.elapsed() > Duration::from_secs(8) {
                                dismiss_error = true;
                            } else {
                                visible_error = Some(err.clone());
                                ctx.request_repaint_after(Duration::from_millis(500));
                            }
                        }
                        _ => {
                            self.banner = Some((err.clone(), Instant::now()));
                            visible_error = Some(err.clone());
                            ctx.request_repaint_after(Duration::from_millis(500));
                        }
                    }
                }
                // success messages: 3s
                let mut visible_notice = None;
                if let Some(text) = &st.notice {
                    match &self.notice {
                        Some((shown, since)) if shown == text => {
                            if since.elapsed() > Duration::from_secs(3) {
                                dismiss_notice = true;
                            } else {
                                visible_notice = Some(text.clone());
                                ctx.request_repaint_after(Duration::from_millis(500));
                            }
                        }
                        _ => {
                            self.notice = Some((text.clone(), Instant::now()));
                            visible_notice = Some(text.clone());
                            ctx.request_repaint_after(Duration::from_millis(500));
                        }
                    }
                }
                if let Some(text) = visible_notice {
                    ui.colored_label(theme::accent(), format!("✔ {text}"));
                    ui.add_space(6.0);
                }
                if let Some(err) = visible_error {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::danger(), format!("⚠ {err}"));
                        if ui.small_button("✕").clicked() {
                            dismiss_error = true;
                        }
                    });
                    ui.add_space(6.0);
                }
                match self.page {
                    Page::List => self.list_view(ui, &st),
                    Page::Search => self.search_view(ui, &st),
                    Page::Settings => self.settings_view(ui, ctx, &st),
                    Page::Lyrics => {}
                }
            });

        self.update_popup(ctx);

        drop(st);
        if dismiss_notice {
            self.notice = None;
            if let Ok(mut s) = self.shared.lock() {
                s.notice = None;
            }
        }
        if dismiss_error {
            self.banner = None;
            if let Ok(mut s) = self.shared.lock() {
                s.error = None;
            }
        }
    }
}

impl MintifyApp {
    fn setup_screen(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(72.0)));
            ui.label(
                RichText::new("Einmalige Einrichtung")
                    .size(26.0)
                    .strong()
                    .color(theme::accent()),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Für Playlists und Suche braucht Mintify eine eigene (kostenlose) Spotify-App.",
                )
                .color(theme::secondary()),
            );
        });
        ui.add_space(16.0);
        egui::Frame::new()
            .fill(theme::surface())
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.label(RichText::new("1.").strong().color(theme::accent()));
                ui.horizontal(|ui| {
                    ui.label("Öffne");
                    ui.hyperlink_to("developer.spotify.com/dashboard", "https://developer.spotify.com/dashboard");
                    ui.label("und melde dich mit deinem Spotify-Konto an.");
                });
                ui.add_space(8.0);
                ui.label(RichText::new("2.").strong().color(theme::accent()));
                ui.label("Klick auf „Create app“ und trag ein:");
                ui.label("   • App name: Mintify  (Beschreibung: beliebig)");
                ui.horizontal(|ui| {
                    ui.label("   • Redirect URI:");
                    ui.code(crate::auth::WEB_REDIRECT_URI);
                    if ui.small_button("📋 Kopieren").clicked() {
                        ui.ctx().copy_text(crate::auth::WEB_REDIRECT_URI.to_string());
                    }
                    ui.label("→ „Add“ klicken");
                });
                ui.label("   • Bei „Which API/SDKs are you planning to use?“: Web API anhaken");
                ui.label("   • Nutzungsbedingungen bestätigen und speichern");
                ui.add_space(8.0);
                ui.label(RichText::new("3.").strong().color(theme::accent()));
                ui.label("Öffne die App, kopiere die „Client ID“ und füg sie hier ein:");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.client_id_input)
                            .hint_text("Client ID (32 Zeichen)")
                            .desired_width(340.0),
                    );
                    let valid = self.client_id_input.trim().len() >= 20;
                    if ui
                        .add_enabled(valid, egui::Button::new(RichText::new("Speichern & verbinden").color(theme::accent())))
                        .clicked()
                    {
                        crate::auth::save_client_id(&self.client_id_input);
                        self.send(Cmd::Retry);
                    }
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Danach öffnet sich dein Browser zweimal: einmal für die Wiedergabe, einmal für deine App.")
                        .size(12.0)
                        .color(theme::secondary()),
                );
            });
    }

    fn login_screen(&self, ui: &mut egui::Ui, error: Option<&str>) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(96.0)));
            ui.add_space(8.0);
            ui.label(
                RichText::new("Mintify")
                    .size(32.0)
                    .strong()
                    .color(theme::accent()),
            );
            ui.add_space(12.0);
            match error {
                None => {
                    ui.spinner();
                    ui.label("Verbinde mit Spotify …");
                    ui.label(
                        RichText::new("Beim ersten Start öffnet sich dein Browser zur Anmeldung.")
                            .color(theme::secondary()),
                    );
                }
                Some(msg) => {
                    ui.colored_label(theme::danger(), msg);
                    ui.add_space(8.0);
                    if ui
                        .button(RichText::new("Neu anmelden").color(theme::accent()))
                        .clicked()
                    {
                        self.send(Cmd::Retry);
                    }
                    if ui.small_button("Client-ID neu eintragen").clicked() {
                        crate::auth::save_client_id("");
                        self.send(Cmd::Retry);
                    }
                }
            }
        });
    }

    fn logged_out_screen(&self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(96.0)));
            ui.add_space(8.0);
            ui.label(
                RichText::new("Mintify")
                    .size(32.0)
                    .strong()
                    .color(theme::accent()),
            );
            ui.add_space(12.0);
            ui.label("Du bist abgemeldet.");
            ui.label(
                RichText::new(
                    "Für ein anderes Konto melde dich vorher im Browser auf spotify.com ab.",
                )
                .color(theme::secondary()),
            );
            ui.add_space(10.0);
            if ui
                .button(
                    RichText::new("  Anmelden  ")
                        .size(16.0)
                        .color(theme::accent()),
                )
                .clicked()
            {
                self.send(Cmd::Retry);
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, st: &State) {
        ui.horizontal(|ui| {
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(32.0)));
            ui.label(
                RichText::new("Mintify")
                    .size(22.0)
                    .strong()
                    .color(theme::accent()),
            );
        });
        ui.add_space(14.0);

        let nav = |ui: &mut egui::Ui, text: &str, active: bool| {
            let color = if active {
                theme::text()
            } else {
                theme::secondary()
            };
            ui.add(egui::Button::new(RichText::new(text).size(15.0).color(color)).frame(false))
        };
        if nav(ui, "⚙  Einstellungen", self.page == Page::Settings).clicked() {
            self.page = Page::Settings;
        }
        if nav(ui, "🔍  Suchen", self.page == Page::Search).clicked() {
            self.page = Page::Search;
        }
        if nav(
            ui,
            "♥  Lieblingssongs",
            self.page == Page::List && st.view.kind == ViewKind::Liked,
        )
        .clicked()
        {
            self.page = Page::List;
            self.send(Cmd::OpenLiked);
        }

        ui.add_space(10.0);
        ui.separator();
        ui.label(
            RichText::new("DEINE PLAYLISTS")
                .size(11.0)
                .color(theme::secondary()),
        );
        ui.add_space(4.0);

        let bottom_reserved = 30.0;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - bottom_reserved)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !st.playlists_loaded {
                    ui.spinner();
                } else if st.playlists.is_empty() {
                    ui.label(RichText::new("Keine Playlists gefunden").color(theme::secondary()));
                }
                for p in &st.playlists {
                    let active =
                        self.page == Page::List && st.view.kind == ViewKind::Playlist(p.id.clone());
                    let resp = ui
                        .horizontal(|ui| {
                            cover(ui, p.cover.as_deref(), 36.0);
                            ui.vertical(|ui| {
                                let color = if active {
                                    theme::accent()
                                } else {
                                    theme::text()
                                };
                                ui.add(
                                    egui::Label::new(RichText::new(&p.name).color(color))
                                        .truncate(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&p.owner)
                                            .size(11.0)
                                            .color(theme::secondary()),
                                    )
                                    .truncate(),
                                );
                            });
                        })
                        .response
                        .interact(Sense::click());
                    let hover_t = ui.ctx().animate_bool_with_time(
                        egui::Id::new(("pl-hover", &p.id)),
                        resp.hovered(),
                        theme::anim(0.12),
                    );
                    if hover_t > 0.0 {
                        ui.painter().rect_filled(
                            resp.rect,
                            4.0,
                            Color32::from_white_alpha((10.0 * hover_t) as u8),
                        );
                    }
                    if resp.clicked() {
                        self.page = Page::List;
                        self.send(Cmd::OpenPlaylist(p.clone()));
                    }
                }
            });

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("👤 {}", st.user)).color(theme::secondary()));
                if ui.small_button("Abmelden").clicked() {
                    self.send(Cmd::Logout);
                }
            });
        });
    }

    fn list_view(&mut self, ui: &mut egui::Ui, st: &State) {
        let view = &st.view;
        if view.kind == ViewKind::Home {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(72.0)));
                let hello = if st.user.is_empty() {
                    "Hallo!".to_string()
                } else {
                    format!("Hallo {}!", st.user)
                };
                ui.label(RichText::new(hello).size(28.0).strong());
                ui.label(
                    RichText::new("Wähl links eine Playlist oder such nach einem Song.")
                        .color(theme::secondary()),
                );
            });
            return;
        }

        let is_artist = matches!(view.kind, ViewKind::Artist(_));
        ui.horizontal(|ui| {
            if view.kind == ViewKind::Liked {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(140.0), Sense::hover());
                ui.painter().rect_filled(rect, 6.0, theme::accent());
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "♥",
                    egui::FontId::proportional(56.0),
                    theme::on_accent(),
                );
            } else if is_artist {
                cover_rounded(ui, view.cover.as_deref(), 140.0, 70.0);
            } else {
                cover(ui, view.cover.as_deref(), 140.0);
            }
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(30.0);
                ui.label(RichText::new(&view.title).size(34.0).strong());
                let sub = if view.kind == ViewKind::Liked {
                    format!("{} Titel", view.tracks.len())
                } else {
                    view.subtitle.clone()
                };
                ui.label(RichText::new(sub).color(theme::secondary()));
                ui.add_space(8.0);
                if !view.tracks.is_empty() && play_button(ui, false, 48.0).clicked() {
                    self.send(Cmd::Play(view.tracks.clone(), 0, context_uri(&view.kind)));
                }
            });
        });
        ui.add_space(12.0);

        if view.loading {
            ui.spinner();
            return;
        }

        // albums and singles of an artist
        if !view.albums.is_empty() {
            ui.label(RichText::new("Alben & Singles").size(18.0).strong());
            ui.add_space(4.0);
            let mut open_album = None;
            egui::ScrollArea::horizontal()
                .id_salt("artist-albums")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for a in &view.albums {
                            let resp = ui
                                .vertical(|ui| {
                                    ui.set_width(130.0);
                                    cover(ui, a.cover.as_deref(), 130.0);
                                    ui.add(
                                        egui::Label::new(RichText::new(&a.name).strong())
                                            .truncate(),
                                    );
                                    ui.label(
                                        RichText::new(&a.info).size(12.0).color(theme::secondary()),
                                    );
                                })
                                .response
                                .interact(Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    resp.rect.expand(4.0),
                                    6.0,
                                    Color32::from_white_alpha(8),
                                );
                            }
                            if resp.clicked() {
                                open_album = Some(a.id.clone());
                            }
                            ui.add_space(8.0);
                        }
                    });
                });
            if let Some(id) = open_album {
                self.send(Cmd::OpenAlbum(id));
            }
            ui.add_space(10.0);
            if !view.tracks.is_empty() {
                ui.label(RichText::new("Beliebt").size(18.0).strong());
                ui.add_space(4.0);
            }
        }

        let tracks = view.tracks.clone();
        let ctx_uri = context_uri(&view.kind);
        self.track_table(ui, st, &tracks, ctx_uri);
    }

    fn search_view(&mut self, ui: &mut egui::Ui, st: &State) {
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.search_text)
                    .hint_text("Was willst du hören?")
                    .desired_width(420.0)
                    .font(egui::TextStyle::Heading),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (enter || ui.button("Suchen").clicked()) && !self.search_text.trim().is_empty() {
                self.send(Cmd::Search(self.search_text.trim().to_string()));
            }
            if st.searching {
                ui.spinner();
            }
        });
        ui.add_space(12.0);
        let results = st.search_results.clone();
        if results.is_empty() && !st.searching {
            ui.label(RichText::new("Noch keine Ergebnisse.").color(theme::secondary()));
            return;
        }
        self.track_table(ui, st, &results, None);
    }

    fn track_table(
        &mut self,
        ui: &mut egui::Ui,
        st: &State,
        tracks: &[TrackInfo],
        context: Option<String>,
    ) {
        let current_uri = st.now.as_ref().map(|t| t.uri.as_str());
        let layout = self.appearance.layout.clone();
        let row_h = layout.row_height.clamp(32.0, 80.0);
        let cover_size = (row_h - 12.0).max(20.0);
        let cover_w = if layout.show_covers {
            cover_size + 8.0
        } else {
            0.0
        };

        // header
        let total_w = ui.available_width();
        let (w_num, w_dur) = (36.0, 60.0);
        let w_album = if layout.show_album_column {
            (total_w * 0.28).min(320.0)
        } else {
            0.0
        };
        let w_heart = 30.0;
        let w_title = total_w - w_num - w_heart - w_dur - w_album - 24.0;
        ui.horizontal(|ui| {
            ui.add_sized(
                [w_num, 18.0],
                egui::Label::new(RichText::new("#").color(theme::secondary())),
            );
            ui.add_sized(
                [w_title, 18.0],
                egui::Label::new(RichText::new("Titel").color(theme::secondary()))
                    .halign(Align::LEFT),
            );
            if layout.show_album_column {
                ui.add_sized(
                    [w_album, 18.0],
                    egui::Label::new(RichText::new("Album").color(theme::secondary()))
                        .halign(Align::LEFT),
                );
            }
            ui.add_space(w_heart);
            ui.add_sized(
                [w_dur, 18.0],
                egui::Label::new(RichText::new("⏱").color(theme::secondary())),
            );
        });
        ui.separator();

        let mut play: Option<usize> = None;
        let mut cmds: Vec<Cmd> = Vec::new();
        let mut nav = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, row_h, tracks.len(), |ui, range| {
                for i in range {
                    let t = &tracks[i];
                    let is_current = current_uri == Some(t.uri.as_str());
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(total_w - 12.0, row_h), Sense::click());
                    let row_hover = ui.rect_contains_pointer(rect);
                    let liked = st.liked.contains(&t.uri);
                    let hover_t = ui.ctx().animate_bool_with_time(
                        egui::Id::new(("row", &t.uri, i)),
                        row_hover,
                        theme::anim(0.12),
                    );
                    if hover_t > 0.0 {
                        ui.painter().rect_filled(
                            rect,
                            4.0,
                            theme::surface_hover().gamma_multiply(hover_t),
                        );
                    }
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rect.shrink2(egui::vec2(0.0, 4.0)))
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    let name_color = if is_current {
                        theme::accent()
                    } else {
                        theme::text()
                    };
                    let num = if row_hover {
                        "▶".to_string()
                    } else if is_current && st.playing {
                        "♫".to_string()
                    } else {
                        (i + 1).to_string()
                    };
                    child.add_sized(
                        [w_num, row_h - 8.0],
                        egui::Label::new(RichText::new(num).color(if is_current {
                            theme::accent()
                        } else {
                            theme::secondary()
                        })),
                    );
                    if layout.show_covers {
                        cover(&mut child, t.cover_small.as_deref(), cover_size);
                    }
                    child.allocate_ui_with_layout(
                        egui::vec2(w_title - cover_w, row_h - 8.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(&t.name).color(name_color))
                                    .truncate(),
                            );
                            if let Some(a) = artist_links(ui, t, 12.0) {
                                cmds.push(Cmd::OpenArtist {
                                    id: a.id,
                                    name: a.name,
                                });
                                nav = true;
                            }
                        },
                    );
                    if layout.show_album_column {
                        child.allocate_ui_with_layout(
                            egui::vec2(w_album, row_h - 8.0),
                            Layout::left_to_right(Align::Center),
                            |ui| match &t.album_id {
                                Some(id) => {
                                    let clip = ui.max_rect().intersect(ui.clip_rect());
                                    ui.set_clip_rect(clip);
                                    if link_label(ui, &t.album, 14.0, theme::secondary()).clicked()
                                    {
                                        cmds.push(Cmd::OpenAlbum(id.clone()));
                                        nav = true;
                                    }
                                }
                                None => {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&t.album).color(theme::secondary()),
                                        )
                                        .truncate(),
                                    );
                                }
                            },
                        );
                    }
                    // heart: always visible when liked, otherwise on hover
                    child.allocate_ui_with_layout(
                        egui::vec2(w_heart, row_h - 8.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if (liked || row_hover)
                                && heart_button(ui, &t.uri, liked, 16.0).clicked()
                            {
                                cmds.push(Cmd::SetLiked(t.uri.clone(), !liked));
                            }
                        },
                    );
                    child.add_sized(
                        [w_dur, row_h - 8.0],
                        egui::Label::new(
                            RichText::new(fmt_time(t.duration_ms)).color(theme::secondary()),
                        ),
                    );
                    // double click on the row or click on the ▶ plays the track
                    let on_number = ui.input(|inp| {
                        inp.pointer
                            .interact_pos()
                            .is_some_and(|p| p.x < rect.left() + w_num)
                    });
                    if resp.double_clicked() || (resp.clicked() && on_number) {
                        play = Some(i);
                    }
                    resp.context_menu(|ui| track_menu(ui, st, t, &mut cmds, &mut nav));
                }
            });
        if let Some(i) = play {
            self.send(Cmd::Play(tracks.to_vec(), i, context));
        }
        for c in cmds {
            self.send(c);
        }
        if nav {
            self.page = Page::List;
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, st: &State, big: bool) {
        let s = if big { 18.0 } else { 16.0 };
        if icon_button(ui, "🔀", s, st.shuffle)
            .on_hover_text("Zufallswiedergabe")
            .clicked()
        {
            self.send(Cmd::ToggleShuffle);
        }
        if icon_button(ui, "⏮", s + 2.0, false).clicked() {
            self.send(Cmd::Prev);
        }
        if play_button(ui, st.playing, if big { 36.0 } else { 32.0 }).clicked() {
            self.send(Cmd::TogglePause);
        }
        if icon_button(ui, "⏭", s + 2.0, false).clicked() {
            self.send(Cmd::Next);
        }
        let (rep, tip) = match st.repeat {
            Repeat::Off => ("🔁", "Wiederholen: aus"),
            Repeat::All => ("🔁", "Wiederholen: alle"),
            Repeat::One => ("🔂", "Wiederholen: diesen Titel"),
        };
        if icon_button(ui, rep, s, st.repeat != Repeat::Off)
            .on_hover_text(tip)
            .clicked()
        {
            self.send(Cmd::CycleRepeat);
        }
    }

    fn progress(&mut self, ui: &mut egui::Ui, st: &State, width: f32) {
        let dur = st.now.as_ref().map(|t| t.duration_ms).unwrap_or(0) as f32;
        let mut pos = self.seek_drag.unwrap_or(st.position_ms() as f32);
        ui.label(
            RichText::new(fmt_time(pos as u32))
                .size(11.0)
                .color(theme::secondary()),
        );
        ui.spacing_mut().slider_width = (width - 90.0).max(60.0);
        let resp = ui.add(
            egui::Slider::new(&mut pos, 0.0..=dur.max(1.0))
                .show_value(false)
                .trailing_fill(true),
        );
        if resp.dragged() {
            self.seek_drag = Some(pos);
        }
        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
            self.send(Cmd::Seek(pos as u32));
            self.seek_drag = None;
        }
        ui.label(
            RichText::new(fmt_time(dur as u32))
                .size(11.0)
                .color(theme::secondary()),
        );
    }

    fn player_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, st: &State) {
        // fixed columns: track left (30%), controls center (40%), volume right (30%)
        let r = ui.max_rect();
        let w = r.width();
        let (lw, cw) = (w * 0.3, w * 0.4);
        let left = egui::Rect::from_min_size(r.min, egui::vec2(lw, r.height()));
        let center =
            egui::Rect::from_min_size(r.min + egui::vec2(lw, 0.0), egui::vec2(cw, r.height()));
        let right = egui::Rect::from_min_size(
            r.min + egui::vec2(lw + cw, 0.0),
            egui::vec2(w - lw - cw, r.height()),
        );
        let align = self.appearance.layout.controls_align.clone();

        // left: current track
        let mut lui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if st.solo != SoloStatus::Ready {
            let text = match &st.solo {
                SoloStatus::Starting => "⏳ Player startet …".to_string(),
                SoloStatus::Installing => "⬇ Lade Spotify-Player herunter …".to_string(),
                SoloStatus::NeedsPairing => "⚠ Einmal koppeln nötig".to_string(),
                SoloStatus::NotConfigured(m) | SoloStatus::Error(m) => format!("⚠ {m}"),
                SoloStatus::Ready => String::new(),
            };
            if lui
                .add(egui::Button::new(RichText::new(text).color(theme::warning())).frame(false))
                .on_hover_text("Zu den Einstellungen")
                .clicked()
            {
                self.page = Page::Settings;
            }
        } else if let Some(t) = &st.now {
            let mut cmds: Vec<Cmd> = Vec::new();
            let mut nav = false;
            // new song: cover and title fade in
            if self.cover_anim.0 != t.uri {
                self.cover_anim = (t.uri.clone(), Instant::now());
            }
            let ct = self.cover_anim.1.elapsed().as_secs_f32() / theme::anim(0.35);
            if ct < 1.0 {
                ctx.request_repaint();
            }
            lui.multiply_opacity(theme::ease_out(ct));
            cover(
                &mut lui,
                t.cover_small.as_deref().or(t.cover.as_deref()),
                56.0,
            );
            // text gets what's left after cover and the two buttons
            let text_w = (left.width() - 56.0 - 90.0).max(60.0);
            lui.allocate_ui_with_layout(
                egui::vec2(text_w, 56.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add_space(8.0);
                    let clip = ui.max_rect().intersect(ui.clip_rect());
                    ui.set_clip_rect(clip);
                    match &t.album_id {
                        Some(id) => {
                            let title = link_label(ui, &t.name, 14.0, theme::text())
                                .on_hover_text("Zum Album");
                            if title.clicked() {
                                cmds.push(Cmd::OpenAlbum(id.clone()));
                                nav = true;
                            }
                        }
                        None => {
                            ui.add(egui::Label::new(RichText::new(&t.name).strong()).truncate());
                        }
                    }
                    if let Some(a) = artist_links(ui, t, 12.0) {
                        cmds.push(Cmd::OpenArtist {
                            id: a.id,
                            name: a.name,
                        });
                        nav = true;
                    }
                },
            );
            let liked = st.liked.contains(&t.uri);
            if heart_button(&mut lui, &t.uri, liked, 18.0).clicked() {
                cmds.push(Cmd::SetLiked(t.uri.clone(), !liked));
            }
            lui.menu_button(
                RichText::new("+").size(18.0).color(theme::secondary()),
                |ui| {
                    ui.label(RichText::new("Zur Playlist hinzufügen").strong());
                    ui.separator();
                    playlist_picker(ui, st, &t.uri, &mut cmds);
                },
            )
            .response
            .on_hover_text("Zur Playlist hinzufügen");
            for c in cmds {
                self.send(c);
            }
            if nav {
                self.page = Page::List;
                if self.mini {
                    self.set_mini(ctx, false);
                }
            }
        }

        // center: controls + progress, aligned together
        let cell_layout = match align.as_str() {
            "left" => Layout::top_down(Align::Min),
            "right" => Layout::top_down(Align::Max),
            _ => Layout::top_down(Align::Center),
        };
        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(center).layout(cell_layout));
        cui.add_space(2.0);
        let bar_w = self
            .appearance
            .layout
            .progress_width
            .clamp(200.0, 1200.0)
            .min(cw);
        // controls as a block with measured width so it aligns properly
        let (crect, _) = cui.allocate_exact_size(egui::vec2(self.controls_w, 40.0), Sense::hover());
        let mut ctrl = cui.new_child(
            egui::UiBuilder::new()
                .max_rect(crect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        self.controls(&mut ctrl, st, true);
        let used = ctrl.min_rect().width();
        if (used - self.controls_w).abs() > 1.0 {
            self.controls_w = used;
            ctx.request_repaint();
        }
        // fixed width progress bar, same alignment as the controls
        let (bar_rect, _) = cui.allocate_exact_size(egui::vec2(bar_w, 22.0), Sense::hover());
        let mut bui = cui.new_child(
            egui::UiBuilder::new()
                .max_rect(bar_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        self.progress(&mut bui, st, bar_w);

        // right: volume + mini player
        let mut rui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right)
                .layout(Layout::right_to_left(Align::Center)),
        );
        if rui
            .add(egui::Button::new(
                RichText::new("Mini").size(12.0).color(theme::text()),
            ))
            .on_hover_text("Mini-Player")
            .clicked()
        {
            self.set_mini(ctx, true);
        }
        let on_lyrics = self.page == Page::Lyrics;
        let lyrics_color = if on_lyrics {
            theme::accent()
        } else {
            theme::text()
        };
        if rui
            .add(
                egui::Button::new(RichText::new("Lyrics").size(12.0).color(lyrics_color))
                    .selected(on_lyrics),
            )
            .on_hover_text("Songtext")
            .clicked()
        {
            self.toggle_lyrics();
        }
        let mut vol = st.volume as f32;
        rui.spacing_mut().slider_width = 110.0;
        let resp = rui.add(
            egui::Slider::new(&mut vol, 0.0..=100.0)
                .show_value(false)
                .trailing_fill(true),
        );
        if resp.changed() {
            self.send(Cmd::Volume(vol as u8));
        }
        rui.label(RichText::new(if vol < 1.0 { "🔇" } else { "🔊" }).color(theme::secondary()));

        // claim the space in the panel
        ui.allocate_rect(r, Sense::hover());
    }

    /// "Update available" window
    fn update_popup(&mut self, ctx: &egui::Context) {
        use crate::update::{Phase, UpdateCmd};
        let (release, phase) = match self.updater.state.lock() {
            Ok(s) => (s.available.clone(), s.phase.clone()),
            Err(_) => return,
        };
        let Some(r) = release else { return };
        if self.update_dismissed.as_deref() == Some(r.version.as_str()) {
            return;
        }
        let mut cmd = None;
        let mut later = false;
        egui::Window::new("Update verfügbar")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("Mintify {} ist da", r.version))
                        .size(20.0)
                        .strong()
                        .color(theme::accent()),
                );
                ui.label(
                    RichText::new(format!("Installiert: {}", crate::update::CURRENT))
                        .color(theme::secondary()),
                );
                if !r.notes.is_empty() {
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .show(ui, |ui| {
                            ui.label(&r.notes);
                        });
                }
                ui.add_space(10.0);
                match &phase {
                    Phase::Downloading(p) => {
                        ui.add(
                            egui::ProgressBar::new(*p)
                                .show_percentage()
                                .text("Lade Update herunter …"),
                        );
                        ui.label(
                            RichText::new("Mintify startet danach automatisch neu.")
                                .size(12.0)
                                .color(theme::secondary()),
                        );
                    }
                    _ => {
                        if let Phase::Error(e) = &phase {
                            ui.colored_label(theme::danger(), e);
                        }
                        ui.horizontal(|ui| {
                            let label = if r.installer.is_some() {
                                "Jetzt aktualisieren"
                            } else {
                                "Zur Download-Seite"
                            };
                            if ui
                                .button(RichText::new(label).color(theme::accent()))
                                .clicked()
                            {
                                cmd = Some(UpdateCmd::Install);
                            }
                            if ui.button("Später").clicked() {
                                later = true;
                            }
                            if ui
                                .button(RichText::new("Überspringen").color(theme::secondary()))
                                .on_hover_text("Erst bei der nächsten Version wieder fragen")
                                .clicked()
                            {
                                cmd = Some(UpdateCmd::Skip(r.version.clone()));
                            }
                        });
                    }
                }
            });
        if later {
            self.update_dismissed = Some(r.version.clone());
        }
        if let Some(c) = cmd {
            self.updater.send(c);
        }
    }

    fn toggle_lyrics(&mut self) {
        if self.page == Page::Lyrics {
            self.page = self.prev_page;
        } else {
            self.prev_page = self.page;
            self.page = Page::Lyrics;
        }
    }

    /// Lyrics page: blurred cover in the background, active line lit up and
    /// filled from left to right, smooth scrolling to the current line.
    fn lyrics_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, st: &State) {
        let rect = ui.max_rect();
        ui.set_clip_rect(rect);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(12, 14, 13));

        let Some(t) = st.now.clone() else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Gerade läuft nichts",
                egui::FontId::proportional(22.0),
                Color32::from_white_alpha(160),
            );
            return;
        };

        // background: the smallest cover stretched over everything. Linear
        // filtering on a 64px image looks like a soft blur and costs nothing.
        if let Some(url) = t.cover_small.as_deref().or(t.cover.as_deref()) {
            let fade =
                theme::ease_out(self.cover_anim.1.elapsed().as_secs_f32() / theme::anim(0.6));
            let side = rect.width().max(rect.height()) * 1.25;
            let square = egui::Rect::from_center_size(rect.center(), Vec2::splat(side));
            egui::Image::new(url.to_string())
                .tint(Color32::from_white_alpha((255.0 * fade) as u8))
                .paint_at(ui, square);
        }
        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(150));
        // darker towards the bottom, so the text stays readable
        let mut mesh = egui::Mesh::default();
        let clear = Color32::TRANSPARENT;
        let dark = Color32::from_black_alpha(120);
        mesh.colored_vertex(rect.left_top(), clear);
        mesh.colored_vertex(rect.right_top(), clear);
        mesh.colored_vertex(rect.right_bottom(), dark);
        mesh.colored_vertex(rect.left_bottom(), dark);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));

        // song in the corner
        painter.text(
            rect.left_top() + egui::vec2(28.0, 24.0),
            egui::Align2::LEFT_TOP,
            &t.name,
            egui::FontId::proportional(18.0),
            Color32::from_white_alpha(230),
        );
        painter.text(
            rect.left_top() + egui::vec2(28.0, 48.0),
            egui::Align2::LEFT_TOP,
            &t.artists,
            egui::FontId::proportional(14.0),
            Color32::from_white_alpha(150),
        );

        // load the lyrics for the current song (once)
        let state = st.lyrics.as_ref().filter(|l| l.uri == t.uri);
        if state.is_none() && !t.name.is_empty() && self.lyrics.requested != t.uri {
            self.lyrics.requested = t.uri.clone();
            self.lyrics.scroll = 0.0;
            self.lyrics.user_offset = 0.0;
            self.lyrics.rows = None;
            self.send(Cmd::Lyrics(t.clone()));
        }
        let message = |text: &str| {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(24.0),
                Color32::from_white_alpha(190),
            );
        };
        let lines = match state.and_then(|l| l.data.as_ref()) {
            None => {
                ui.put(
                    egui::Rect::from_center_size(rect.center(), Vec2::splat(32.0)),
                    egui::Spinner::new().size(32.0).color(Color32::WHITE),
                );
                return;
            }
            Some(crate::lyrics::Lyrics::NotFound) => {
                message("Für diesen Song gibt es keine Lyrics.");
                return;
            }
            Some(crate::lyrics::Lyrics::Instrumental) => {
                message("♪  Instrumental");
                return;
            }
            Some(crate::lyrics::Lyrics::Plain(text)) => {
                self.plain_lyrics(ui, rect, text);
                return;
            }
            Some(crate::lyrics::Lyrics::Synced(lines)) => lines,
        };

        // layout: one column, max 760px, word-wrapped by hand so every
        // visual row is its own galley (needed for the fill effect)
        let font = egui::FontId::proportional(30.0);
        let row_h = 40.0;
        let gap = 18.0;
        let width = (rect.width() - 100.0).clamp(200.0, 760.0);
        let left = rect.left() + ((rect.width() - width) / 2.0).max(40.0);
        let up_to_date = matches!(&self.lyrics.rows, Some((uri, w, _)) if *uri == t.uri && (*w - width).abs() < 1.0);
        if !up_to_date {
            let rows = lines
                .iter()
                .map(|l| wrap_words(&painter, &l.text, &font, width))
                .collect();
            self.lyrics.rows = Some((t.uri.clone(), width, rows));
        }
        let rows = &self.lyrics.rows.as_ref().unwrap().2;

        // y position of every line
        let mut tops = Vec::with_capacity(lines.len());
        let mut y = 0.0;
        for (i, l) in lines.iter().enumerate() {
            tops.push(y);
            y += if l.text.is_empty() {
                row_h
            } else {
                rows[i].len() as f32 * row_h
            } + gap;
        }

        // which line is sung right now
        let pos = st.position_ms().saturating_add(150);
        let active = lines.iter().rposition(|l| l.time_ms <= pos);
        let progress = |i: usize| -> f32 {
            let start = lines[i].time_ms as f32;
            let end = lines
                .get(i + 1)
                .map(|n| n.time_ms as f32)
                .unwrap_or(start + 4000.0);
            ((pos as f32 - start) / (end - start).max(1.0)).clamp(0.0, 1.0)
        };

        // smooth scroll: active line sits at ~35% of the height
        let target = active.map(|i| tops[i]).unwrap_or(0.0) - rect.height() * 0.35 + 70.0;
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        let follow = if theme::animations_on() {
            1.0 - (-dt * 7.0 * theme::anim(1.0).recip()).exp()
        } else {
            1.0
        };
        self.lyrics.scroll += (target - self.lyrics.scroll) * follow;

        // mouse wheel: scroll freely, snaps back 3s after the last scroll
        if ui.rect_contains_pointer(rect) {
            let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 {
                self.lyrics.user_offset -= wheel;
                self.lyrics.user_at = Some(Instant::now());
            }
        }
        let idle = self
            .lyrics
            .user_at
            .map_or(true, |at| at.elapsed() > Duration::from_secs(3));
        if idle {
            self.lyrics.user_offset *= 1.0 - follow;
        }
        let moving =
            (target - self.lyrics.scroll).abs() > 0.5 || self.lyrics.user_offset.abs() > 0.5;
        if st.playing || moving {
            // smooth fill and scrolling, only while this page is open
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        let scroll = self.lyrics.scroll + self.lyrics.user_offset;

        let mut seek = None;
        for (i, line) in lines.iter().enumerate() {
            let top = rect.top() + 90.0 + tops[i] - scroll;
            let height = if line.text.is_empty() {
                row_h
            } else {
                rows[i].len() as f32 * row_h
            };
            if top + height < rect.top() || top > rect.bottom() {
                continue;
            }
            let is_active = active == Some(i);
            let a = ctx.animate_bool_with_time(
                egui::Id::new(("lyric", &t.uri, i)),
                is_active,
                theme::anim(0.35),
            );
            let line_rect = egui::Rect::from_min_size(
                egui::pos2(left - 12.0, top - 6.0),
                egui::vec2(width + 24.0, height + 12.0),
            );
            let resp = ui
                .interact(line_rect, egui::Id::new(("lyric-click", i)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.hovered() && !line.text.is_empty() {
                painter.rect_filled(line_rect, 8.0, Color32::from_white_alpha(10));
            }
            if resp.clicked() {
                seek = Some(line.time_ms);
            }

            // break: three dots that fill up and breathe
            if line.text.is_empty() {
                if a < 0.01 {
                    continue;
                }
                let p = if is_active { progress(i) } else { 1.0 };
                let breathe = 1.0 + 0.12 * (ctx.input(|i| i.time) as f32 * 3.0).sin();
                for d in 0..3 {
                    let lit = ((p * 3.0) - d as f32).clamp(0.0, 1.0);
                    let alpha = (60.0 + 195.0 * lit) * a;
                    painter.circle_filled(
                        egui::pos2(left + 8.0 + d as f32 * 22.0, top + row_h / 2.0),
                        6.0 * breathe * a.max(0.3),
                        Color32::from_white_alpha(alpha as u8),
                    );
                }
                continue;
            }

            // dim the further away a line is, past lines a bit brighter than coming ones
            let distance = active.map_or(3.0, |act| (i as f32 - act as f32).abs());
            let depth = (1.0 - distance * 0.1).clamp(0.4, 1.0);
            let past = active.is_some_and(|act| i < act);
            let rest = if past { 0.42 } else { 0.32 } * depth;
            let base_alpha = rest + (0.5 - rest) * a;
            let base = Color32::from_white_alpha((255.0 * base_alpha) as u8);
            // a bit of slide to the right while the line is active
            let x = left + 6.0 * a;

            let galleys: Vec<_> = rows[i]
                .iter()
                .map(|r| painter.layout_no_wrap(r.clone(), font.clone(), Color32::PLACEHOLDER))
                .collect();
            for (r, g) in galleys.iter().enumerate() {
                painter.galley(egui::pos2(x, top + r as f32 * row_h), g.clone(), base);
            }
            // fill from left to right over the line's duration, soft front edge
            if a > 0.0 {
                let total: f32 = galleys.iter().map(|g| g.size().x).sum();
                let p = if is_active { progress(i) } else { 1.0 };
                let mut fill = total * p;
                let bright = Color32::from_white_alpha((255.0 * a) as u8);
                let soft = Color32::from_white_alpha((110.0 * a) as u8);
                for (r, g) in galleys.iter().enumerate() {
                    let w = g.size().x;
                    let row_top = top + r as f32 * row_h;
                    let lit = fill.clamp(0.0, w);
                    let clip = |to: f32| {
                        egui::Rect::from_min_max(
                            egui::pos2(x - 2.0, row_top - 4.0),
                            egui::pos2(x + to, row_top + row_h),
                        )
                    };
                    if lit < w && fill > -14.0 {
                        painter
                            .with_clip_rect(clip((lit + 14.0).min(w + 2.0)).intersect(rect))
                            .galley(egui::pos2(x, row_top), g.clone(), soft);
                    }
                    if lit > 0.0 {
                        painter.with_clip_rect(clip(lit).intersect(rect)).galley(
                            egui::pos2(x, row_top),
                            g.clone(),
                            bright,
                        );
                    }
                    fill -= w;
                }
            }
        }
        if let Some(ms) = seek {
            self.lyrics.user_offset = 0.0;
            self.lyrics.user_at = None;
            self.send(Cmd::Seek(ms));
        }

        if active.is_none() || lines.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// Lyrics without timestamps: just a scrollable text
    fn plain_lyrics(&mut self, ui: &mut egui::Ui, rect: egui::Rect, text: &[String]) {
        let width = (rect.width() - 100.0).clamp(200.0, 760.0);
        let inner = egui::Rect::from_min_max(
            egui::pos2(rect.center().x - width / 2.0, rect.top() + 90.0),
            rect.right_bottom() - egui::vec2(0.0, 10.0),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::LEFT)),
        );
        child.label(
            RichText::new("Nicht synchronisiert")
                .size(12.0)
                .color(Color32::from_white_alpha(130)),
        );
        child.add_space(8.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                for line in text {
                    if line.is_empty() {
                        ui.add_space(16.0);
                    } else {
                        ui.label(
                            RichText::new(line)
                                .size(24.0)
                                .color(Color32::from_white_alpha(220)),
                        );
                    }
                }
                ui.add_space(40.0);
            });
    }

    fn mini_player(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, st: &State) {
        ui.horizontal(|ui| {
            let t = st.now.as_ref();
            cover(
                ui,
                t.and_then(|t| t.cover_small.as_deref().or(t.cover.as_deref())),
                72.0,
            );
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width() - 30.0);
                        let (name, artist) = t
                            .map(|t| (t.name.as_str(), t.artists.as_str()))
                            .unwrap_or(("Nichts läuft", ""));
                        ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                        ui.add(
                            egui::Label::new(
                                RichText::new(artist).size(12.0).color(theme::secondary()),
                            )
                            .truncate(),
                        );
                    });
                    if ui
                        .button(RichText::new("Groß").size(12.0))
                        .on_hover_text("Großes Fenster")
                        .clicked()
                    {
                        self.set_mini(ctx, false);
                    }
                });
                ui.horizontal(|ui| self.controls(ui, st, false));
                let w = ui.available_width();
                ui.horizontal(|ui| self.progress(ui, st, w));
            });
        });
    }
}

impl MintifyApp {
    fn settings_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, st: &State) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.label(RichText::new("Einstellungen").size(30.0).strong());
            ui.add_space(12.0);

            section(ui, "Konto", |ui| {
                ui.horizontal(|ui| {
                    let name = if st.user.is_empty() { "Spotify" } else { st.user.as_str() };
                    ui.label(RichText::new(format!("👤 Angemeldet als {name}")).color(theme::text()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button(RichText::new("Abmelden").color(theme::danger()))
                            .clicked()
                        {
                            self.send(Cmd::Logout);
                        }
                    });
                });
                ui.label(
                    RichText::new("Löscht die gespeicherte Anmeldung auf diesem PC.")
                        .color(theme::secondary()),
                );
            });
            ui.add_space(12.0);

            // Playback
            section(ui, "Wiedergabe (Spotify Soloist)", |ui| {
                let (color, text) = match &st.solo {
                    SoloStatus::Ready => (theme::accent(), "✔ Bereit – Mintify spielt selbst ab".to_string()),
                    SoloStatus::Starting => (theme::secondary(), "⏳ Startet …".to_string()),
                    SoloStatus::Installing => (theme::secondary(), "⬇ Lade den offiziellen Spotify-Player herunter …".to_string()),
                    SoloStatus::NeedsPairing => (
                        theme::warning(),
                        "⚠ Einmalig koppeln: Öffne Spotify (Handy oder PC), spiel kurz etwas und wähle unter Geräte „Mintify“. Danach merkt sich Mintify das.".to_string(),
                    ),
                    SoloStatus::NotConfigured(m) => (theme::warning(), format!("⚠ {m}")),
                    SoloStatus::Error(m) => (theme::danger(), format!("✖ {m}")),
                };
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                ui.add_space(8.0);

                ui.label("Soloist-API-Key");
                ui.add(
                    egui::TextEdit::singleline(&mut self.solo_key_input)
                        .password(true)
                        .hint_text("Aus dem Spotify-Developer-Dashboard")
                        .desired_width(420.0),
                );
                ui.horizontal(|ui| {
                    ui.hyperlink_to("Key erstellen (Dashboard)", "https://developer.spotify.com/dashboard");
                    ui.label(RichText::new("→ Bereich „Spotify Soloist API Key“").color(theme::secondary()));
                });
                ui.add_space(8.0);

                ui.label("Pfad zu soloist.exe");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.solo_path_input)
                            .hint_text("leer = automatisch (Mintify lädt den Player selbst herunter)")
                            .desired_width(420.0),
                    );
                    if ui.button("Durchsuchen …").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("soloist.exe", &["exe"])
                            .pick_file()
                        {
                            self.solo_path_input = p.display().to_string();
                        }
                    }
                });
                let found = crate::soloist::find_exe(Some(self.solo_path_input.as_str()));
                ui.label(
                    RichText::new(match &found {
                        Some(p) => format!("Verwendet: {}", p.display()),
                        None => "Keine soloist.exe gefunden".to_string(),
                    })
                    .size(12.0)
                    .color(theme::secondary()),
                );
                ui.add_space(8.0);
                if ui.button("⬇ Player neu herunterladen").on_hover_text("Lädt die aktuelle Soloist-Version direkt von Spotify").clicked() {
                    self.solo_path_input.clear();
                    self.send(Cmd::ReinstallSoloist);
                }
                if ui.button(RichText::new("Speichern & Player neu starten").color(theme::accent())).clicked() {
                    let mut cfg = crate::auth::load_config();
                    cfg.soloist_key = Some(self.solo_key_input.trim().to_string());
                    cfg.soloist_path = Some(self.solo_path_input.trim().to_string()).filter(|s| !s.is_empty());
                    crate::auth::save_config(&cfg);
                    self.send(Cmd::RestartSoloist);
                }
            });

            ui.add_space(14.0);

            // Appearance
            self.appearance_section(ui, ctx);
            ui.add_space(14.0);

            // About
            section(ui, "Updates", |ui| {
                use crate::update::{Phase, UpdateCmd};
                ui.label(format!("Installierte Version: {}", crate::update::CURRENT));
                if ui
                    .checkbox(&mut self.update_auto, "Automatisch nach Updates suchen")
                    .changed()
                {
                    self.updater.send(UpdateCmd::SetAuto(self.update_auto));
                }
                let (phase, available) = self
                    .updater
                    .state
                    .lock()
                    .map(|s| (s.phase.clone(), s.available.as_ref().map(|r| r.version.clone())))
                    .unwrap_or((Phase::Idle, None));
                ui.horizontal(|ui| {
                    let busy = matches!(phase, Phase::Checking | Phase::Downloading(_));
                    if ui
                        .add_enabled(!busy, egui::Button::new("Jetzt nach Updates suchen"))
                        .clicked()
                    {
                        self.update_dismissed = None;
                        self.updater.send(UpdateCmd::Check);
                    }
                    match (&phase, &available) {
                        (Phase::Checking, _) => {
                            ui.spinner();
                        }
                        (_, Some(v)) => {
                            ui.colored_label(theme::accent(), format!("Version {v} verfügbar"));
                            if self.update_dismissed.is_some()
                                && ui.button("Anzeigen").clicked()
                            {
                                self.update_dismissed = None;
                            }
                        }
                        (Phase::UpToDate, None) => {
                            ui.colored_label(theme::secondary(), "Du hast die neueste Version.");
                        }
                        (Phase::Error(e), None) => {
                            ui.colored_label(theme::danger(), e);
                        }
                        _ => {}
                    }
                });
            });
            ui.add_space(12.0);

            section(ui, "Über Mintify", |ui| {
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.horizontal(|ui| {
                    ui.label("Hersteller: mikey.wav –");
                    ui.hyperlink_to("github.com/mikeywav", "https://github.com/mikeywav/");
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Kein offizielles Spotify-Produkt. Spotify ist eine Marke von Spotify AB; alle Rechte an \
                             Inhalten liegen bei Spotify bzw. den Rechteinhabern. Benötigt Spotify Premium.",
                        )
                        .size(12.0)
                        .color(theme::secondary()),
                    )
                    .wrap(),
                );
            });
            ui.add_space(14.0);

            // Icon
            section(ui, "App-Icon", |ui| {
                ui.label(
                    RichText::new("Gilt für Fenster, Taskleiste, Tray und Seitenleiste. Das Bild wird quadratisch zugeschnitten.")
                        .color(theme::secondary()),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(64.0)));
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        if ui.button("🖼  Bild auswählen …").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter("Bilder", &["png", "jpg", "jpeg", "ico", "webp", "bmp", "gif"])
                                .pick_file()
                            {
                                match icon::set_custom(&p) {
                                    Ok(()) => {
                                        self.icon_msg = Some("Icon übernommen ✔".into());
                                        self.apply_icon(ctx);
                                    }
                                    Err(e) => self.icon_msg = Some(format!("{e:#}")),
                                }
                            }
                        }
                        if icon::is_custom() && ui.button("Standard-Icon wiederherstellen").clicked() {
                            icon::reset();
                            self.icon_msg = Some("Standard-Icon aktiv".into());
                            self.apply_icon(ctx);
                        }
                        if let Some(m) = &self.icon_msg {
                            ui.label(RichText::new(m).color(theme::secondary()));
                        }
                    });
                });
            });
        });
    }
}

fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::surface())
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .size(18.0)
                    .strong()
                    .color(theme::accent()),
            );
            ui.add_space(8.0);
            add(ui);
        });
}

impl MintifyApp {
    fn apply_palette(&mut self, ctx: &egui::Context) {
        theme::apply(ctx, &self.edit_palette, self.appearance.layout.ui_scale);
    }

    fn appearance_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section(ui, "Darstellung", |ui| {
            // theme picker
            ui.label(RichText::new("Theme").strong());
            ui.horizontal(|ui| {
                let current = if self.appearance.theme.is_empty() {
                    "Mintify (Standard)".to_string()
                } else {
                    self.appearance.theme.clone()
                };
                let mut chosen: Option<String> = None;
                egui::ComboBox::from_id_salt("theme_pick")
                    .selected_text(current)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.appearance.theme.is_empty(),
                                "Mintify (Standard)",
                            )
                            .clicked()
                        {
                            chosen = Some(String::new());
                        }
                        for name in &self.theme_list {
                            if ui
                                .selectable_label(&self.appearance.theme == name, name.as_str())
                                .clicked()
                            {
                                chosen = Some(name.clone());
                            }
                        }
                    });
                if let Some(name) = chosen {
                    self.appearance.theme = name;
                    self.edit_palette = theme::resolve(&self.appearance);
                    theme::save_appearance(&self.appearance);
                    self.apply_palette(ctx);
                }
                if ui
                    .button("⟳ Neu laden")
                    .on_hover_text("Theme-Ordner neu einlesen")
                    .clicked()
                {
                    self.theme_list = theme::list_themes();
                    self.edit_palette = theme::resolve(&self.appearance);
                    self.apply_palette(ctx);
                }
                if ui.button("📁 Ordner öffnen").clicked() {
                    let _ = std::fs::create_dir_all(theme::themes_dir());
                    let _ = std::process::Command::new("explorer")
                        .arg(theme::themes_dir())
                        .spawn();
                }
            });
            ui.label(
                RichText::new("Kompatibel mit Spotifast-Themes: einfach die .json-Datei in den Theme-Ordner legen.")
                    .size(12.0)
                    .color(theme::secondary()),
            );

            ui.add_space(10.0);
            ui.separator();

            // color editor
            ui.label(RichText::new("Farben bearbeiten").strong());
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Basis:");
                changed |= ui
                    .radio_value(&mut self.edit_palette.dark, true, "Dunkel")
                    .changed();
                changed |= ui
                    .radio_value(&mut self.edit_palette.dark, false, "Hell")
                    .changed();
            });
            egui::Grid::new("color_grid")
                .num_columns(4)
                .spacing([16.0, 6.0])
                .show(ui, |ui| {
                    for (i, (key, label)) in theme::KEYS.iter().enumerate() {
                        if let Some(c) = self.edit_palette.get_mut(key) {
                            changed |= ui.color_edit_button_srgba(c).changed();
                        }
                        ui.label(*label);
                        if i % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
            if changed {
                self.apply_palette(ctx);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_theme_name)
                        .hint_text("Name für dein Theme")
                        .desired_width(200.0),
                );
                if ui
                    .button(RichText::new("💾 Als Theme speichern").color(theme::accent()))
                    .clicked()
                {
                    match theme::save_theme(&self.new_theme_name, &self.edit_palette) {
                        Ok(()) => {
                            let name: String = self
                                .new_theme_name
                                .trim()
                                .chars()
                                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                                .collect();
                            self.appearance.theme = name.clone();
                            theme::save_appearance(&self.appearance);
                            self.theme_list = theme::list_themes();
                            self.theme_msg = Some(format!("Gespeichert als „{name}“ ✔"));
                        }
                        Err(e) => self.theme_msg = Some(format!("{e:#}")),
                    }
                }
                if ui.button("Zurücksetzen").clicked() {
                    self.edit_palette = theme::resolve(&self.appearance);
                    self.apply_palette(ctx);
                }
            });
            if let Some(m) = &self.theme_msg {
                ui.label(RichText::new(m).color(theme::secondary()));
            }

            ui.add_space(10.0);
            ui.separator();

            // layout
            ui.label(RichText::new("Layout").strong());
            let before = self.appearance.layout.clone();
            let l = &mut self.appearance.layout;
            ui.horizontal(|ui| {
                ui.label("Player-Leiste:");
                ui.radio_value(&mut l.player_top, false, "Unten");
                ui.radio_value(&mut l.player_top, true, "Oben");
            });
            ui.horizontal(|ui| {
                ui.label("Seitenleiste:");
                ui.radio_value(&mut l.sidebar_right, false, "Links");
                ui.radio_value(&mut l.sidebar_right, true, "Rechts");
            });
            ui.horizontal(|ui| {
                ui.label("Knöpfe & Balken:");
                ui.radio_value(&mut l.controls_align, "left".to_string(), "Links");
                ui.radio_value(&mut l.controls_align, "center".to_string(), "Mitte");
                ui.radio_value(&mut l.controls_align, "right".to_string(), "Rechts");
            });
            ui.add(
                egui::Slider::new(&mut l.progress_width, 200.0..=1200.0)
                    .text("Breite Fortschrittsbalken"),
            );
            ui.add(
                egui::Slider::new(&mut l.sidebar_width, 160.0..=420.0).text("Breite Seitenleiste"),
            );
            ui.add(egui::Slider::new(&mut l.row_height, 32.0..=80.0).text("Zeilenhöhe"));
            ui.add(egui::Slider::new(&mut l.ui_scale, 0.7..=1.6).text("Gesamtgröße"));
            ui.checkbox(&mut l.show_covers, "Cover in Titellisten anzeigen");
            ui.checkbox(&mut l.show_album_column, "Album-Spalte anzeigen");
            ui.checkbox(&mut l.animations, "Animationen");
            ui.add_enabled(
                l.animations,
                egui::Slider::new(&mut l.anim_speed, 0.5..=2.0).text("Animationstempo"),
            );
            let scale_changed = (before.ui_scale - l.ui_scale).abs() > f32::EPSILON;
            if *l != before {
                theme::set_animation(ctx, l.animations, l.anim_speed);
                theme::save_appearance(&self.appearance);
                if scale_changed {
                    ctx.set_zoom_factor(self.appearance.layout.ui_scale.clamp(0.7, 1.6));
                }
            }
            if ui.button("Layout zurücksetzen").clicked() {
                self.appearance.layout = theme::Layout::default();
                theme::set_animation(ctx, true, 1.0);
                theme::save_appearance(&self.appearance);
                ctx.set_zoom_factor(1.0);
            }
        });
    }
}
