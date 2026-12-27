//! What the UI can ask the backend to do. Every input is validated here.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{Days, Local, Utc};
use usage_core::providers::tokens::{LogCache, ProjectUsage};
use usage_core::{Account, LocalDetection, ProviderKind, Snapshot};
use zeroize::Zeroizing;

use crate::app::{AppHandle, Event};
use crate::config::{self, Config, Settings};
use crate::{profiles, refresh, secrets, tray, widget};

pub struct AppState {
    pub client: usage_core::HttpClient,
    pub config_path: std::path::PathBuf,
    pub config: Mutex<Config>,
    pub snapshots: Mutex<HashMap<String, Snapshot>>,
    pub locks: refresh::AccountLocks,
    pub pace: refresh::Pacing,
    pub schedule_changed: tokio::sync::Notify,
    /// Held while the active profile changes, here and in VS Code, so two changes can't mix.
    pub profile: tokio::sync::Mutex<()>,
}

impl AppState {
    pub fn account(&self, id: &str) -> Result<Account, String> {
        self.config
            .lock()
            .unwrap()
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| "That account no longer exists.".to_string())
    }

    pub fn persist(&self, cfg: &Config) -> Result<(), String> {
        config::save(&self.config_path, cfg)
    }
}

#[derive(Clone)]
pub struct AccountView {
    pub(crate) account: Account,
    pub(crate) has_secret: bool,
    pub(crate) profile_active: bool,
}

pub(crate) fn view(mut account: Account) -> AccountView {
    let has_secret = secrets::exists(&account.id);
    let mut profile_active = false;
    if let Some(cli) = profiles::cli(account.kind) {
        if account.data_path.is_none() {
            account.data_path = cli.inherited().ok();
        }
        profile_active = !has_secret && account.data_path.as_deref().is_some_and(|p| cli.active(p));
    }
    AccountView { account, has_secret, profile_active }
}

fn check_profile(cfg: &Config, account: &Account) -> Result<(), String> {
    let Some(cli) = profiles::cli(account.kind) else { return Ok(()) };
    let Some(path) = account.data_path.as_deref() else { return Ok(()) };
    for other in cfg.accounts.iter().filter(|a| a.kind == account.kind && a.id != account.id) {
        let folder = other.data_path.clone().or_else(|| cli.inherited().ok());
        if folder.as_deref().is_some_and(|p| profiles::same_folder(p, path)) && !secrets::exists(&other.id) {
            return Err(format!("“{}” already tracks that folder. Choose another folder or create a new profile.", other.label));
        }
    }
    Ok(())
}

pub struct AppView {
    pub accounts: Vec<AccountView>,
    pub settings: Settings,
    pub snapshots: Vec<Snapshot>,
    pub detected: LocalDetection,
    pub detected_folders: HashMap<ProviderKind, String>,
}

pub struct AccountInput {
    pub kind: ProviderKind,
    pub label: String,
    pub monthly_budget: Option<f64>,
    pub data_path: Option<String>,
    /// A new key to store. Empty or missing means "keep the saved key".
    pub secret: Option<String>,
}

struct CleanInput {
    kind: ProviderKind,
    label: String,
    monthly_budget: Option<f64>,
    data_path: Option<String>,
    secret: Option<Zeroizing<String>>,
}

fn default_label(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::ClaudePlan => "Claude",
        ProviderKind::CodexPlan => "ChatGPT",
        ProviderKind::AnthropicApi => "Anthropic API",
        ProviderKind::OpenaiApi => "OpenAI API",
        ProviderKind::Openrouter => "OpenRouter",
        ProviderKind::Deepseek => "DeepSeek",
        ProviderKind::Copilot => "GitHub Copilot",
        ProviderKind::Antigravity => "Antigravity",
        ProviderKind::Cursor => "Cursor",
    }
}

fn clean(input: AccountInput) -> Result<CleanInput, String> {
    let secret = input.secret.map(Zeroizing::new);
    let label: String = input.label.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    let label = if label.is_empty() { default_label(input.kind).to_string() } else { label };

    let monthly_budget = match input.monthly_budget {
        None => None,
        Some(b) if !b.is_finite() || !(0.0..=10_000_000.0).contains(&b) => {
            return Err("Budget must be a positive amount.".into())
        }
        Some(b) if b == 0.0 || !input.kind.supports_budget() => None,
        Some(b) => Some(b),
    };

    let data_path = match input.data_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        None => profiles::cli(input.kind).map(|cli| cli.default_path()).transpose()?,
        Some(_) if !input.kind.uses_local_folder() => None,
        Some(p) if p.len() > 1024 || !Path::new(p).is_absolute() => {
            return Err("Folder must be a full path, like C:\\Users\\you\\.claude".into())
        }
        Some(p) if !Path::new(p).is_dir() => return Err(format!("Folder not found: {p}")),
        Some(p) => Some(p.to_string()),
    };

    let secret = match secret.as_deref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => Some(Zeroizing::new(secrets::validate(s)?.to_string())),
    };

    Ok(CleanInput { kind: input.kind, label, monthly_budget, data_path, secret })
}

