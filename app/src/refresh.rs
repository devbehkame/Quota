//! Refreshing lives in the backend so the numbers stay current (tray, taskbar
//! widget) even while the main window is hidden.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use futures::StreamExt;
use usage_core::{ProviderKind, Snapshot, UsageError};

use crate::app::{AppHandle, Event};
use crate::ui::format::clock;
use crate::{secrets, tray};

const STALE_PREFIX: &str = "Showing the last values seen.";
/// Automatic refreshes never hit a provider more often than this per account.
const MIN_AUTO_GAP: Duration = Duration::from_secs(60);
/// Clicking Refresh repeatedly re-uses a result this fresh instead of re-asking.
const MIN_MANUAL_GAP: Duration = Duration::from_secs(20);
/// After "too many requests", wait this long (doubling up to the max) before asking
/// again, unless the provider says how long to wait.
const BACKOFF_START: Duration = Duration::from_secs(5 * 60);
const BACKOFF_MAX: Duration = Duration::from_secs(30 * 60);
/// Bounds on the wait a provider can ask for, in case it sends something odd.
const RETRY_AFTER_MIN: Duration = MIN_AUTO_GAP;
const RETRY_AFTER_MAX: Duration = Duration::from_secs(24 * 60 * 60);
/// Allow all providers to progress together, but bound keyring and disk work for large profile lists.
const MAX_CONCURRENT: usize = 16;

/// Who asked for a refresh: the schedule, or a person clicking Refresh.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Auto,
    Manual,
}

#[derive(Default)]
pub struct Pace {
    last_fetch: HashMap<String, Instant>,
    /// account id -> (retry no earlier than, current backoff)
    cooldown: HashMap<String, (Instant, Duration)>,
}

pub type Pacing = Mutex<Pace>;

impl Pace {
    fn should_wait(&self, id: &str, trigger: Trigger, now: Instant) -> bool {
        let gap = if trigger == Trigger::Manual { MIN_MANUAL_GAP } else { MIN_AUTO_GAP };
        self.last_fetch.get(id).is_some_and(|t| now.duration_since(*t) < gap)
            || self.cooldown.get(id).is_some_and(|(until, _)| *until > now)
    }

    /// Starts a cooldown and returns its length. The provider's own wait wins:
    /// asking again before it ends only gets refused again.
    fn back_off(&mut self, id: &str, retry_after: Option<Duration>, now: Instant) -> Duration {
        let wait = match retry_after {
            Some(asked) => asked.clamp(RETRY_AFTER_MIN, RETRY_AFTER_MAX),
            None => self.cooldown.get(id).map_or(BACKOFF_START, |(_, b)| (*b * 2).min(BACKOFF_MAX)),
        };
        self.cooldown.insert(id.to_string(), (now + wait, wait));
        wait
    }

    /// A new key or folder is a different sign-in, so the old one's limits don't apply.
    pub fn reset(&mut self, id: &str) {
        self.last_fetch.remove(id);
        self.cooldown.remove(id);
    }
}

/// When a wait ends, as a clock time: unlike "in 5 minutes", it stays true while
/// it's on screen. Rounded up, so asking at that minute is never too early.
fn wait_end(now: DateTime<Local>, wait: Duration) -> DateTime<Local> {
    now + wait + Duration::from_secs(59)
}

/// A fetch can be in flight when its account is removed. Also called on
/// completion in that case, to discard anything it added after removal.
pub fn forget(app: &AppHandle, id: &str) {
    app.state.locks.lock().unwrap().remove(id);
    app.state.pace.lock().unwrap().reset(id);
    app.state.snapshots.lock().unwrap().remove(id);
    app.weeks.forget_logs(id);
    app.history.forget(id);
}

