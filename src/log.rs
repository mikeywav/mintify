//! Einfaches Log in mintify.log (im Ordner, aus dem Mintify gestartet wurde).

use std::io::Write;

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
        .open("mintify.log")
    {
        let _ = f.write_all(line.as_bytes());
    }
}
