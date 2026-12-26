//! "Tokens this session / this week" on the Claude and ChatGPT plan cards: after
//! each refresh, decides where each limit window starts (see `usage_core::weekly`),
//! counts this PC's tokens since then from the local logs, and estimates this
//! PC's share of each limit. What it needs to remember is kept in `weekly.json`
//! next to the settings, so the estimates carry over app restarts.
//!
//! Claude Code logs don't say which account made a reply, so switching accounts
//! with `/login` would mix them. Each refresh notes who is signed in (kept in
//! `logins.json`) and, with the setting on, counts only the signed-in account's replies.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use crate::app::AppHandle;
use usage_core::providers::claude_plan::credentials_path;
use usage_core::providers::tokens::{self, LogCache, Login, ProjectUsage};
use usage_core::weekly::{self, Track};
use usage_core::{Account, Meter, Period, ProviderKind, Usage};

pub struct Weeks {
    path: PathBuf,
    tracks: Mutex<HashMap<String, Track>>,
    logins_path: PathBuf,
    /// account id -> the Claude Code sign-ins seen for its folder, oldest first.
    logins: Mutex<HashMap<String, Vec<Login>>>,
    /// account id -> what its logs held, so a refresh only reads what's new.
    logs: Mutex<HashMap<String, Arc<Mutex<LogCache>>>>,
}

pub fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_json(path: &Path, value: &impl Serialize) {
    let Ok(json) = serde_json::to_vec(value) else { return };
    let _ = write_encoded(path, json);
}