/// Refreshes one account. Concurrent calls for the same account wait for the one
/// in flight and reuse its result instead of hitting the provider twice, and
/// providers are never asked more often than the pacing rules above allow.
pub async fn refresh(app: &AppHandle, id: &str, trigger: Trigger) -> Result<(), String> {
    let state = &app.state;
    let lock = state.locks.lock().unwrap().entry(id.to_string()).or_default().clone();
    let _guard = lock.lock().await;

    let now = Instant::now();
    let wait = state.pace.lock().unwrap().should_wait(id, trigger, now);
    if wait && state.snapshots.lock().unwrap().contains_key(id) {
        return Ok(());
    }

    let account = state.account(id)?;
    // These two providers only use their local sign-in, never a saved key.
    let secret = match account.kind {
        ProviderKind::CodexPlan | ProviderKind::Antigravity => None,
        _ => {
            let key = id.to_owned();
            app.spawn_blocking(move || secrets::get(&key)).await.map_err(|_| "Could not read the saved key.")??
        }
    };
    state.pace.lock().unwrap().last_fetch.insert(id.to_string(), now);
    app.emit(Event::Busy(id.to_string(), true));
    let result = match usage_core::fetch(&state.client, &account, secret.as_deref().map(|s| s.as_str())).await {
        Ok(mut usage) if usage.meters.iter().any(|m| m.percent_used.is_some())
            || matches!(account.kind, ProviderKind::ClaudePlan | ProviderKind::CodexPlan) => {
            let handle = app.clone();
            app.spawn_blocking(move || {
                crate::weekly::apply(&handle, &account, &mut usage);
                handle.history.record(&account.id, &usage.meters, Local::now().date_naive());
                usage
            }).await.map_err(|_| UsageError::Offline("Could not process local usage history.".into()))
        }
        other => other,
    };
    app.emit(Event::Busy(id.to_string(), false));

    let keep_previous = |msg: String| -> Snapshot {
        match state.snapshots.lock().unwrap().get(id).cloned() {
            Some(mut prev) if prev.usage.is_some() => {
                if let Some(u) = prev.usage.as_mut() {
                    u.notes.retain(|n| !n.starts_with(STALE_PREFIX));
                    u.notes.insert(0, format!("{STALE_PREFIX} {msg}"));
                }
                prev
            }
            _ => Snapshot::from_result(id, Err(UsageError::Offline(msg))),
        }
    };

    let snap = match result {
        // The local app (e.g. Antigravity) is closed: keep the last numbers we saw.
        Err(UsageError::Offline(msg)) => keep_previous(msg),
        // Too many requests: back off, and keep showing the last numbers meanwhile.
        Err(UsageError::RateLimited { retry_after }) => {
            let wait = state.pace.lock().unwrap().back_off(id, retry_after, Instant::now());
            keep_previous(format!(
                "The provider asked Quota to slow down. It can check again after {}.",
                clock(&wait_end(Local::now(), wait))
            ))
        }
        other => {
            if other.is_ok() {
                state.pace.lock().unwrap().cooldown.remove(id);
            }
            Snapshot::from_result(id, other)
        }
    };

    // Ignore results for accounts deleted while the request was in flight.
    {
        let cfg = state.config.lock().unwrap();
        if !cfg.accounts.iter().any(|account| account.id == id) {
            drop(cfg);
            forget(app, id);
            return Ok(());
        }
        state.snapshots.lock().unwrap().insert(id.to_string(), snap.clone());
        app.emit(Event::Snapshot(snap));
    }
    tray::update_tooltip(app);
    Ok(())
}

pub async fn refresh_all(app: &AppHandle, trigger: Trigger) {
    let ids: Vec<String> = app.state.config.lock().unwrap().accounts.iter().map(|a| a.id.clone()).collect();
    futures::stream::iter(ids)
        .for_each_concurrent(MAX_CONCURRENT, |id| async move {
            let _ = refresh(app, &id, trigger).await;
        })
        .await;
}

fn next_refresh(minutes: u32, elapsed: Duration) -> Option<Duration> {
    (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60).saturating_sub(elapsed))
}

