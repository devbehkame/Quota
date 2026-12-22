//! Self-updating: every hour, check the latest GitHub release and, when a
//! newer signed version exists, download and install it silently (no installer
//! window), then restart. Updates are verified against the public key built
//! into the app, so only builds signed with the project's private key (kept in
//! GitHub Actions secrets) can be installed. An update never interrupts someone
//! using the window: it waits (up to an hour) until the window is closed or
//! in the background, and restarts into the tray if that's where the app was.

use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::prelude::{Engine, BASE64_STANDARD};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::app::{AppHandle, Event, MINIMIZED_ARG, VERSION};

/// Where releases are published. CI sets this for repositories that release elsewhere.
const RELEASE_REPO: &str = match option_env!("QUOTA_RELEASE_REPO") {
    Some(repo) => repo,
    None => "devbehkame/usagecheck",
};
/// The minisign public key every update must be signed for. Installed copies
/// trust only this key, so it can't change.
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDdDNUExQjFBNjY4MzIyQ0QKUldUTklvTm1HaHRhZkhQTm05ZlpySkVxVWJKOXRRNG52c2pEb0ljZWczK2VpWmRqYXpaT0xGU0EK";

/// Linux builds ship as a .deb, which the updater can't install.
const MANUAL_UPDATES: bool = cfg!(target_os = "linux");
const MANUAL_MESSAGE: &str = "On Linux, install new versions from the Releases page (the .deb file).";

const EVERY: Duration = Duration::from_secs(60 * 60);
/// Sooner when a check failed, or an update waits for the window to be done with.
const RETRY: Duration = Duration::from_secs(5 * 60);
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(20);
/// How long an automatic install may wait for the user to stop using the window.
const MAX_DEFER: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Installing,
    Error,
}

#[derive(Clone, Default, Debug)]
pub struct UpdateStatus {
    pub stage: Stage,
    pub new_version: Option<String>,
    pub message: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
}

/// `latest.json`, as published with each release.
#[derive(Deserialize)]
struct Manifest {
    version: String,
    platforms: std::collections::HashMap<String, Download>,
}

#[derive(Deserialize, Clone)]
struct Download {
    url: String,
    signature: String,
}

struct Update {
    version: String,
    download: Download,
}

#[derive(Default)]
pub struct UpdaterState {
    status: Mutex<UpdateStatus>,
    busy: tokio::sync::Mutex<()>,
    /// When an automatic install was first postponed because the window was in use.
    deferred_since: Mutex<Option<Instant>>,
}

fn set(app: &AppHandle, f: impl FnOnce(&mut UpdateStatus)) {
    let status = {
        let mut s = app.updater.status.lock().unwrap();
        f(&mut s);
        s.clone()
    };
    app.emit(Event::Update(status));
}

pub fn spawn(app: AppHandle) {
    // Development builds aren't released, so there is nothing to update to.
    if cfg!(debug_assertions) {
        return;
    }
    // The .deb can't replace itself; new versions are installed from Releases.
    if MANUAL_UPDATES {
        set(&app, |s| s.message = Some(MANUAL_MESSAGE.into()));
        return;
    }
    app.clone().spawn(async move {
        tokio::time::sleep(FIRST_CHECK_AFTER).await;
        loop {
            let done = check(&app, true).await.stage == Stage::UpToDate;
            tokio::time::sleep(if done { EVERY } else { RETRY }).await;
        }
    });
}