/// Run on a blocking worker: detecting installed tools scans processes.
pub fn get_state(app: AppHandle) -> AppView {
    let state = &app.state;
    let (accounts, settings) = {
        let cfg = state.config.lock().unwrap();
        (cfg.accounts.clone(), cfg.settings.clone())
    };
    let snapshots = state.snapshots.lock().unwrap().values().cloned().collect();
    AppView {
        accounts: accounts.into_iter().map(view).collect(),
        settings,
        snapshots,
        detected: usage_core::detect_local(),
        detected_folders: [ProviderKind::ClaudePlan, ProviderKind::CodexPlan]
            .into_iter()
            .filter_map(|k| Some((k, profiles::cli(k)?.inherited().ok()?)))
            .collect(),
    }
}

pub fn add_account(app: AppHandle, input: AccountInput) -> Result<AccountView, String> {
    let state = &app.state;
    let input = clean(input)?;
    if input.kind.requires_secret() && input.secret.is_none() {
        return Err("Paste an API key to add this account.".into());
    }
    let account = Account {
        id: uuid::Uuid::new_v4().to_string(),
        kind: input.kind,
        label: input.label,
        monthly_budget: input.monthly_budget,
        data_path: input.data_path,
    };
    let mut cfg = state.config.lock().unwrap();
    if let Some(s) = &input.secret {
        secrets::set(&account.id, s)?;
    } else {
        check_profile(&cfg, &account)?;
    }
    cfg.accounts.push(account.clone());
    if let Err(e) = state.persist(&cfg) {
        cfg.accounts.pop();
        let _ = secrets::delete(&account.id);
        return Err(e);
    }
    drop(cfg);
    state.schedule_changed.notify_one();
    widget::notify(&app);
    Ok(view(account))
}

pub struct Switched {
    pub accounts: Vec<AccountView>,
    /// Why new sessions may still use another account.
    pub warning: Option<String>,
}

/// Points the CLI, and VS Code if it's linked, at a profile's folder. Returns
/// `false` if new terminals may not have it yet.
fn activate(cli: &profiles::Cli, dir: &Path, sync_vscode: bool) -> Result<bool, String> {
    #[cfg(windows)]
    if sync_vscode {
        let change = crate::vscode::Change::apply(Some(dir))?;
        return cli.activate(dir).map_err(|error| change.rollback(error));
    }
    #[cfg(not(windows))]
    let _ = sync_vscode;
    cli.activate(dir)
}

pub async fn switch_profile(app: AppHandle, id: String) -> Result<Switched, String> {
    let state = &app.state;
    let _changing = state.profile.lock().await;
    let (accounts, cli, dir, sync_vscode) = {
        let mut cfg = state.config.lock().unwrap();
        let mut next = cfg.clone();
        let idx = next.accounts.iter().position(|a| a.id == id).ok_or("That account no longer exists.")?;
        let kind = next.accounts[idx].kind;
        let cli = profiles::cli(kind).ok_or("This account doesn't support CLI profiles.")?;
        if secrets::exists(&id) {
            return Err("Token overrides only affect Quota. Choose a CLI sign-in instead.".into());
        }
        if next.accounts.iter().any(|a| a.kind == kind && a.data_path.is_none()) {
            profiles::pin(&mut next.accounts, kind, &cli.inherited()?);
        }
        let (cli, dir) = profiles::target(&next.accounts[idx])?;
        if next.accounts != cfg.accounts {
            state.persist(&next)?;
            *cfg = next;
        }
        let sync_vscode = cfg!(windows) && kind == ProviderKind::ClaudePlan && cfg.settings.sync_claude_vscode;
        (cfg.accounts.clone(), cli, dir, sync_vscode)
    };
    // Without the config lock: this tells every open window, Quota's own too, and
    // waits for the slow ones. The interface needs the lock to answer.
    let warning = tokio::task::spawn_blocking(move || {
        activate(&cli, &dir, sync_vscode).map(|noticed| switch_warning(&cli, noticed))
    })
    .await
    .unwrap_or_else(|_| Err("Something went wrong.".into()))?;
    app.emit(Event::HideCard);
    widget::notify(&app);
    Ok(Switched { accounts: accounts.into_iter().map(view).collect(), warning })
}

