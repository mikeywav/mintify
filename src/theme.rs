//! Appearance: color palettes (same theme format as Spotifast) and layout options.
//!
//! Themes are JSON files in %APPDATA%\mintify\themes:
//! { "base": "dark" | "light", "colors": { "window": "#RRGGBB", "accent": "#RRGGBBAA", ... } }
//! Missing colors fall back to the base palette.

use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::RwLock;

/// All color keys (same names as Spotifast)
pub const KEYS: &[(&str, &str)] = &[
    ("window", "Fenster-Hintergrund"),
    ("panel", "Seitenleiste / Player-Leiste"),
    ("surface", "Karten & Felder"),
    ("surface_hover", "Karten (Hover)"),
    ("surface_active", "Karten (aktiv)"),
    ("outline", "Rahmen / Trennlinien"),
    ("text", "Text"),
    ("secondary", "Nebentext"),
    ("dim", "Gedimmter Text"),
    ("accent", "Akzent"),
    ("accent_hover", "Akzent (Hover)"),
    ("on_accent", "Text auf Akzent"),
    ("danger", "Fehler"),
    ("warning", "Warnung"),
];

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub surface_active: Color32,
    pub outline: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub warning: Color32,
}

impl Palette {
    /// Default: dark with a mint accent
    pub fn mint_dark() -> Self {
        let rgb = Color32::from_rgb;
        Self {
            dark: true,
            window: rgb(18, 18, 18),
            panel: rgb(10, 10, 10),
            surface: rgb(28, 28, 28),
            surface_hover: rgb(42, 42, 42),
            surface_active: rgb(56, 56, 56),
            outline: rgb(48, 48, 48),
            text: rgb(240, 240, 240),
            secondary: rgb(167, 167, 167),
            dim: rgb(110, 110, 110),
            accent: rgb(152, 232, 193),
            accent_hover: rgb(185, 242, 214),
            on_accent: rgb(10, 10, 10),
            danger: rgb(240, 110, 110),
            warning: rgb(255, 200, 87),
        }
    }

    pub fn mint_light() -> Self {
        let rgb = Color32::from_rgb;
        Self {
            dark: false,
            window: rgb(250, 250, 250),
            panel: rgb(238, 241, 239),
            surface: rgb(255, 255, 255),
            surface_hover: rgb(232, 238, 235),
            surface_active: rgb(218, 228, 223),
            outline: rgb(214, 220, 217),
            text: rgb(20, 20, 20),
            secondary: rgb(90, 90, 90),
            dim: rgb(140, 140, 140),
            accent: rgb(46, 160, 118),
            accent_hover: rgb(36, 135, 99),
            on_accent: rgb(255, 255, 255),
            danger: rgb(200, 50, 50),
            warning: rgb(200, 130, 0),
        }
    }

