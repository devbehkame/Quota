//! Made-up accounts for working on the interface (debug builds only):
//! `QUOTA_DEMO=1 cargo run`. Settings go to a folder in Temp, nothing is
//! fetched, and it runs beside an installed Quota. `QUOTA_DEMO=ready` leaves out
//! the account that is still loading, and "empty" all of them.
//!
//! `QUOTA_THEME` is "light" or "dark"; `QUOTA_SHOW` opens a screen at start:
//! "settings", "picker", "add:" and a provider's name, or "edit:" or "usage:" and an account's id.
//! `QUOTA_WIDGET` is where the widget goes, as "x,y", or "dock".

use chrono::{Days, Duration, Local, TimeZone, Utc};
use usage_core::providers::tokens::ProjectUsage;
use usage_core::{
    Account, LimitReset, LimitResets, Meter, Period, ProviderKind, Snapshot, TokenUsage, Unit, Usage, WeeklyShare,
};

use crate::app::AppHandle;
use crate::config::{Config, WidgetSlot};

fn account(id: &str, kind: ProviderKind, label: &str) -> Account {
    let path = (kind == ProviderKind::ClaudePlan).then(|| format!("C:\\Users\\you\\.claude-{id}"));
    Account { id: id.into(), kind, label: label.into(), monthly_budget: None, data_path: path }
}

fn tokens(period: Period, scale: u64, share: Option<WeeklyShare>) -> TokenUsage {
    TokenUsage {
        period,
        since: Utc::now() - Duration::hours(3),
        input: 41_200 * scale,
        output: 312_000 * scale,
        cache_read: 2_940_000 * scale,
        cache_write: 184_000 * scale,
        share,
    }
}

