//! Previous / play-pause / next buttons in the taskbar thumbnail
//! (the small preview you get when hovering Mintify in the taskbar).
//!
//! Uses ITaskbarList3 through its vtable directly, so no extra crate is needed.
//! Everything here runs on the UI thread.

use crate::backend::Cmd;
use tokio::sync::mpsc::UnboundedSender;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    const WM_COMMAND: u32 = 0x0111;
    const THBN_CLICKED: usize = 0x1800;
    const THB_ICON: u32 = 0x2;
    const THB_TOOLTIP: u32 = 0x4;
    const THB_FLAGS: u32 = 0x8;
    const THBF_ENABLED: u32 = 0x0;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const SM_CXSMICON: i32 = 49;

    const BTN_PREV: u32 = 0;
    const BTN_PLAY: u32 = 1;
    const BTN_NEXT: u32 = 2;

    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    // {56FDF344-FD6D-11d0-958A-006097C9A090}
    const CLSID_TASKBAR_LIST: Guid = Guid {
        d1: 0x56FDF344,
        d2: 0xFD6D,
        d3: 0x11D0,
        d4: [0x95, 0x8A, 0x00, 0x60, 0x97, 0xC9, 0xA0, 0x90],
    };
    // {EA1AFB91-9E28-4B86-90E9-9E9F8A5EEFAF}
    const IID_ITASKBAR_LIST3: Guid = Guid {
        d1: 0xEA1AFB91,
        d2: 0x9E28,
        d3: 0x4B86,
        d4: [0x90, 0xE9, 0x9E, 0x9F, 0x8A, 0x5E, 0xEF, 0xAF],
    };

    #[repr(C)]
    struct ThumbButton {
        mask: u32,
        id: u32,
        bitmap: u32,
        icon: isize,
        tip: [u16; 260],
        flags: u32,
    }

    type SubclassProc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;

    #[link(name = "user32")]
    extern "system" {
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn CreateIcon(
            instance: isize,
            width: i32,
            height: i32,
            planes: u8,
            bits_per_pixel: u8,
            and_bits: *const u8,
            xor_bits: *const u8,
        ) -> isize;
        fn GetSystemMetrics(index: i32) -> i32;
    }

    #[link(name = "comctl32")]
    extern "system" {
        fn SetWindowSubclass(hwnd: isize, proc_: SubclassProc, id: usize, data: usize) -> i32;
        fn DefSubclassProc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
        fn CoCreateInstance(
            clsid: *const Guid,
            outer: *mut c_void,
            context: u32,
            iid: *const Guid,
            out: *mut *mut c_void,
        ) -> i32;
    }

    // ITaskbarList3 vtable slots (IUnknown 0-2, ITaskbarList 3-7, ITaskbarList2 8, ITaskbarList3 9+)
    const SLOT_HR_INIT: usize = 3;
    const SLOT_ADD_BUTTONS: usize = 15;
    const SLOT_UPDATE_BUTTONS: usize = 16;

    type HrInitFn = unsafe extern "system" fn(*mut c_void) -> i32;
    type ButtonsFn = unsafe extern "system" fn(*mut c_void, isize, u32, *const ThumbButton) -> i32;

    unsafe fn slot(obj: *mut c_void, index: usize) -> usize {
        let vtable = *(obj as *const *const usize);
        *vtable.add(index)
    }

    struct TaskbarState {
        hwnd: isize,
        list: *mut c_void,
        created_msg: u32,
        added: bool,
        playing: bool,
        icons: [isize; 4], // prev, play, pause, next
        tx: UnboundedSender<Cmd>,
        last_try: Option<Instant>,
        tries: u32,
    }

    thread_local! {
        static STATE: RefCell<Option<TaskbarState>> = const { RefCell::new(None) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn tip(s: &str) -> [u16; 260] {
        let mut out = [0u16; 260];
        for (i, c) in s.encode_utf16().take(259).enumerate() {
            out[i] = c;
        }
        out
    }

    // Icons: white glyphs drawn with 4x4 supersampling

    #[derive(Clone, Copy)]
    enum Glyph {
        Prev,
        Play,
        Pause,
        Next,
    }

    fn in_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
        let side = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| {
            (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
        };
        let d1 = side(p, a, b);
        let d2 = side(p, b, c);
        let d3 = side(p, c, a);
        let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(neg && pos)
    }

    fn in_rect(p: (f32, f32), x0: f32, x1: f32, y0: f32, y1: f32) -> bool {
        p.0 >= x0 && p.0 <= x1 && p.1 >= y0 && p.1 <= y1
    }

    fn inside(g: Glyph, u: f32, v: f32) -> bool {
        match g {
            Glyph::Play => in_triangle((u, v), (0.28, 0.16), (0.28, 0.84), (0.84, 0.5)),
            Glyph::Pause => {
                in_rect((u, v), 0.24, 0.42, 0.18, 0.82) || in_rect((u, v), 0.58, 0.76, 0.18, 0.82)
            }
            Glyph::Next => {
                in_triangle((u, v), (0.18, 0.2), (0.18, 0.8), (0.64, 0.5))
                    || in_rect((u, v), 0.68, 0.8, 0.2, 0.8)
            }
            Glyph::Prev => inside(Glyph::Next, 1.0 - u, v),
        }
    }

    fn make_icon(g: Glyph, n: i32) -> isize {
        let n = n.clamp(12, 64) as usize;
        let mut bgra = vec![0u8; n * n * 4];
        let mut and_mask = vec![0u8; n * n];
        for y in 0..n {
            for x in 0..n {
                let mut hits = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let u = (x as f32 + (sx as f32 + 0.5) / 4.0) / n as f32;
                        let v = (y as f32 + (sy as f32 + 0.5) / 4.0) / n as f32;
                        if inside(g, u, v) {
                            hits += 1;
                        }
                    }
                }
                let a = (hits * 255 / 16) as u8;
                let i = (y * n + x) * 4;
                bgra[i..i + 4].copy_from_slice(&[255, 255, 255, a]);
                // same trick winit uses: transparent pixels get a set AND bit
                and_mask[y * n + x] = a.wrapping_sub(u8::MAX);
            }
        }
        unsafe {
            CreateIcon(
                0,
                n as i32,
                n as i32,
                1,
                32,
                and_mask.as_ptr(),
                bgra.as_ptr(),
            )
        }
    }

    fn play_button(st: &TaskbarState) -> ThumbButton {
        ThumbButton {
            mask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
            id: BTN_PLAY,
            bitmap: 0,
            icon: if st.playing { st.icons[2] } else { st.icons[1] },
            tip: tip(if st.playing { "Pause" } else { "Abspielen" }),
            flags: THBF_ENABLED,
        }
    }

    fn try_add(st: &mut TaskbarState) {
        st.last_try = Some(Instant::now());
        st.tries += 1;
        unsafe {
            if st.list.is_null() {
                let mut obj: *mut c_void = std::ptr::null_mut();
                let hr = CoCreateInstance(
                    &CLSID_TASKBAR_LIST,
                    std::ptr::null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ITASKBAR_LIST3,
                    &mut obj,
                );
                if hr < 0 || obj.is_null() {
                    crate::applog::log(format!(
                        "Taskleiste: ITaskbarList3 nicht verfügbar ({hr:#x})"
                    ));
                    return;
                }
                let init: HrInitFn = std::mem::transmute(slot(obj, SLOT_HR_INIT));
                init(obj);
                st.list = obj;
            }
            let buttons = [
                ThumbButton {
                    mask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                    id: BTN_PREV,
                    bitmap: 0,
                    icon: st.icons[0],
                    tip: tip("Zurück"),
                    flags: THBF_ENABLED,
                },
                play_button(st),
                ThumbButton {
                    mask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                    id: BTN_NEXT,
                    bitmap: 0,
                    icon: st.icons[3],
                    tip: tip("Weiter"),
                    flags: THBF_ENABLED,
                },
            ];
            let add: ButtonsFn = std::mem::transmute(slot(st.list, SLOT_ADD_BUTTONS));
            let hr = add(st.list, st.hwnd, buttons.len() as u32, buttons.as_ptr());
            st.added = hr >= 0;
            if st.added {
                crate::applog::log("Taskleisten-Buttons hinzugefügt");
            }
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        _id: usize,
        _data: usize,
    ) -> isize {
        let mut handled = false;
        STATE.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return;
            };
            let Some(st) = guard.as_mut() else { return };
            if msg == st.created_msg && st.created_msg != 0 {
                // Explorer (re)created our taskbar button, e.g. after hiding to the tray
                st.added = false;
                try_add(st);
            } else if msg == WM_COMMAND && (wparam >> 16) & 0xFFFF == THBN_CLICKED {
                let cmd = match (wparam & 0xFFFF) as u32 {
                    BTN_PREV => Some(Cmd::Prev),
                    BTN_PLAY => Some(Cmd::TogglePause),
                    BTN_NEXT => Some(Cmd::Next),
                    _ => None,
                };
                if let Some(cmd) = cmd {
                    let _ = st.tx.send(cmd);
                    handled = true;
                }
            }
        });
        if handled {
            0
        } else {
            DefSubclassProc(hwnd, msg, wparam, lparam)
        }
    }

    pub fn install(hwnd: Option<isize>, tx: UnboundedSender<Cmd>) {
        let Some(hwnd) = hwnd else { return };
        unsafe {
            // winit already set up COM on this thread, this is just to be sure
            CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let size = GetSystemMetrics(SM_CXSMICON).max(16);
            let icons = [
                make_icon(Glyph::Prev, size),
                make_icon(Glyph::Play, size),
                make_icon(Glyph::Pause, size),
                make_icon(Glyph::Next, size),
            ];
            let name = wide("TaskbarButtonCreated");
            let created_msg = RegisterWindowMessageW(name.as_ptr());
            let mut st = TaskbarState {
                hwnd,
                list: std::ptr::null_mut(),
                created_msg,
                added: false,
                playing: false,
                icons,
                tx,
                last_try: None,
                tries: 0,
            };
            SetWindowSubclass(hwnd, subclass_proc, 0x4D494E54, 0);
            try_add(&mut st);
            STATE.with(|cell| *cell.borrow_mut() = Some(st));
        }
    }

    /// Call every frame: swaps the play/pause icon and retries adding the
    /// buttons while the taskbar button doesn't exist yet.
    pub fn set_playing(playing: bool) {
        STATE.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return;
            };
            let Some(st) = guard.as_mut() else { return };
            if !st.added {
                let due = st
                    .last_try
                    .map_or(true, |t| t.elapsed() > Duration::from_secs(2));
                if due && st.tries < 30 {
                    st.playing = playing;
                    try_add(st);
                }
                return;
            }
            if st.playing == playing {
                return;
            }
            st.playing = playing;
            let button = play_button(st);
            unsafe {
                let update: ButtonsFn = std::mem::transmute(slot(st.list, SLOT_UPDATE_BUTTONS));
                update(st.list, st.hwnd, 1, &button);
            }
        });
    }
}

#[cfg(windows)]
pub use imp::{install, set_playing};

#[cfg(not(windows))]
pub fn install(_hwnd: Option<isize>, _tx: UnboundedSender<Cmd>) {}

#[cfg(not(windows))]
pub fn set_playing(_playing: bool) {}