pub fn write_encoded(path: &Path, json: Vec<u8>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

impl Weeks {
    pub fn load(path: PathBuf) -> Self {
        let logins_path = path.with_file_name("logins.json");
        Weeks {
            tracks: Mutex::new(read_json(&path)),
            logins: Mutex::new(read_json(&logins_path)),
            logs: Default::default(),
            path,
            logins_path,
        }
    }

    fn save(&self, tracks: &HashMap<String, Track>) {
        write_json(&self.path, tracks);
    }

    /// Frees what's remembered of an account's logs.
    pub fn forget_logs(&self, id: &str) {
        self.logs.lock().unwrap().remove(id);
    }

    pub fn forget_profile(&self, id: &str) {
        self.forget_logs(id);
        let mut tracks = self.tracks.lock().unwrap();
        let before = tracks.len();
        for window in &WINDOWS {
            tracks.remove(&format!("{id}{}", window.key));
        }
        if tracks.len() != before {
            self.save(&tracks);
        }
        drop(tracks);
        let mut logins = self.logins.lock().unwrap();
        if logins.remove(id).is_some() {
            write_json(&self.logins_path, &*logins);
        }
    }

    /// The sign-ins seen for this account, oldest first.
    fn logins_of(&self, id: &str) -> Vec<Login> {
        self.logins.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    /// Keep sign-ins even when splitting is off, but only copy them when needed.
    fn note_login(&self, account: &Account, email: &str, now: DateTime<Utc>, split: bool) -> Option<Vec<Login>> {
        let mut all = self.logins.lock().unwrap();
        let list = all.entry(account.id.clone()).or_default();
        if list.last().is_some_and(|l| l.1 == email) {
            return split.then(|| list.clone());
        }
        // shortcut: a switch is only noticed at the next refresh. The sign-in file's
        // write time dates it closer, unless a token renewal rewrote it since; watch
        // the file instead if that proves too coarse.
        let previous = list.last().map(|l| l.0);
        let at = credentials_path(account.data_path.as_deref())
            .and_then(|p| p.metadata().ok()?.modified().ok())
            .map(DateTime::<Utc>::from)
            .filter(|t| *t <= now && previous.is_some_and(|p| *t > p))
            .unwrap_or(now);
        list.push((at, email.to_owned()));
        // Two weeks covers any window; keep the sign-in that was current before them too.
        let old = list.iter().filter(|l| l.0 < now - Duration::days(14)).count();
        list.drain(..old.saturating_sub(1));
        let seen = split.then(|| list.clone());
        write_json(&self.logins_path, &*all);
        seen
    }
}

/// One limit window to count: which gauge defines it and how long it lasts.
struct Window {
    period: Period,
    length: Duration,
    /// Key suffix in `weekly.json` (the week keeps the bare account id).
    key: &'static str,
    gauge: fn(&[Meter]) -> Option<&Meter>,
}

const WINDOWS: [Window; 2] = [
    Window { period: Period::Session, length: weekly::SESSION, key: ":session", gauge: tokens::session_meter },
    Window { period: Period::Week, length: weekly::WEEK, key: "", gauge: tokens::weekly_meter },
];

/// Run on a blocking worker: sign-ins, local logs and saved windows all involve disk I/O.
pub fn apply(app: &AppHandle, account: &Account, usage: &mut Usage) {
    if !matches!(account.kind, ProviderKind::ClaudePlan | ProviderKind::CodexPlan) {
        return;
    }
    let now = Utc::now();
    let weeks = &app.weeks;

    // Decide where each window starts (this notices early resets), then count
    // this PC's tokens for all of them in one pass over the logs. Only windows
    // the plan has a limit for count: some ChatGPT plans have just the week.
    let plans: Vec<_> = {
        let tracks = weeks.tracks.lock().unwrap();
        WINDOWS
            .iter()
            .filter_map(|w| {
                let m = (w.gauge)(&usage.meters)?;
                let pct = m.percent_used.unwrap_or(0.0);
                let key = format!("{}{}", account.id, w.key);
                let track = weekly::begin(tracks.get(&key), pct, m.resets_at, w.length, now);
                Some((key, w.period, pct, track))
            })
            .collect()
    };
    if plans.is_empty() {
        return;
    }
    let sinces: Vec<_> = plans.iter().map(|(_, _, _, t)| t.window_start).collect();
    // Sign-ins are noted even with the setting off, so turning it on has history to go by.
    let only = match (account.kind, usage.signed_in_as.as_deref()) {
        (ProviderKind::ClaudePlan, Some(email)) => {
            let split = app.state.config.lock().unwrap().settings.split_claude_logins;
            weeks.note_login(account, email, now, split).map(|logins| (logins, email))
        }
        _ => None,
    };
    let logs = weeks.logs.lock().unwrap().entry(account.id.clone()).or_default().clone();
    let keep = |ts| only.as_ref().is_none_or(|(l, e)| tokens::made_by(l, e, ts));
    let Some(counts) = tokens::for_account(account, &mut logs.lock().unwrap(), &sinces, &keep) else {
        return; // no local logs: nothing to show
    };

    let mut tracks = weeks.tracks.lock().unwrap();
    let mut out = Vec::new();
    let mut any_work = false;
    for ((key, period, pct, mut t), mut count) in plans.into_iter().zip(counts) {
        count.period = period;
        let work = weekly::units(&count);
        any_work |= work > 0.0;
        t.observe(pct, work, now);
        count.share = Some(t.share());
        tracks.insert(key, t);
        let used = work > 0.0 || count.share.as_ref().is_some_and(|s| s.used > 0.0);
        if used {
            out.push(count);
        }
    }
    weeks.save(&tracks);
    // Show nothing when this PC hasn't used the tool in any of them.
    if any_work {
        usage.tokens = out;
    }
}

/// The account's tokens on this PC since `since`, by project; `None` when it
/// keeps no logs here. `cache` makes asking again cheap. Which replies count as
/// this account's is decided as in [`apply`].
pub async fn projects(
    app: &AppHandle,
    account: Account,
    since: DateTime<Utc>,
    cache: Arc<Mutex<LogCache>>,
) -> Option<Vec<ProjectUsage>> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let only = if account.kind == ProviderKind::ClaudePlan && app.state.config.lock().unwrap().settings.split_claude_logins {
            let email = app.state.snapshots.lock().unwrap().get(&account.id)
                .and_then(|s| s.usage.as_ref()?.signed_in_as.clone());
            email.map(|email| (app.weeks.logins_of(&account.id), email))
        } else {
            None
        };
        let keep = |ts| only.as_ref().is_none_or(|(l, e)| tokens::made_by(l, e, ts));
        tokens::by_project(&account, &mut cache.lock().unwrap(), since, &keep)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_an_untracked_profile_does_not_create_files() {
        let dir = std::env::temp_dir().join(format!("quota-{}", uuid::Uuid::new_v4()));
        let weeks = Weeks::load(dir.join("weekly.json"));
        weeks.forget_profile("unused");
        assert!(!dir.exists());
    }

    #[test]
    fn splitting_can_use_sign_ins_recorded_while_disabled() {
        let dir = std::env::temp_dir().join(format!("quota-{}", uuid::Uuid::new_v4()));
        let account = Account {
            id: "work".into(),
            kind: ProviderKind::ClaudePlan,
            label: "Work".into(),
            monthly_budget: None,
            data_path: Some(dir.to_string_lossy().into_owned()),
        };
        let weeks = Weeks::load(dir.join("weekly.json"));
        let now = Utc::now();
        let email = "work@example.com";
        assert_eq!(weeks.note_login(&account, email, now, false), None);
        let restored = Weeks::load(dir.join("weekly.json"));
        let seen = restored.note_login(&account, email, now + Duration::minutes(5), true);
        assert_eq!(seen, Some(vec![(now, email.into())]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changing_folders_clears_only_that_cards_history() {
        let dir = std::env::temp_dir().join(format!("quota-{}", uuid::Uuid::new_v4()));
        let weeks = Weeks::load(dir.join("weekly.json"));
        let now = Utc::now();
        for id in ["work", "personal"] {
            for w in WINDOWS {
                let t = weekly::begin(None, 10.0, None, w.length, now);
                weeks.tracks.lock().unwrap().insert(format!("{id}{}", w.key), t);
            }
            weeks.logins.lock().unwrap().insert(id.into(), vec![(now, format!("{id}@example.com"))]);
        }
        weeks.forget_profile("work");
        let restored = Weeks::load(dir.join("weekly.json"));
        let tracks = restored.tracks.lock().unwrap();
        assert_eq!(tracks.len(), 2);
        assert!(tracks.contains_key("personal") && tracks.contains_key("personal:session"));
        let logins = restored.logins.lock().unwrap();
        assert!(logins.contains_key("personal") && !logins.contains_key("work"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
