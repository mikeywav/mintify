//! Simple log at %APPDATA%\mintify\mintify.log.
//! Also captures librespot's own log output.

use std::io::Write;

struct FileLogger;

impl ::log::Log for FileLogger {
    fn enabled(&self, m: &::log::Metadata) -> bool {
        m.target().starts_with("librespot") && m.level() <= ::log::Level::Info
    }
    fn log(&self, r: &::log::Record) {
        if self.enabled(r.metadata()) {
            log(format!("{} [{}] {}", r.level(), r.target(), r.args()));
        }
    }
    fn flush(&self) {}
}

static LOGGER: FileLogger = FileLogger;

pub fn init() {
    let _ = ::log::set_logger(&LOGGER).map(|()| ::log::set_max_level(::log::LevelFilter::Info));
}

/// Lives in the config folder since the install folder is read-only.
pub fn log_path() -> std::path::PathBuf {
    let dir = crate::auth::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir.join("mintify.log")
}

pub fn log(msg: impl AsRef<str>) {
    let line = format!(
        "[{}] {}\n",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        msg.as_ref()
    );
    eprint!("{line}");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}
