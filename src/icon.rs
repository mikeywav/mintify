//! Custom app/tray icon: the picked image gets cropped to a square
//! and saved as icon.png in the config folder.

use anyhow::{anyhow, Result};
use image::imageops::FilterType;
use std::path::{Path, PathBuf};

pub fn custom_path() -> PathBuf {
    crate::auth::config_dir().join("icon.png")
}

pub fn is_custom() -> bool {
    custom_path().is_file()
}

/// RGBA pixels of the current icon at the given size (custom image or the default).
pub fn rgba(size: u32) -> Vec<u8> {
    if let Ok(img) = image::open(custom_path()) {
        return img
            .resize_exact(size, size, FilterType::Lanczos3)
            .to_rgba8()
            .into_raw();
    }
    default_image()
        .map(|img| {
            img.resize_exact(size, size, FilterType::Lanczos3)
                .to_rgba8()
                .into_raw()
        })
        .unwrap_or_else(|| crate::logo::leaf_rgba(size))
}

/// Default icon (pastel green circle with a white leaf), embedded in the exe
const DEFAULT_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn default_image() -> Option<image::DynamicImage> {
    image::load_from_memory(DEFAULT_PNG).ok()
}

/// Crops the image to a centered square and saves it as a 256x256 PNG.
pub fn set_custom(src: &Path) -> Result<()> {
    let img = image::open(src).map_err(|e| anyhow!("Bild konnte nicht geladen werden: {e}"))?;
    let square = img.resize_to_fill(256, 256, FilterType::Lanczos3);
    std::fs::create_dir_all(crate::auth::config_dir())?;
    square
        .save_with_format(custom_path(), image::ImageFormat::Png)
        .map_err(|e| anyhow!("Icon konnte nicht gespeichert werden: {e}"))?;
    Ok(())
}

pub fn reset() {
    let _ = std::fs::remove_file(custom_path());
}
