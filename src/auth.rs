//! OAuth login through the browser. The refresh token is stored locally
//! so you only have to log in once.

use anyhow::{anyhow, Result};
use librespot_oauth::{OAuthClient, OAuthClientBuilder, OAuthToken};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Client ID of the official Spotify desktop app (same as librespot/ncspot use).
pub const SPOTIFY_CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const REDIRECT_URI: &str = "http://127.0.0.1:8898/login";
/// Has to match the redirect URI in your Spotify developer app exactly.
pub const WEB_REDIRECT_URI: &str = "http://127.0.0.1:8899/login";
const WEB_SCOPES: &[&str] = &[
    "user-read-private",
    "user-read-playback-state",
    "user-modify-playback-state",
    "playlist-read-private",
    "playlist-read-collaborative",
    "user-library-read",
    "user-library-modify",
    "playlist-modify-public",
    "playlist-modify-private",
];
const SCOPES: &[&str] = &[
    "streaming",
    "user-read-private",
    "user-read-email",
    "playlist-read-private",
    "playlist-read-collaborative",
    "user-library-read",
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-recently-played",
];

#[derive(Serialize, Deserialize)]
struct Stored {
    refresh_token: String,
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("mintify")
}

fn token_file() -> PathBuf {
    config_dir().join("token.json")
}

fn web_token_file() -> PathBuf {
    // bumped when the scopes change, so the next start asks for a fresh login once
    config_dir().join("webtoken3.json")
}

fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Config {
    pub client_id: Option<String>,
    #[serde(default)]
    pub soloist_path: Option<String>,
    #[serde(default)]
    pub soloist_key: Option<String>,
}

pub fn save_config(cfg: &Config) {
    let _ = std::fs::create_dir_all(config_dir());
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(config_file(), json);
    }
}

pub fn load_config() -> Config {
    std::fs::read_to_string(config_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn client_id() -> Option<String> {
    load_config()
        .client_id
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() >= 20)
}

pub fn save_client_id(id: &str) {
    let mut cfg = load_config();
    cfg.client_id = Some(id.trim().to_string());
    save_config(&cfg);
    // drop the old web login in case the ID changed
    let _ = std::fs::remove_file(web_token_file());
}

/// OAuth client for the Web API (your own developer app)
pub fn web_client(client_id: &str) -> Result<OAuthClient> {
    OAuthClientBuilder::new(client_id, WEB_REDIRECT_URI, WEB_SCOPES.to_vec())
        .open_in_browser()
        .with_custom_message(
            "Mintify ist jetzt mit deiner Spotify-App verbunden. Du kannst diesen Tab schliessen.",
        )
        .build()
        .map_err(|e| anyhow!("OAuth-Client (Web API) konnte nicht erstellt werden: {e}"))
}

pub fn client() -> Result<OAuthClient> {
    OAuthClientBuilder::new(SPOTIFY_CLIENT_ID, REDIRECT_URI, SCOPES.to_vec())
        .open_in_browser()
        .with_custom_message(
            "Angemeldet! Du kannst diesen Tab schliessen und zu Mintify zurueckkehren.",
        )
        .build()
        .map_err(|e| anyhow!("OAuth-Client konnte nicht erstellt werden: {e}"))
}

/// Refresh the stored login, otherwise start the browser login.
pub async fn login(client: &OAuthClient) -> Result<OAuthToken> {
    login_with(client, token_file()).await
}

pub async fn web_login(client: &OAuthClient) -> Result<OAuthToken> {
    login_with(client, web_token_file()).await
}

async fn login_with(client: &OAuthClient, file: PathBuf) -> Result<OAuthToken> {
    if let Some(stored) = load(&file) {
        match client.refresh_token_async(&stored.refresh_token).await {
            Ok(mut t) => {
                // Spotify often leaves the refresh token out of the answer.
                // Without this the next refresh fails with "refresh_token must be supplied".
                if t.refresh_token.is_empty() {
                    t.refresh_token = stored.refresh_token.clone();
                }
                save(&t, &file);
                return Ok(t);
            }
            Err(e) => {
                crate::applog::log(format!(
                    "Stored login no longer valid, logging in again: {e}"
                ));
                let _ = std::fs::remove_file(&file);
            }
        }
    }
    let t = client
        .get_access_token_async()
        .await
        .map_err(|e| anyhow!("Anmeldung fehlgeschlagen: {e}"))?;
    save(&t, &file);
    Ok(t)
}

/// Why a token refresh failed.
pub enum RefreshError {
    /// Login is gone for good (revoked, expired, no refresh token): log in again.
    Expired(String),
    /// Network hiccup or Spotify server trouble: just try again later.
    Temporary(String),
}

pub async fn refresh(
    client: &OAuthClient,
    old: &OAuthToken,
) -> std::result::Result<OAuthToken, RefreshError> {
    refresh_with(client, old, token_file()).await
}

pub async fn web_refresh(
    client: &OAuthClient,
    old: &OAuthToken,
) -> std::result::Result<OAuthToken, RefreshError> {
    refresh_with(client, old, web_token_file()).await
}

async fn refresh_with(
    client: &OAuthClient,
    old: &OAuthToken,
    file: PathBuf,
) -> std::result::Result<OAuthToken, RefreshError> {
    // Fall back to the saved refresh token if the one in memory is empty
    let refresh_token = if !old.refresh_token.is_empty() {
        old.refresh_token.clone()
    } else if let Some(stored) = load(&file) {
        stored.refresh_token
    } else {
        return Err(RefreshError::Expired("no refresh token stored".into()));
    };

    let mut last = String::new();
    for attempt in 0..3 {
        match client.refresh_token_async(&refresh_token).await {
            Ok(mut t) => {
                if t.refresh_token.is_empty() {
                    t.refresh_token = refresh_token.clone();
                }
                save(&t, &file);
                return Ok(t);
            }
            Err(e) => {
                last = e.to_string();
                crate::applog::log(format!(
                    "Token refresh failed (attempt {}): {last}",
                    attempt + 1
                ));
                let lower = last.to_lowercase();
                if lower.contains("invalid_grant")
                    || lower.contains("invalid_request")
                    || lower.contains("invalid_client")
                    || lower.contains("revoked")
                {
                    let _ = std::fs::remove_file(&file);
                    return Err(RefreshError::Expired(last));
                }
                tokio::time::sleep(std::time::Duration::from_secs(2 << attempt)).await;
            }
        }
    }
    Err(RefreshError::Temporary(last))
}

fn load(file: &PathBuf) -> Option<Stored> {
    let s = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(&s).ok()
}

fn save(t: &OAuthToken, file: &PathBuf) {
    if t.refresh_token.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(config_dir());
    let s = Stored {
        refresh_token: t.refresh_token.clone(),
    };
    if let Ok(json) = serde_json::to_string(&s) {
        let _ = std::fs::write(file, json);
    }
}

pub fn logout() {
    let _ = std::fs::remove_file(token_file());
    let _ = std::fs::remove_file(web_token_file());
}
