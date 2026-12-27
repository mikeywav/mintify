<p align="center">
  <img src="assets/icon.png" width="110" alt="Mintify">
</p>

<h1 align="center">Mintify</h1>

<p align="center">A lightweight Spotify client for Windows, written in Rust.</p>

---

I got tired of the official Spotify app eating 400+ MB of RAM in the background while I wasn't even listening to anything, so I built my own. Mintify uses egui instead of a browser engine and plays music through Spotify Soloist, Spotify's own headless player.

**This is a personal project and not affiliated with Spotify in any way.** Spotify is a trademark of Spotify AB, and all music and content belong to Spotify and the respective rights holders. You need **Spotify Premium** to play music.

## What it does

- Browse your playlists and liked songs, search for tracks
- Like songs, add them to your playlists, open artist and album pages
- Synced lyrics (from LRCLIB) and a lightly animated UI
- Playback through Spotify Soloist (downloaded from Spotify on first launch and kept up to date automatically)
- Tray icon, a small always-on-top mini player, media keys, play/pause/skip buttons in the taskbar preview
- Themes, a color editor and layout options (player bar top or bottom, sidebar left or right, sizes, etc.)
- Custom app/tray icon from any image

## Install

Grab `Mintify-Setup-x.y.z.exe` from the [releases page](../../releases) and run it.

The installer isn't signed, so Windows SmartScreen will probably complain. Click "More info" and then "Run anyway".

## First launch

Spotify doesn't let third-party apps use a shared key anymore, so you need to set up two things yourself. It takes about five minutes and Mintify walks you through it.

1. Go to the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) and create an app. Add `http://127.0.0.1:8899/login` as a redirect URI and tick **Web API**. Paste the Client ID into Mintify.
2. In the same dashboard, generate a **Soloist API key** and paste it into Mintify under Settings.
3. Open the regular Spotify app once, play something and pick **Mintify** from the device list. You only have to do this the first time.

## Themes

Themes are JSON files in `%APPDATA%\mintify\themes`. The format is the same one Spotifast uses, so those themes work too.

```json
{
  "base": "dark",
  "colors": {
    "window": "#000000",
    "accent": "#FFFFFF",
    "on_accent": "#000000"
  }
}
```

Anything you leave out falls back to the base palette. Available keys: `window`, `panel`, `surface`, `surface_hover`, `surface_active`, `outline`, `text`, `secondary`, `dim`, `accent`, `accent_hover`, `on_accent`, `danger`, `warning`.

You can also build a theme in the app (Settings > Appearance) and save it from there.

## Building from source

You need [Rust](https://rustup.rs) with the MSVC toolchain.

```powershell
cargo build --release
```

To build the installer (installs Inno Setup through winget if it's missing):

```powershell
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

## License

MIT, see [LICENSE](LICENSE).
