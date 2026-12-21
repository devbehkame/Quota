//! "Start with Windows". The choice is kept in Settings as well as in the
//! registry's Run key, because the Run entry alone gets lost: running the setup
//! again over an installed copy uninstalls it first, which deletes the entry, and
//! the entry points at one exe path. So on every start, if the setting is on and
//! the entry is missing or points at another exe, Quota writes it again. An entry
//! that's there but switched off in Task Manager → Startup apps is left alone.
//!
//! The entry must pass `--minimized`, or Quota opens its window at sign-in
//! instead of starting in the tray. One that points at Quota without it is
//! rewritten in place, which keeps its Task Manager on/off state.

use auto_launch::{AutoLaunch, AutoLaunchBuilder};

use crate::app::{AppHandle, MINIMIZED_ARG};

/// The entry's name, unchanged since the first release so an existing one is reused.
const NAME: &str = "Quota";

#[cfg(windows)]
pub const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// The startup entry for this exe (a Run value on Windows, an autostart file on Linux).
fn entry() -> Result<AutoLaunch, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("Quota's own path isn't valid Unicode.")?;
    // The Run value is a command line, so a path with spaces needs quotes.
    let exe = if cfg!(windows) { format!("\"{exe}\"") } else { exe.to_string() };
    AutoLaunchBuilder::new()
        .set_app_name(NAME)
        .set_app_path(&exe)
        .set_args(&[MINIMIZED_ARG])
        .build()
        .map_err(|e| e.to_string())
}

pub fn enabled() -> bool {
    entry().is_ok_and(|e| e.is_enabled().unwrap_or(false))
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    // A dev build would register itself over the installed app.
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let entry = entry()?;
    if on { entry.enable() } else { entry.disable() }.map_err(|e| e.to_string())
}

#[cfg(windows)]
pub fn sync(app: &AppHandle) {
    // A dev build would register target\debug\Quota.exe.
    if cfg!(debug_assertions) {
        return;
    }
    if !app.state.config.lock().unwrap().settings.start_with_windows {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    match crate::registry::get_string(RUN_KEY, NAME).map(|cmd| cmd.to_lowercase()) {
        Some(cmd) if cmd.contains(&exe.to_lowercase()) => {
            if !cmd.split_whitespace().any(|a| a.trim_matches('"') == MINIMIZED_ARG) {
                crate::registry::set_string(RUN_KEY, NAME, &format!("\"{exe}\" {MINIMIZED_ARG}"));
            }
        }
        _ => {
            let _ = set_enabled(true);
        }
    }
}

#[cfg(not(windows))]
pub fn sync(_app: &AppHandle) {}