    pub fn get(&self, key: &str) -> Color32 {
        match key {
            "window" => self.window,
            "panel" => self.panel,
            "surface" => self.surface,
            "surface_hover" => self.surface_hover,
            "surface_active" => self.surface_active,
            "outline" => self.outline,
            "text" => self.text,
            "secondary" => self.secondary,
            "dim" => self.dim,
            "accent" => self.accent,
            "accent_hover" => self.accent_hover,
            "on_accent" => self.on_accent,
            "danger" => self.danger,
            "warning" => self.warning,
            _ => self.text,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Color32> {
        Some(match key {
            "window" => &mut self.window,
            "panel" => &mut self.panel,
            "surface" => &mut self.surface,
            "surface_hover" => &mut self.surface_hover,
            "surface_active" => &mut self.surface_active,
            "outline" => &mut self.outline,
            "text" => &mut self.text,
            "secondary" => &mut self.secondary,
            "dim" => &mut self.dim,
            "accent" => &mut self.accent,
            "accent_hover" => &mut self.accent_hover,
            "on_accent" => &mut self.on_accent,
            "danger" => &mut self.danger,
            "warning" => &mut self.warning,
            _ => return None,
        })
    }

    pub fn to_file(&self) -> ThemeFile {
        ThemeFile {
            base: if self.dark {
                "dark".into()
            } else {
                "light".into()
            },
            colors: KEYS
                .iter()
                .map(|(k, _)| (k.to_string(), to_hex(self.get(k))))
                .collect(),
        }
    }
}

// Theme files

#[derive(Serialize, Deserialize, Default)]
pub struct ThemeFile {
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
}

pub fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.trim().trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    match h.len() {
        6 => Some(Color32::from_rgb(v(0)?, v(2)?, v(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(v(0)?, v(2)?, v(4)?, v(6)?)),
        _ => None,
    }
}

pub fn to_hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

impl ThemeFile {
    pub fn to_palette(&self) -> Palette {
        let mut p = if self.base.eq_ignore_ascii_case("light") {
            Palette::mint_light()
        } else {
            Palette::mint_dark()
        };
        for (k, v) in &self.colors {
            if let (Some(slot), Some(c)) = (p.get_mut(k), parse_hex(v)) {
                *slot = c;
            }
        }
        p
    }
}

pub fn themes_dir() -> PathBuf {
    crate::auth::config_dir().join("themes")
}

/// Names of all theme files (without .json), sorted
pub fn list_themes() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(themes_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let is_json = p
                .extension()
                .map_or(false, |x| x.eq_ignore_ascii_case("json"));
            if is_json {
                p.file_stem().map(|s| s.to_string_lossy().to_string())
            } else {
                None
            }
        })
        .collect();
    out.sort_by_key(|s| s.to_lowercase());
    out
}

pub fn load_theme(name: &str) -> Option<Palette> {
    let s = std::fs::read_to_string(themes_dir().join(format!("{name}.json"))).ok()?;
    let f: ThemeFile = serde_json::from_str(&s).ok()?;
    Some(f.to_palette())
}

pub fn save_theme(name: &str, p: &Palette) -> anyhow::Result<()> {
    let clean: String = name
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect();
    if clean.is_empty() {
        anyhow::bail!("Bitte einen Namen eingeben");
    }
    std::fs::create_dir_all(themes_dir())?;
    let json = serde_json::to_string_pretty(&p.to_file())?;
    std::fs::write(themes_dir().join(format!("{clean}.json")), json)?;
    Ok(())
}

/// Creates a few example themes on first launch
pub fn install_starter_themes() {
    let dir = themes_dir();
    if dir.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let starters: &[(&str, &str, &[(&str, &str)])] = &[
        (
            "Monochrom",
            "dark",
            &[
                ("window", "#000000"),
                ("panel", "#0A0A0A"),
                ("surface", "#141414"),
                ("surface_hover", "#1F1F1F"),
                ("surface_active", "#2A2A2A"),
                ("outline", "#2E2E2E"),
                ("text", "#FFFFFF"),
                ("secondary", "#B3B3B3"),
                ("dim", "#6E6E6E"),
                ("accent", "#FFFFFF"),
                ("accent_hover", "#D9D9D9"),
                ("on_accent", "#000000"),
            ],
        ),
        ("Minze Hell", "light", &[]),
        (
            "Mitternacht",
            "dark",
            &[
                ("window", "#0E1220"),
                ("panel", "#0A0D18"),
                ("surface", "#161B2E"),
                ("surface_hover", "#1E2540"),
                ("surface_active", "#27304F"),
                ("outline", "#2A3352"),
                ("accent", "#8AB4FF"),
                ("accent_hover", "#AFCBFF"),
                ("on_accent", "#0A0D18"),
            ],
        ),
    ];
    for (name, base, colors) in starters {
        let f = ThemeFile {
            base: base.to_string(),
            colors: colors
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&f) {
            let _ = std::fs::write(dir.join(format!("{name}.json")), json);
        }
    }
}

// Layout

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Layout {
    /// Player bar at the top instead of the bottom
    pub player_top: bool,
    /// Sidebar on the right instead of the left
    pub sidebar_right: bool,
    pub sidebar_width: f32,
    pub row_height: f32,
    pub show_covers: bool,
    pub show_album_column: bool,
    /// Where the controls sit in the player bar: "left", "center", "right"
    pub controls_align: String,
    /// Max width of the progress bar in the player bar
    pub progress_width: f32,
    pub ui_scale: f32,
    /// Fades, page transitions, heart pop, lyrics scrolling
    pub animations: bool,
    /// 1.0 = normal, 2.0 = twice as fast
    pub anim_speed: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            player_top: false,
            sidebar_right: false,
            sidebar_width: 250.0,
            row_height: 52.0,
            show_covers: true,
            show_album_column: true,
            controls_align: "center".into(),
            progress_width: 560.0,
            ui_scale: 1.0,
            animations: true,
            anim_speed: 1.0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Appearance {
    /// Theme file name, empty = built-in mint theme
    pub theme: String,
    pub layout: Layout,
}

fn appearance_file() -> PathBuf {
    crate::auth::config_dir().join("appearance.json")
}

pub fn load_appearance() -> Appearance {
    std::fs::read_to_string(appearance_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_appearance(a: &Appearance) {
    let _ = std::fs::create_dir_all(crate::auth::config_dir());
    if let Ok(json) = serde_json::to_string_pretty(a) {
        let _ = std::fs::write(appearance_file(), json);
    }
}

// Active palette

static ACTIVE: RwLock<Option<Palette>> = RwLock::new(None);

// Animations

static ANIM: RwLock<(bool, f32)> = RwLock::new((true, 1.0));

/// Turns animations on/off and sets their speed (also for egui's own hover fades)
pub fn set_animation(ctx: &egui::Context, on: bool, speed: f32) {
    let speed = speed.clamp(0.25, 4.0);
    if let Ok(mut a) = ANIM.write() {
        *a = (on, speed);
    }
    ctx.style_mut(|s| s.animation_time = if on { 0.12 / speed } else { 0.0 });
}

/// Duration for an animation that takes `base` seconds at normal speed
pub fn anim(base: f32) -> f32 {
    let (on, speed) = ANIM.read().map(|a| *a).unwrap_or((true, 1.0));
    if on {
        base / speed
    } else {
        0.001
    }
}

pub fn animations_on() -> bool {
    ANIM.read().map(|a| a.0).unwrap_or(true)
}

/// Smooth slow-down at the end (0..1 -> 0..1)
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub fn palette() -> Palette {
    ACTIVE
        .read()
        .ok()
        .and_then(|p| *p)
        .unwrap_or_else(Palette::mint_dark)
}

pub fn accent() -> Color32 {
    palette().accent
}
pub fn accent_hover() -> Color32 {
    palette().accent_hover
}
pub fn on_accent() -> Color32 {
    palette().on_accent
}
pub fn window() -> Color32 {
    palette().window
}
pub fn panel() -> Color32 {
    palette().panel
}
pub fn surface() -> Color32 {
    palette().surface
}
pub fn surface_hover() -> Color32 {
    palette().surface_hover
}
pub fn text() -> Color32 {
    palette().text
}
pub fn secondary() -> Color32 {
    palette().secondary
}
pub fn danger() -> Color32 {
    palette().danger
}
pub fn warning() -> Color32 {
    palette().warning
}

/// Activates a palette and builds the egui style from it
pub fn apply(ctx: &egui::Context, p: &Palette, scale: f32) {
    if let Ok(mut a) = ACTIVE.write() {
        *a = Some(*p);
    }
    let mut v = if p.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = p.window;
    v.window_fill = p.surface;
    v.extreme_bg_color = p.surface_hover;
    v.faint_bg_color = p.surface;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.danger;
    v.warn_fg_color = p.warning;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.accent;
    v.selection.stroke.color = p.on_accent;
    v.window_stroke.color = p.outline;
    v.widgets.noninteractive.bg_stroke.color = p.outline;
    v.widgets.noninteractive.fg_stroke.color = p.text;
    v.widgets.inactive.weak_bg_fill = p.surface;
    v.widgets.inactive.bg_fill = p.surface_active;
    v.widgets.inactive.fg_stroke.color = p.text;
    v.widgets.hovered.weak_bg_fill = p.surface_hover;
    v.widgets.hovered.bg_fill = p.accent_hover;
    v.widgets.hovered.fg_stroke.color = p.text;
    v.widgets.active.weak_bg_fill = p.surface_active;
    v.widgets.active.bg_fill = p.accent;
    v.widgets.active.fg_stroke.color = p.text;
    ctx.set_visuals(v);

    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        // labels shouldn't eat clicks, otherwise rows don't react to double clicks
        s.interaction.selectable_labels = false;
    });
    ctx.set_zoom_factor(scale.clamp(0.7, 1.6));
    ctx.request_repaint();
}

/// Palette for a saved selection
pub fn resolve(a: &Appearance) -> Palette {
    if a.theme.is_empty() {
        Palette::mint_dark()
    } else {
        load_theme(&a.theme).unwrap_or_else(Palette::mint_dark)
    }
}