/// Refreshes everything at startup, then on the interval chosen in Settings.
pub fn spawn_scheduler(app: AppHandle) {
    app.clone().spawn(async move {
        refresh_all(&app, Trigger::Auto).await;
        let mut last = Instant::now();
        loop {
            // notify_one retains a permit even if a change arrives while we refresh.
            let changed = app.state.schedule_changed.notified();
            let delay = {
                let cfg = app.state.config.lock().unwrap();
                if cfg.accounts.is_empty() { None } else { next_refresh(cfg.settings.refresh_minutes, last.elapsed()) }
            };
            match delay {
                None => changed.await,
                Some(wait) if !wait.is_zero() => {
                    let _ = tokio::time::timeout(wait, changed).await;
                }
                Some(_) => {
                    last = Instant::now();
                    refresh_all(&app, Trigger::Auto).await;
                }
            }
        }
    });
}

pub type AccountLocks = std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn changing_the_interval_keeps_elapsed_time_and_off_has_no_timer() {
        let elapsed = Duration::from_secs(90);
        assert_eq!(next_refresh(0, elapsed), None);
        assert_eq!(next_refresh(5, elapsed), Some(Duration::from_secs(210)));
        assert_eq!(next_refresh(1, elapsed), Some(Duration::ZERO));
        assert_eq!(next_refresh(1, MIN_AUTO_GAP), Some(Duration::ZERO));
    }

    #[test]
    fn manual_and_automatic_requests_still_honor_pacing_and_backoff() {
        let mut pace = Pace::default();
        let now = Instant::now();
        pace.last_fetch.insert("a".into(), now);
        assert!(pace.should_wait("a", Trigger::Manual, now));
        assert!(!pace.should_wait("a", Trigger::Manual, now + MIN_MANUAL_GAP));
        assert!(pace.should_wait("a", Trigger::Auto, now + MIN_MANUAL_GAP));
        assert!(!pace.should_wait("a", Trigger::Auto, now + MIN_AUTO_GAP));
        pace.cooldown.insert("a".into(), (now + BACKOFF_START, BACKOFF_START));
        for trigger in [Trigger::Manual, Trigger::Auto] {
            assert!(pace.should_wait("a", trigger, now + MIN_AUTO_GAP));
            assert!(!pace.should_wait("a", trigger, now + BACKOFF_START));
            assert!(!pace.should_wait("other", trigger, now));
        }
        pace.reset("a");
        assert!(!pace.should_wait("a", Trigger::Auto, now));
    }

    #[test]
    fn the_wait_the_provider_asks_for_wins_over_guessing() {
        let mut pace = Pace::default();
        let now = Instant::now();
        assert_eq!(pace.back_off("a", None, now), BACKOFF_START);
        assert_eq!(pace.back_off("a", None, now), BACKOFF_START * 2);
        // Longer than the most Quota would wait by itself.
        let asked = Duration::from_secs(1854);
        assert_eq!(pace.back_off("a", Some(asked), now), asked);
        assert!(pace.should_wait("a", Trigger::Manual, now + BACKOFF_MAX));
        assert!(!pace.should_wait("a", Trigger::Manual, now + asked));
        assert_eq!(pace.back_off("a", Some(Duration::ZERO), now), RETRY_AFTER_MIN);
        assert_eq!(pace.back_off("a", Some(Duration::MAX), now), RETRY_AFTER_MAX);
        assert_eq!(pace.back_off("a", None, now), BACKOFF_MAX);
    }

    #[test]
    fn the_time_shown_is_never_too_early() {
        let now = Local.with_ymd_and_hms(2026, 12, 27, 13, 35, 46).unwrap();
        let shown = |secs| wait_end(now, Duration::from_secs(secs)).format("%H:%M").to_string();
        assert_eq!(shown(1854), "14:07");
        assert_eq!(shown(14), "13:36");
    }
}
