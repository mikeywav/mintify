// no console window in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod applog;
mod auth;
mod backend;
mod icon;
mod logo;
mod lyrics;
mod media;
mod meta;
mod soloist;
mod taskbar;
mod theme;
mod tray;
mod ui;
mod update;

use eframe::egui;

fn main() -> eframe::Result<()> {
    // Already running (e.g. hidden in the tray)? Bring that window back and quit.
    if !single_instance::acquire() {
        single_instance::show_existing();
        return Ok(());
    }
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

/// Makes sure only one Mintify runs at a time. Starting it again (Start menu,
/// shortcut, ...) just brings the existing window to the front.
#[cfg(windows)]
mod single_instance {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// true = we are the first instance
    pub fn acquire() -> bool {
        let name = wide("Local\\MintifySingleInstance");
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if handle.is_null() {
                return true; // can't tell, just start normally
            }
            // the handle is intentionally leaked, the mutex lives as long as the process
            GetLastError() != ERROR_ALREADY_EXISTS
        }
    }

    pub fn show_existing() {
        let title = wide("Mintify");
        // winit's window class first, so an Explorer folder called "Mintify" doesn't match
        let class = wide("Window Class");
        unsafe {
            let mut hwnd = FindWindowW(class.as_ptr(), title.as_ptr());
            if hwnd.is_null() {
                hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            }
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_SHOW);
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
    }
}

#[cfg(not(windows))]
mod single_instance {
    pub fn acquire() -> bool {
        true
    }
    pub fn show_existing() {}
}