pub fn fill(app: &AppHandle) {
    let now = Utc::now();
    let soon = |minutes: i64| Some(now + Duration::minutes(minutes) + Duration::seconds(20));
    let share = |used, this_pc, unsplit| WeeklyShare {
        used,
        this_pc,
        other: used - this_pc - unsplit,
        unsplit,
        estimated: false,
        tracked_since: Utc.with_ymd_and_hms(2026, 1, 5, 9, 30, 0).unwrap(),
    };
    let usages = [
        (
            account("claude", ProviderKind::ClaudePlan, "Claude"),
            Ok(Usage {
                plan: Some("Max 20x".into()),
                signed_in_as: Some("someone@example.com".into()),
                meters: vec![
                    Meter::percent("Session (5h)", 38., soon(134)),
                    Meter::percent("Weekly", 71., soon(3 * 1440 + 300)),
                    Meter::percent("Weekly (Opus)", 92., soon(3 * 1440 + 300)),
                ],
                resets: Some(LimitResets::new(vec![
                    LimitReset { label: Some("Weekly limit reset".into()), count: 2, expires_at: soon(9 * 1440) },
                    LimitReset { label: None, count: 1, expires_at: soon(20 * 1440) },
                ])),
                tokens: vec![
                    tokens(Period::Session, 1, Some(share(38., 30., 0.))),
                    tokens(Period::Week, 85, Some(share(71., 36., 12.))),
                ],
                ..Default::default()
            }),
        ),
        (
            account("chatgpt", ProviderKind::CodexPlan, "ChatGPT"),
            Ok(Usage {
                plan: Some("Plus".into()),
                meters: vec![
                    Meter::percent("5-hour limit", 12., soon(200)),
                    Meter::percent("Weekly limit", 45., soon(5 * 1440)),
                ],
                tokens: vec![tokens(Period::Week, 12, None)],
                resets: Some(LimitResets::new(Vec::new())),
                ..Default::default()
            }),
        ),
        (
            account("anthropic", ProviderKind::AnthropicApi, "Anthropic API"),
            Ok(Usage {
                meters: vec![Meter::spend("This month", Unit::Usd, 25.75, Some(100.)).with_detail("Resets on the 1st.")],
                notes: vec!["Costs can take a few hours to show up.".into()],
                ..Default::default()
            }),
        ),
        (
            account("openrouter", ProviderKind::Openrouter, "Side project"),
            Ok(Usage {
                meters: vec![Meter::balance("Credits", Unit::Usd, 1274.4).with_detail("$225.60 used of $1,500.00")],
                ..Default::default()
            }),
        ),
        (
            account("copilot", ProviderKind::Copilot, "GitHub Copilot"),
            Ok(Usage {
                plan: Some("Pro".into()),
                meters: vec![Meter {
                    label: "Premium requests".into(),
                    unit: Unit::Count,
                    used: Some(229.),
                    limit: Some(300.),
                    remaining: Some(71.),
                    percent_used: Some(76.3),
                    resets_at: soon(11 * 1440),
                    detail: None,
                }],
                ..Default::default()
            }),
        ),
        (
            account("deepseek", ProviderKind::Deepseek, "DeepSeek"),
            Err("DeepSeek didn't accept this key. Edit the account to paste a new one."),
        ),
    ];

    let mut config = app.state.config.lock().unwrap();
    *config = Config { accounts: usages.iter().map(|(a, _)| a.clone()).collect(), ..Default::default() };
    if std::env::var("QUOTA_DEMO").is_ok_and(|v| v != "ready") {
        config.accounts.push(account("cursor", ProviderKind::Cursor, "Cursor"));
    }
    config.settings.theme = std::env::var("QUOTA_THEME").unwrap_or_else(|_| "system".into());
    config.settings.widget.enabled = true;
    config.settings.widget.weekly_bar = true;
    config.settings.widget.slots = ["claude", "chatgpt", "anthropic"]
        .map(|id| WidgetSlot { account_id: id.into(), follow_active: Some(false), meter: None })
        .into();
    if std::env::var("QUOTA_DEMO").is_ok_and(|v| v == "empty") {
        config.accounts.clear();
        config.settings.widget.slots.clear();
    }
    // Away from the taskbar, so it doesn't cover a real one.
    config.widget_position = match std::env::var("QUOTA_WIDGET") {
        Ok(at) => at.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))),
        Err(_) => Some((600, 300)),
    };
    drop(config);

    let mut snapshots = app.state.snapshots.lock().unwrap();
    for (a, result) in usages {
        let (usage, error) = match result {
            Ok(usage) => (Some(usage), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let fetched_at = now - Duration::minutes(2);
        snapshots.insert(a.id.clone(), Snapshot { account_id: a.id, fetched_at, usage, error });
    }
    drop(snapshots);
    fill_history(app);
    if let Ok(path) = std::env::var("QUOTA_DUMP") {
        let handle = app.clone();
        app.spawn_blocking(move || dump(handle, path));
    }
}

/// A month of limits: two that fill up and start again, and one that's new.
fn fill_history(app: &AppHandle) {
    let today = Local::now().date_naive();
    let levels = |days: u64, gauges: &[(&str, &dyn Fn(u64) -> f64)]| {
        (0..days)
            // The PC was off for a weekend.
            .filter(|ago| !(16..18).contains(ago))
            .map(|ago| (today - Days::new(ago), gauges.iter().map(|(name, at)| (name.to_string(), at(ago))).collect()))
            .collect()
    };
    let session = |ago: u64| [38., 64., 100., 81., 22., 47., 93., 100., 12., 55.][ago as usize % 10];
    let week = |ago: u64| [71., 58., 41., 23., 100., 96., 79., 60., 44., 31., 17., 88., 74., 52.][ago as usize % 14];
    let opus = |ago: u64| f64::min(week(ago) * 1.3, 100.);
    app.history.fill("claude", levels(30, &[("Session (5h)", &session), ("Weekly", &week), ("Weekly (Opus)", &opus)]));
    app.history.fill("chatgpt", levels(3, &[("5-hour limit", &session), ("Weekly limit", &|ago| 45. - 14. * ago as f64)]));
}

pub fn projects(id: &str, days: u32) -> Option<Vec<ProjectUsage>> {
    let folders: &[&str] = match id {
        "claude" => &[
            r"C:\code\quota", r"C:\code\website", r"C:\work\shop\api", r"C:\code\weather\api", r"C:\code\notes", r"C:\code\games",
            r"C:\code\a-project-with-quite-a-long-name-that-has-to-fit", r"C:\code\scripts", r"C:\code\blog", "",
        ],
        "chatgpt" => &[r"C:\code\website", r"C:\code\quota"],
        _ => return None,
    };
    let scale = |n: usize| u64::from(days) * 16 / (1 + n as u64 * n as u64 / 2) / 7;
    let project = |(n, folder): (usize, &&str)| ProjectUsage { folder: folder.to_string(), tokens: tokens(Period::Week, scale(n).max(1), None) };
    Some(folders.iter().enumerate().map(project).collect())
}

/// Saves what's shown as JSON, to compare with another version of the interface.
fn dump(app: AppHandle, path: String) {
    let view = crate::commands::get_state(app.clone());
    let accounts: Vec<_> = (view.accounts.iter())
        .map(|a| {
            let mut json = serde_json::json!(a.account);
            json["hasSecret"] = a.has_secret.into();
            json["profileActive"] = a.profile_active.into();
            json
        })
        .collect();
    let items: Vec<_> = (crate::widget::widget_state(app).items.iter())
        .map(|i| serde_json::json!({ "accountId": i.account_id, "kind": i.kind, "label": i.label, "meter": i.meter }))
        .collect();
    let dump = serde_json::json!({
        "accounts": accounts,
        "settings": view.settings,
        "snapshots": view.snapshots,
        "detected": view.detected,
        "detectedFolders": view.detected_folders,
        "version": crate::app::VERSION,
        "autostart": crate::startup::enabled(),
        "items": items,
    });
    let _ = std::fs::write(path, dump.to_string());
}
