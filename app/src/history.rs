//! How much of each limit was used, day by day, for the usage page. The services
//! only say what's used now, so the highest level seen each day is kept, in
//! `history.json` next to the settings.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use chrono::{Days, NaiveDate};
use usage_core::Meter;

use crate::weekly::{read_json, write_encoded};

/// Day -> gauge -> the highest percentage used seen that day.
pub type Levels = BTreeMap<NaiveDate, BTreeMap<String, f64>>;

/// Longer than the page shows, so it can offer more later.
const KEEP: Days = Days::new(90);

pub struct History {
    path: PathBuf,
    state: Mutex<State>,
    writer: Mutex<()>,
}

struct State {
    accounts: HashMap<String, Levels>,
    dirty: bool,
}

impl History {
    pub fn load(path: PathBuf) -> Self {
        let state = State { accounts: read_json(&path), dirty: false };
        History { path, state: Mutex::new(state), writer: Mutex::new(()) }
    }

    pub fn of(&self, id: &str) -> Levels {
        self.state.lock().unwrap().accounts.get(id).cloned().unwrap_or_default()
    }

    /// Notes what a refresh found. Most find nothing higher, and then nothing is written.
    pub fn record(&self, id: &str, meters: &[Meter], today: NaiveDate) {
        let mut readings = meters.iter().filter_map(|m| Some((&m.label, m.percent_used?))).peekable();
        if readings.peek().is_none() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        let levels = match state.accounts.get_mut(id) {
            Some(levels) => levels,
            None => state.accounts.entry(id.into()).or_default(),
        };
        let day = levels.entry(today).or_default();
        let mut changed = false;
        for (gauge, used) in readings {
            let used = (used * 10.).round() / 10.;
            if day.get(gauge).is_none_or(|highest| used > *highest) {
                day.insert(gauge.clone(), used);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        if let Some(cutoff) = today.checked_sub_days(KEEP) {
            while levels.first_key_value().is_some_and(|(date, _)| *date <= cutoff) {
                levels.pop_first();
            }
        }
        self.save(state);
    }

    pub fn forget(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        if state.accounts.remove(id).is_some() {
            self.save(state);
        }
    }

    /// Keep the UI free to read during disk I/O. Refreshes queued behind the
    /// same write share one save of the latest state, including any removals.
    fn save(&self, mut state: MutexGuard<'_, State>) {
        state.dirty = true;
        drop(state);

        let _writer = self.writer.lock().unwrap();
        let mut state = self.state.lock().unwrap();
        if !state.dirty {
            return;
        }
        let Ok(json) = serde_json::to_vec(&state.accounts) else { return };
        state.dirty = false;
        drop(state);
        if write_encoded(&self.path, json).is_err() {
            // Let a waiting writer retry if the file was temporarily locked.
            self.state.lock().unwrap().dirty = true;
        }
    }

    /// Made-up levels, not saved.
    #[cfg(debug_assertions)]
    pub fn fill(&self, id: &str, levels: Levels) {
        self.state.lock().unwrap().accounts.insert(id.into(), levels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_only_expired_days_and_tracks_all_gauges() {
        let dir = std::env::temp_dir().join(format!("quota-{}", uuid::Uuid::new_v4()));
        let path = dir.join("history.json");
        let history = History::load(path.clone());
        let today = NaiveDate::from_ymd_opt(2026, 10, 14).unwrap();
        history.record("a", &[Meter::balance("Credits", usage_core::Unit::Usd, 5.)], today);
        assert!(!path.exists());
        let meters = [Meter::percent("Weekly", 35., None), Meter::percent("Session", 60., None)];
        for ago in [91, 90, 89, 0] {
            history.record("a", &meters, today - Days::new(ago));
        }
        let levels = History::load(path).of("a");
        assert_eq!(levels.keys().copied().collect::<Vec<_>>(), [today - Days::new(89), today]);
        assert_eq!(levels[&today]["Weekly"], 35.);
        assert_eq!(levels[&today]["Session"], 60.);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_changes_persist_the_latest_state() {
        let dir = std::env::temp_dir().join(format!("quota-{}", uuid::Uuid::new_v4()));
        let path = dir.join("history.json");
        let history = History::load(path.clone());
        let today = NaiveDate::from_ymd_opt(2026, 10, 14).unwrap();
        let record = |id, used| history.record(id, &[Meter::percent("Weekly", used, None)], today);
        record("old", 25.);
        std::thread::scope(|s| {
            s.spawn(|| history.forget("old"));
            s.spawn(|| record("one", 50.));
            s.spawn(|| record("one", 75.));
            s.spawn(|| record("two", 30.));
        });
        let saved = History::load(path);
        assert!(saved.of("old").is_empty());
        assert_eq!(saved.of("one")[&today]["Weekly"], 75.);
        assert_eq!(saved.of("two")[&today]["Weekly"], 30.);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_the_highest_level_of_each_day() {
        let dir = std::env::temp_dir().join(format!("quota-{}", uuid::Uuid::new_v4()));
        let path = dir.join("history.json");
        let history = History::load(path.clone());
        let day = |s: &str| s.parse::<NaiveDate>().unwrap();
        let week = |used| [Meter::percent("Weekly", used, None), Meter::balance("Credits", usage_core::Unit::Usd, 5.)];

        history.record("a", &week(40.), day("2026-01-01"));
        history.record("a", &week(70.04), day("2026-10-13"));
        history.record("a", &week(3.), day("2026-10-13")); // the week began again
        history.record("a", &week(5.), day("2026-10-14"));
        history.record("b", &week(9.), day("2026-10-14"));

        let levels = History::load(path.clone()).of("a");
        let seen: Vec<_> = levels.iter().map(|(d, gauges)| (*d, gauges.clone())).collect();
        let only = |used| BTreeMap::from([("Weekly".to_string(), used)]); // a balance has no level
        assert_eq!(seen, [(day("2026-10-13"), only(70.)), (day("2026-10-14"), only(5.))]);

        history.forget("a");
        let restored = History::load(path);
        assert!(restored.of("a").is_empty() && restored.of("b").len() == 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