fn switch_warning(cli: &profiles::Cli, noticed: bool) -> Option<String> {
    if !noticed {
        return Some(
            "Windows Explorer is busy, so new terminals may still use the previous account. Wait a minute, or restart Explorer."
                .into(),
        );
    }
    #[cfg(windows)]
    if let Some(name) = cli.overridden_by() {
        return Some(format!(
            "{name} is set in Windows' environment variables, so Claude may use that instead. Remove it to use this account."
        ));
    }
    #[cfg(not(windows))]
    let _ = cli;
    None
}

pub async fn open_codex_vscode(app: AppHandle, id: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        let account = app.state.account(&id)?;
        let local = crate::app::local_data_dir().ok_or("Could not locate your local app data folder.")?;
        crate::codex_vscode::open(account, &local)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, id);
        Err("Codex profile windows are available on Windows.".into())
    }
}

pub async fn update_account(
    app: AppHandle,
    id: String,
    input: AccountInput,
) -> Result<AccountView, String> {
    let state = &app.state;
    let input = clean(input)?;
    // A refresh for the old folder must finish before its cached state is discarded.
    let lock = state.locks.lock().unwrap().entry(id.clone()).or_default().clone();
    let _guard = lock.lock().await;
    let mut cfg = state.config.lock().unwrap();
    let idx = cfg.accounts.iter().position(|a| a.id == id).ok_or("That account no longer exists.")?;
    if cfg.accounts[idx].kind != input.kind {
        return Err("The provider of an existing account can't be changed.".into());
    }
    let before = cfg.accounts[idx].clone();
    let mut account = before.clone();
    account.label = input.label;
    account.monthly_budget = input.monthly_budget;
    account.data_path = input.data_path;
    let changed_folder = profiles::cli(account.kind).is_some_and(|cli| {
        let old = before.data_path.clone().or_else(|| cli.inherited().ok());
        old != account.data_path
    });
    if changed_folder && input.secret.is_none() && !secrets::exists(&id) {
        check_profile(&cfg, &account)?;
    }
    cfg.accounts[idx] = account.clone();
    if let Err(e) = state.persist(&cfg) {
        cfg.accounts[idx] = before;
        return Err(e);
    }
    drop(cfg);
    if changed_folder {
        state.snapshots.lock().unwrap().remove(&id);
        app.weeks.forget_profile(&id);
        app.history.forget(&id);
    }
    if let Some(s) = &input.secret {
        secrets::set(&account.id, s)?;
    }
    if changed_folder || input.secret.is_some() {
        state.pace.lock().unwrap().reset(&id);
    }
    widget::notify(&app);
    Ok(view(account))
}

pub async fn remove_account(app: AppHandle, id: String) -> Result<(), String> {
    let state = &app.state;
    let settings = {
        let mut cfg = state.config.lock().unwrap();
        // A following slot can still be showing another profile when its
        // original account is removed. Keep a fallback of the same provider.
        let fallback = cfg.accounts.iter().find(|a| a.id == id)
            .filter(|a| profiles::cli(a.kind).is_some() && !secrets::exists(&id))
            .and_then(|removed| cfg.accounts.iter()
                .find(|a| a.id != id && a.kind == removed.kind && !secrets::exists(&a.id)))
            .map(|a| a.id.clone());
        secrets::delete(&id)?;
        cfg.accounts.retain(|a| a.id != id);
        if let Some(fallback) = fallback {
            for slot in &mut cfg.settings.widget.slots {
                if slot.account_id == id && slot.follow_active == Some(true) {
                    slot.account_id.clone_from(&fallback);
                }
            }
        }
        cfg.settings.widget.slots.retain(|s| s.account_id != id);
        state.persist(&cfg)?;
        cfg.settings.clone()
    };
    state.schedule_changed.notify_one();
    refresh::forget(&app, &id);
    tray::update_tooltip(&app);
    app.emit(Event::Settings(settings));
    widget::sync(&app);
    Ok(())
}

pub fn reorder_accounts(app: AppHandle, ids: Vec<String>) -> Result<(), String> {
    let state = &app.state;
    let mut cfg = state.config.lock().unwrap();
    let pos = |id: &str| ids.iter().position(|x| x == id).unwrap_or(usize::MAX);
    cfg.accounts.sort_by_key(|a| pos(&a.id));
    state.persist(&cfg)
}

