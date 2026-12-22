//! How much of each limit was used, day by day, for the usage page. The services
//! only say what's used now, so the highest level seen each day is kept, in
//! `history.json` next to the settings.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;

use chrono::{Days, NaiveDate};
use usage_core::Meter;

use crate::weekly::{read_json, write_json};

/// Day -> gauge -> the highest percentage used seen that day.
pub type Levels = BTreeMap<NaiveDate, BTreeMap<String, f64>>;

/// Longer than the page shows, so it can offer more later.
const KEEP: Days = Days::new(90);

pub struct History {
    path: PathBuf,
    accounts: Mutex<HashMap<String, Levels>>,
}

impl History {
    pub fn load(path: PathBuf) -> Self {
        History { accounts: Mutex::new(read_json(&path)), path }
    }

    pub fn of(&self, id: &str) -> Levels {
        self.accounts.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    /// Notes what a refresh found. Most find nothing higher, and then nothing is written.
    pub fn record(&self, id: &str, meters: &[Meter], today: NaiveDate) {
        let mut accounts = self.accounts.lock().unwrap();
        let mut changed = false;
        for (gauge, used) in meters.iter().filter_map(|m| Some((&m.label, m.percent_used?))) {
            let used = (used * 10.).round() / 10.;
            let day = accounts.entry(id.into()).or_default().entry(today).or_default();
            if day.get(gauge).is_none_or(|highest| used > *highest) {
                day.insert(gauge.clone(), used);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        if let Some(levels) = accounts.get_mut(id) {
            levels.retain(|day, _| *day + KEEP > today);
        }
        write_json(&self.path, &*accounts);
    }

    pub fn forget(&self, id: &str) {
        let mut accounts = self.accounts.lock().unwrap();
        if accounts.remove(id).is_some() {
            write_json(&self.path, &*accounts);
        }
    }

    /// Made-up levels, not saved.
    #[cfg(debug_assertions)]
    pub fn fill(&self, id: &str, levels: Levels) {
        self.accounts.lock().unwrap().insert(id.into(), levels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
