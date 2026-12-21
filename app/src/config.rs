//! Non-secret settings, saved as JSON in the app's config folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use usage_core::Account;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Auto-refresh interval in minutes; 0 turns auto-refresh off.
    pub refresh_minutes: u32,
    pub close_to_tray: bool,
    /// Launch minimized to the tray at sign-in. On by default; see `startup`.
    pub start_with_windows: bool,
    /// "system", "light" or "dark".
    pub theme: String,
    pub widget: WidgetSettings,
    /// Kept for older config files; updates are always automatic now.
    pub auto_update: bool,
    /// "On this PC" for Claude counts only replies made while that account was
    /// signed in, for people who switch accounts with `/login`.
    pub split_claude_logins: bool,
    /// Also select the Claude Code extension's folder in VS Code user settings.
    pub sync_claude_vscode: bool,
    pub open_codex_vscode: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            refresh_minutes: 5,
            close_to_tray: true,
            start_with_windows: true,
            theme: "system".into(),
            widget: WidgetSettings::default(),
            auto_update: true,
            split_claude_logins: true,
            sync_claude_vscode: false,
            open_codex_vscode: false,
        }
    }
}

/// The small always-on-top strip that sits on the taskbar.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct WidgetSettings {
    pub enabled: bool,
    /// The accounts (and gauges) to show, in order. Any number up to MAX_WIDGET_SLOTS.
    pub slots: Vec<WidgetSlot>,
    /// A second, thinner bar under each slot for its weekly limit. Off by default.
    pub weekly_bar: bool,
    /// Hovering an item shows its details card. When off, a click shows it instead.
    pub hover_card: bool,
}

impl Default for WidgetSettings {
    fn default() -> Self {
        WidgetSettings { enabled: false, slots: Vec::new(), weekly_bar: false, hover_card: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSlot {
    pub account_id: String,
    /// Follow this account's CLI provider. Missing in pre-profile settings.
    #[serde(default)]
    pub follow_active: Option<bool>,
    /// Which gauge to show; `None` means the tightest one.
    #[serde(default)]
    pub meter: Option<String>,
}

/// Plenty for a taskbar; each slot is about 70 px wide.
pub const MAX_WIDGET_SLOTS: usize = 8;

impl Settings {
    pub fn sanitized(mut self) -> Self {
        if self.refresh_minutes != 0 {
            self.refresh_minutes = self.refresh_minutes.clamp(1, 240);
        }
        if !["system", "light", "dark"].contains(&self.theme.as_str()) {
            self.theme = "system".into();
        }
        self.widget.slots.retain(|s| !s.account_id.is_empty() && s.account_id.len() <= 64);
        self.widget.slots.truncate(MAX_WIDGET_SLOTS);
        for s in &mut self.widget.slots {
            s.meter = s.meter.take().filter(|m| !m.is_empty() && m.len() <= 120);
        }
        self
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub accounts: Vec<Account>,
    pub settings: Settings,
    /// Where the user dragged the widget (physical pixels). `None` docks it next to the clock.
    pub widget_position: Option<(i32, i32)>,
}

impl Config {
    /// Preserve side-by-side comparisons in old layouts. Multiple gauges for
    /// one profile should still move together.
    fn migrate_widget_slots(&mut self) {
        let slots = &mut self.settings.widget.slots;
        for account in &self.accounts {
            if !slots.iter().any(|s| s.account_id == account.id && s.follow_active.is_none()) {
                continue;
            }
            let follow = crate::profiles::cli(account.kind).is_some()
                && !self.accounts.iter().any(|other| {
                    other.kind == account.kind && other.id != account.id
                        && slots.iter().any(|s| s.account_id == other.id)
                });
            for slot in slots.iter_mut().filter(|s| s.account_id == account.id) {
                slot.follow_active.get_or_insert(follow);
            }
        }
    }
}

pub fn load(path: &Path) -> Config {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Config>(&s).ok())
        .map(|mut c| {
            c.settings = c.settings.sanitized();
            c.migrate_widget_slots();
            c
        })
        .unwrap_or_default()
}

/// Writes atomically (temp file + rename) so a crash never leaves a half-written config.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create config folder: {e}"))?;
    }
    let json = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
    let tmp: PathBuf = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("Could not save settings: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Could not save settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use usage_core::ProviderKind::{ClaudePlan, CodexPlan};

    #[test]
    fn legacy_gauges_follow_together_but_comparisons_stay_pinned() {
        let mut config = Config::default();
        for (id, kind) in [("c1", ClaudePlan), ("c2", ClaudePlan), ("x1", CodexPlan), ("x2", CodexPlan)] {
            config.accounts.push(Account {
                id: id.into(), kind, label: id.into(), monthly_budget: None, data_path: None,
            });
        }
        config.settings.widget.slots = serde_json::from_str(r#"[
            {"accountId":"c1","meter":"Session"}, {"accountId":"c1","meter":"Weekly"},
            {"accountId":"x1"}, {"accountId":"x2"}, {"accountId":"c1","followActive":false}
        ]"#).unwrap();
        config.migrate_widget_slots();
        let flags: Vec<_> = config.settings.widget.slots.iter().map(|s| s.follow_active.unwrap()).collect();
        assert_eq!(flags, [true, true, false, false, false]);
    }
}