pub async fn refresh_account(app: AppHandle, id: String) -> Result<Snapshot, String> {
    refresh::refresh(&app, &id, refresh::Trigger::Manual).await?;
    let snapshots = app.state.snapshots.lock().unwrap();
    snapshots.get(&id).cloned().ok_or_else(|| "That account no longer exists.".into())
}

/// An account's tokens on this PC by project, over the last `days` days (today
/// included). `None` for accounts that keep no logs here.
pub async fn project_tokens(
    app: AppHandle,
    id: String,
    days: u32,
    cache: Arc<Mutex<LogCache>>,
) -> Result<Option<Vec<ProjectUsage>>, String> {
    #[cfg(debug_assertions)]
    if std::env::var_os("QUOTA_DEMO").is_some() {
        return Ok(crate::demo::projects(&id, days));
    }
    let account = app.state.account(&id)?;
    let first = Local::now().date_naive() - Days::new(u64::from(days.saturating_sub(1)));
    // Where the clocks change at midnight, the day starts a little later.
    let start = (0..3).find_map(|hour| first.and_hms_opt(hour, 0, 0)?.and_local_timezone(Local).earliest());
    let since = start.map_or_else(Utc::now, |start| start.with_timezone(&Utc));
    Ok(crate::weekly::projects(&app, account, since, cache).await)
}

/// Checks a form before saving. For an existing account, an empty key field means
/// "use the saved key".
pub async fn test_account(
    app: AppHandle,
    input: AccountInput,
    existing_id: Option<String>,
) -> Result<Snapshot, String> {
    let state = &app.state;
    let input = clean(input)?;
    let secret = match (input.secret, existing_id.as_deref()) {
        (Some(s), _) => Some(s),
        (None, Some(id)) => secrets::get(id)?,
        (None, None) => None,
    };
    if input.kind.requires_secret() && secret.is_none() {
        return Err("Paste an API key first.".into());
    }
    let account = Account {
        id: "test".into(),
        kind: input.kind,
        label: input.label,
        monthly_budget: input.monthly_budget,
        data_path: input.data_path,
    };
    let result = usage_core::fetch(&state.client, &account, secret.as_deref().map(|s| s.as_str())).await;
    Ok(Snapshot::from_result("test", result))
}

pub async fn save_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    let state = &app.state;
    let settings = settings.sanitized();
    let _changing = state.profile.lock().await;
    {
        let mut cfg = state.config.lock().unwrap();
        let known: Vec<String> = cfg.accounts.iter().map(|a| a.id.clone()).collect();
        let mut settings = settings.clone();
        settings.widget.slots.retain(|s| known.contains(&s.account_id));
        #[cfg(windows)]
        let change = if cfg.settings.sync_claude_vscode != settings.sync_claude_vscode {
            let dir = if settings.sync_claude_vscode {
                let account = cfg.accounts.iter()
                    .filter(|a| a.kind == ProviderKind::ClaudePlan)
                    .cloned().map(view).find(|a| a.profile_active)
                    .ok_or("Select a Claude profile before linking VS Code.")?;
                Some(profiles::target(&account.account)?.1)
            } else {
                None
            };
            Some(crate::vscode::Change::apply(dir.as_deref())?)
        } else {
            None
        };
        let before = std::mem::replace(&mut cfg.settings, settings);
        if let Err(e) = state.persist(&cfg) {
            cfg.settings = before;
            #[cfg(windows)]
            if let Some(change) = change {
                return Err(change.rollback(e));
            }
            return Err(e);
        }
        if before.refresh_minutes != cfg.settings.refresh_minutes {
            state.schedule_changed.notify_one();
        }
    }
    let saved = state.config.lock().unwrap().settings.clone();
    app.emit(Event::Settings(saved.clone()));
    widget::sync(&app);
    Ok(saved)
}

/// Re-checks all accounts now (toolbar button, tray menu, Ctrl+R).
pub async fn refresh_all(app: AppHandle) {
    refresh::refresh_all(&app, refresh::Trigger::Manual).await;
}

/// Opens the official GitHub CLI sign-in (`gh auth login --web`) in its own console
/// window. Used for Copilot in VS Code, whose own sign-in Quota doesn't read.
pub async fn github_sign_in() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let installed = std::process::Command::new("gh")
            .arg("--version")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !installed {
            return Err(
                "The GitHub CLI isn't installed. Install it from cli.github.com (or run `winget install GitHub.cli`), then try again."
                    .into(),
            );
        }
        crate::windows_login::launch(|shell| {
            crate::windows_login::command(shell, "gh", "auth login --web --hostname github.com --git-protocol https")
        })
        .await
    }
    #[cfg(not(windows))]
    {
        Err("Run `gh auth login` in a terminal, then try again.".into())
    }
}
