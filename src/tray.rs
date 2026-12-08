//! Tray icon and menu. Keeps working while the window is hidden.

use crate::backend::Cmd;
use eframe::egui;
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub fn create(
    hwnd: Option<isize>,
    tx: UnboundedSender<Cmd>,
    ctx: egui::Context,
) -> anyhow::Result<TrayIcon> {
    let open = MenuItem::new("Mintify öffnen", true, None);
    let play = MenuItem::new("Play / Pause", true, None);
    let next = MenuItem::new("Nächster Titel", true, None);
    let prev = MenuItem::new("Vorheriger Titel", true, None);
    let quit = MenuItem::new("Beenden", true, None);

    let menu = Menu::new();
    menu.append(&open)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&play)?;
    menu.append(&next)?;
    menu.append(&prev)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit)?;

    let icon = Icon::from_rgba(crate::icon::rgba(32), 32, 32)?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Mintify")
        .with_icon(icon)
        .build()?;

    let (open_id, play_id, next_id, prev_id, quit_id) = (
        open.id().clone(),
        play.id().clone(),
        next.id().clone(),
        prev.id().clone(),
        quit.id().clone(),
    );

    let menu_ctx = ctx.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if ev.id == open_id {
            show_window(hwnd, &menu_ctx);
        } else if ev.id == play_id {
            let _ = tx.send(Cmd::TogglePause);
        } else if ev.id == next_id {
            let _ = tx.send(Cmd::Next);
        } else if ev.id == prev_id {
            let _ = tx.send(Cmd::Prev);
        } else if ev.id == quit_id {
            crate::soloist::shutdown();
            std::process::exit(0);
        }
    }));

    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            show_window(hwnd, &ctx);
        }
    }));

    Ok(tray)
}

/// Hides the window (to the tray). Done through Win32 like show_window, so egui's
/// idea of the window state never gets out of sync.
pub fn hide_window(hwnd: Option<isize>, ctx: &egui::Context) {
    #[cfg(windows)]
    if let Some(h) = hwnd {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        unsafe {
            ShowWindow(h as HWND, SW_HIDE);
        }
        return;
    }
    let _ = hwnd;
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
}

/// Is the window currently hidden in the tray?
pub fn is_hidden(hwnd: Option<isize>) -> bool {
    #[cfg(windows)]
    if let Some(h) = hwnd {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        return unsafe { IsWindowVisible(h as HWND) } == 0;
    }
    let _ = hwnd;
    false
}

/// Shows the window again (straight through Win32, egui pauses while the window is hidden).
pub fn show_window(hwnd: Option<isize>, ctx: &egui::Context) {
    #[cfg(windows)]
    if let Some(h) = hwnd {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
        };
        unsafe {
            let h = h as HWND;
            ShowWindow(h, SW_SHOW);
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}
