//! Media keys and the Windows media overlay through souvlaki.

use crate::backend::{Cmd, Shared};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

pub fn spawn(hwnd: Option<isize>, tx: UnboundedSender<Cmd>, shared: Shared) {
    std::thread::Builder::new()
        .name("mintify-media".into())
        .spawn(move || {
            let config = PlatformConfig {
                dbus_name: "mintify",
                display_name: "Mintify",
                hwnd: hwnd.map(|h| h as *mut std::ffi::c_void),
            };
            let mut controls = match MediaControls::new(config) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Medientasten nicht verfuegbar: {e:?}");
                    return;
                }
            };
            let attached = controls.attach(move |event: MediaControlEvent| {
                let cmd = match event {
                    MediaControlEvent::Play => Cmd::Resume,
                    MediaControlEvent::Pause => Cmd::Pause,
                    MediaControlEvent::Toggle => Cmd::TogglePause,
                    MediaControlEvent::Next => Cmd::Next,
                    MediaControlEvent::Previous => Cmd::Prev,
                    _ => return,
                };
                let _ = tx.send(cmd);
            });
            if let Err(e) = attached {
                eprintln!("Medientasten nicht verfuegbar: {e:?}");
                return;
            }

            let mut last = u64::MAX;
            loop {
                std::thread::sleep(Duration::from_millis(400));
                let snapshot = shared.lock().ok().and_then(|s| {
                    if s.change_counter == last {
                        return None;
                    }
                    Some((s.change_counter, s.now.clone(), s.playing, s.position_ms()))
                });
                let Some((counter, now, playing, pos)) = snapshot else {
                    continue;
                };
                last = counter;
                if let Some(t) = &now {
                    let _ = controls.set_metadata(MediaMetadata {
                        title: Some(&t.name),
                        artist: Some(&t.artists),
                        album: Some(&t.album),
                        cover_url: t.cover.as_deref(),
                        duration: Some(Duration::from_millis(t.duration_ms as u64)),
                    });
                }
                let progress = Some(MediaPosition(Duration::from_millis(pos as u64)));
                let _ = controls.set_playback(if now.is_none() {
                    MediaPlayback::Stopped
                } else if playing {
                    MediaPlayback::Playing { progress }
                } else {
                    MediaPlayback::Paused { progress }
                });
            }
        })
        .ok();
}