/// GitHub sends release downloads through a redirect, so this client follows
/// them (unlike the one that carries keys), still only over HTTPS.
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .user_agent(concat!("Quota/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

/// "1.2.30" as numbers, so 0.1.9 < 0.1.10. Anything else isn't a release version.
fn parse_version(v: &str) -> Option<[u64; 3]> {
    let mut parts = v.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

fn newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

async fn get(url: &str) -> Result<reqwest::Response, String> {
    let response = client()?.get(url).send().await.map_err(|e| {
        if e.is_connect() || e.is_timeout() { "connect".to_string() } else { e.to_string() }
    })?;
    response.error_for_status().map_err(|e| e.to_string())
}

async fn find() -> Result<Option<Update>, String> {
    let url = format!("https://github.com/{RELEASE_REPO}/releases/latest/download/latest.json");
    let manifest: Manifest = get(&url).await?.json().await.map_err(|e| e.to_string())?;
    if !newer(&manifest.version, VERSION) {
        return Ok(None);
    }
    let download = manifest.platforms.get("windows-x86_64").cloned().ok_or("This release has no Windows installer.")?;
    Ok(Some(Update { version: manifest.version, download }))
}

/// Checks `data` against a signature and key as the release tools write them
/// (minisign text, in base64).
fn verify(data: &[u8], signature: &str, public_key: &str) -> Result<(), String> {
    let text = |b64: &str| -> Option<String> { String::from_utf8(BASE64_STANDARD.decode(b64.trim()).ok()?).ok() };
    let bad = |_| "signature mismatch".to_string();
    let key = minisign_verify::PublicKey::decode(&text(public_key).ok_or("bad public key")?).map_err(bad)?;
    let signature = minisign_verify::Signature::decode(&text(signature).ok_or("bad signature")?).map_err(bad)?;
    key.verify(data, &signature, true).map_err(bad)
}

/// Downloads and verifies the installer, then starts it. It closes Quota,
/// installs silently and starts the new version.
async fn install(update: &Update, minimized: bool) -> Result<(), String> {
    let bytes = get(&update.download.url).await?.bytes().await.map_err(|e| e.to_string())?;
    verify(&bytes, &update.download.signature, PUBLIC_KEY)?;
    // A fresh folder, so nothing already in Temp can stand in for the installer.
    let dir = std::env::temp_dir().join(format!("quota-update-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).map_err(|e| format!("Could not save the update: {e}"))?;
    let installer = dir.join(format!("Quota_{}_x64-setup.exe", update.version));
    std::fs::write(&installer, &bytes).map_err(|e| format!("Could not save the update: {e}"))?;
    let mut command = std::process::Command::new(&installer);
    command.args(["/S", "/R", "/UPDATE"]);
    if minimized {
        command.args(["/ARGS", MINIMIZED_ARG]);
    }
    command.spawn().map(drop).map_err(|e| format!("Could not start the installer: {e}"))
}

/// Checks for a newer release and installs it. Automatic installs wait while
/// the window is being used.
pub async fn check(app: &AppHandle, automatic: bool) -> UpdateStatus {
    let Ok(_guard) = app.updater.busy.try_lock() else {
        return current(app);
    };
    set(app, |s| {
        s.stage = Stage::Checking;
        s.message = None;
    });
    let update = match find().await {
        Ok(Some(update)) => update,
        Ok(None) => {
            set(app, |s| {
                s.stage = Stage::UpToDate;
                s.new_version = None;
                s.checked_at = Some(Utc::now());
            });
            return current(app);
        }
        Err(e) => {
            set(app, |s| {
                s.stage = Stage::Error;
                s.message = Some(friendly(&e));
                s.checked_at = Some(Utc::now());
            });
            return current(app);
        }
    };

    if automatic && app.main_focused.load(Ordering::Relaxed) {
        let waited = app.updater.deferred_since.lock().unwrap().get_or_insert_with(Instant::now).elapsed();
        if waited < MAX_DEFER {
            set(app, |s| {
                s.stage = Stage::Available;
                s.new_version = Some(update.version);
                s.message = Some("Installs automatically once you're done with this window.".into());
                s.checked_at = Some(Utc::now());
            });
            return current(app);
        }
    }
    *app.updater.deferred_since.lock().unwrap() = None;

    set(app, |s| {
        s.stage = Stage::Downloading;
        s.new_version = Some(update.version.clone());
        s.message = None;
        s.checked_at = Some(Utc::now());
    });
    // Restart into the tray if the app was only in the tray when it updated.
    let minimized = !app.main_open.load(Ordering::Relaxed);
    match install(&update, minimized).await {
        Ok(()) => {
            set(app, |s| s.stage = Stage::Installing);
            app.emit(Event::Quit);
        }
        Err(e) => set(app, |s| {
            s.stage = Stage::Error;
            s.message = Some(friendly(&e));
        }),
    }
    current(app)
}

pub fn current(app: &AppHandle) -> UpdateStatus {
    app.updater.status.lock().unwrap().clone()
}

fn friendly(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("404") || lower.contains("not found") {
        "No published release found yet (or the release page isn't public).".into()
    } else if lower.contains("signature") {
        "An update was found but its signature didn't match, so it was not installed.".into()
    } else if lower.contains("dns") || lower.contains("connect") || lower.contains("timed out") {
        "Couldn't reach GitHub to check for updates.".into()
    } else {
        raw.chars().take(160).collect()
    }
}

/// "Check now" in Settings: installs straight away if a newer version exists.
pub async fn check_for_updates(app: AppHandle) -> UpdateStatus {
    if cfg!(debug_assertions) {
        set(&app, |s| {
            s.stage = Stage::Error;
            s.message = Some("Updates are only available in released builds.".into());
        });
        return current(&app);
    }
    if MANUAL_UPDATES {
        set(&app, |s| {
            s.stage = Stage::Idle;
            s.message = Some(MANUAL_MESSAGE.into());
        });
        return current(&app);
    }
    check(&app, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("0.1.10", "0.1.9"));
        assert!(newer("v0.2.0", "0.1.99"));
        assert!(!newer("0.1.9", "0.1.9"));
        assert!(!newer("0.1.8", "0.1.9"));
        assert!(!newer("0.1.x", "0.1.9"));
        assert!(!newer("0.1.10.1", "0.1.9"));
    }

    // Made by `tauri signer` with a throwaway key: the format existing releases use.
    #[test]
    fn only_untouched_installers_signed_with_the_key_pass() {
        let key = include_str!("../tests/update/key.pub");
        let signature = include_str!("../tests/update/installer.bin.sig");
        let data = include_bytes!("../tests/update/installer.bin");
        assert!(verify(data, signature, key).is_ok());
        assert!(verify(b"tampered", signature, key).is_err());
        assert!(verify(data, signature, PUBLIC_KEY).is_err());
        assert!(verify(data, "not base64!", key).is_err());
    }
}
