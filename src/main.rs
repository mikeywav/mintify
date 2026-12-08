// no console window in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod applog;
mod auth;
mod backend;
mod icon;
mod logo;
mod media;
mod meta;
mod soloist;
mod theme;
mod tray;
mod ui;

use eframe::egui;

fn main() -> eframe::Result<()> {
    applog::init();
    applog::log("Mintify startet");
    let icon = egui::IconData {
        rgba: icon::rgba(64),
        width: 64,
        height: 64,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mintify")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([360.0, 110.0])
            .with_icon(icon),
        ..Default::default()
    };

    eframe::run_native(
        "Mintify",
        options,
        Box::new(|cc| Ok(Box::new(ui::MintifyApp::new(cc)))),
    )
}
