//! Where a limit window (the week, or the 5-hour session) starts, and how much
//! of that limit this PC used. Written for the week; the session works the same.
//!
//! The week starts 7 days before the weekly limit resets, unless the weekly
//! usage drops while the reset time stays put: then a banked limit reset was
//! used, and the week restarts at that moment.
//!
//! The services only report usage for the whole account, so this PC's share is
//! estimated between refreshes. When the weekly percentage rises and this PC was
//! busy within the last half hour (the services update the percentage a little
//! after the work), the rise counts as this PC; otherwise it was another device.
//! Two devices busy at once would both claim the same rise, so this PC gets no
//! more than its work can explain: whatever the limit rose by over a stretch of
//! work is the most that work cost, so the stretch with the smallest rise for its
//! work gives a top rate, and each rise counts only up to that (see [`Track::most`]).
//! A rise Quota couldn't watch (before it started, or across a long gap such as
//! the PC asleep) is "unsplit". Once Quota has seen how much of the limit this
//! PC's work uses, it estimates this PC's part of the unsplit usage from the
//! tokens logged during it; with no tokens logged then, it was all elsewhere.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::{TokenUsage, WeeklyShare};

/// Remembered per account between refreshes (and app restarts).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    /// Start of the current week (moved forward by an early reset).
    pub window_start: DateTime<Utc>,
    /// The weekly reset time last reported.
    pub resets_at: Option<DateTime<Utc>>,
    pub last_seen: DateTime<Utc>,
    pub last_pct: f64,
    /// This PC's work this week (see [`units`]) at the last refresh; `None`
    /// until the first count of a week Quota didn't see begin.
    pub last_units: Option<f64>,
    /// When this PC's logs last grew.
    pub last_active: Option<DateTime<Utc>>,
    /// Percentage points of the limit that rose while this PC was busy, and the
    /// work this PC logged in the watched stretches (gives the rate).
    pub pc_pct: f64,
    pub watched_units: f64,
    /// Percentage points Quota couldn't watch, and this PC's work logged then.
    pub unsplit_pct: f64,
    pub unsplit_units: f64,
    pub tracked_since: DateTime<Utc>,
    /// Readings at least [`LAG`] apart, oldest first: when, this PC's work since
    /// `window_start`, and the percentage. Missing in files from older versions.
    #[serde(default)]
    pub readings: Vec<(DateTime<Utc>, f64, f64)>,
}

/// Two reset times this close are the same window (the reported time can wobble).
const SAME_WINDOW: i64 = 60 * 60;
/// A drop this large (percentage points) means the limit was reset early.
const DROP: f64 = 1.0;
/// Refreshes further apart than this can't tell whose usage it was.
const MAX_GAP: i64 = 60 * 60;
/// The percentage can lag the work by this much.
const LAG: i64 = 30 * 60;
/// A stretch must hold this much of this PC's work to say what the rest cost:
/// a few replies could be from a cheaper model, or too few to move the percentage.
const TYPICAL: f64 = 0.25;
/// The services report whole percentages, so a rise can be this much larger.
const ROUNDING: f64 = 1.0;

/// Rough relative cost of tokens, like the providers' prices: cached input is
/// cheap, output is dear. Only used to compare this PC's work over time.
pub fn units(t: &TokenUsage) -> f64 {
    t.input as f64 + t.cache_write as f64 * 1.25 + t.cache_read as f64 * 0.1 + t.output as f64 * 5.0
}

/// How long each window lasts.
pub const WEEK: Duration = Duration::days(7);
pub const SESSION: Duration = Duration::hours(5);

/// Decides the window for this refresh. Call before counting tokens (from
/// `window_start`), then record the count with [`Track::observe`]. `length` is
/// [`WEEK`] or [`SESSION`].
pub fn begin(
    prev: Option<&Track>,
    pct: f64,
    resets_at: Option<DateTime<Utc>>,
    length: Duration,
    now: DateTime<Utc>,
) -> Track {
    let resets_at = resets_at.filter(|r| *r > now);
    let natural = resets_at.map(|r| r - length);
    // A new week: if Quota was looking right before it began, it's watched from
    // the start; otherwise what's already used is unsplit.
    let new_week = |start: DateTime<Utc>, last_seen: Option<DateTime<Utc>>| Track {
        window_start: start,
        resets_at,
        last_seen: last_seen.unwrap_or(now),
        last_pct: if last_seen.is_some() { 0.0 } else { pct },
        last_units: last_seen.map(|_| 0.0),
        last_active: None,
        pc_pct: 0.0,
        watched_units: 0.0,
        unsplit_pct: if last_seen.is_some() { 0.0 } else { pct },
        unsplit_units: 0.0,
        tracked_since: if last_seen.is_some() { start } else { now },
        readings: Vec::new(),
    };

    let Some(prev) = prev else {
        return new_week(natural.unwrap_or(now - length), None);
    };
    let moved = match (prev.resets_at, resets_at) {
        (Some(a), Some(b)) => (a - b).num_seconds().abs() > SAME_WINDOW,
        (None, Some(_)) => true,
        // The old window ran out and no new one has started yet.
        (Some(a), None) => a <= now,
        (None, None) => false,
    };
    if moved {
        let start = natural.or(prev.resets_at.filter(|r| *r <= now)).unwrap_or(now - length);
        return new_week(start, (start >= prev.last_seen).then_some(prev.last_seen));
    }
    if pct + DROP < prev.last_pct {
        // Reset early (a banked limit reset): the week restarts about now.
        return new_week(prev.last_seen, Some(prev.last_seen));
    }
    Track { resets_at, ..prev.clone() }
}

impl Track {
    /// Records this refresh: `pct` is the weekly limit used (all devices), and
    /// `work` this PC's [`units`] since `window_start`.
    pub fn observe(&mut self, pct: f64, work: f64, now: DateTime<Utc>) {
        match self.last_units {
            // First count of a week already under way: all of it is unsplit.
            None => self.unsplit_units = work,
            Some(last) => {
                let grew = (work - last).max(0.0);
                if grew > 0.0 {
                    self.last_active = Some(now);
                }
                let rose = (pct - self.last_pct).max(0.0);
                if (now - self.last_seen).num_seconds() > MAX_GAP {
                    self.unsplit_pct += rose;
                    self.unsplit_units += grew;
                } else {
                    self.watched_units += grew;
                    if self.last_active.is_some_and(|a| (now - a).num_seconds() <= LAG) {
                        self.pc_pct += rose;
                    }
                }
            }
        }
        self.last_pct = pct;
        self.last_units = Some(work);
        self.last_seen = now;
        let due = match self.readings.last() {
            Some(&(at, w, p)) => (now - at).num_seconds() >= LAG && (w, p) != (work, pct),
            None => (work, pct) != (0.0, 0.0),
        };
        if due {
            self.readings.push((now, work, pct));
        }
    }

    /// The most a unit of this PC's work can have cost, in percentage points: the
    /// rate over the stretch of work that moved the percentage least. `None` until
    /// there's a long enough stretch.
    fn top_rate(&self, points: &[(f64, f64)]) -> Option<f64> {
        let enough = self.last_units? * TYPICAL;
        let mut top: Option<f64> = None;
        for (i, from) in points.iter().enumerate() {
            // The percentage is taken one reading later than the work, as it can lag.
            for to in points[i..].windows(2).skip(1) {
                let work = to[0].0 - from.0;
                if work > 0.0 && work >= enough {
                    let rate = ((to[1].1 - from.1).max(0.0) + ROUNDING) / work;
                    top = Some(top.map_or(rate, |t| t.min(rate)));
                }
            }
        }
        top
    }

    /// The most of the limit (percentage points) this PC's work can have used:
    /// each rise counts only as far as the work done around it can explain.
    fn most(&self) -> Option<f64> {
        // The window began with nothing used.
        let mut points = vec![(0.0, 0.0)];
        points.extend(self.readings.iter().map(|&(_, work, pct)| (work, pct)));
        let now = (self.last_units?, self.last_pct);
        let settled = self.readings.last().is_some_and(|r| (self.last_seen - r.0).num_seconds() >= LAG);
        if settled {
            points.push(now);
        }
        let rate = self.top_rate(&points)?;
        if !settled {
            points.push(now);
        }
        let (mut most, mut pending) = (0.0, 0.0);
        for p in points.windows(2) {
            let cost = (p[1].0 - p[0].0).max(0.0) * rate;
            let counted = (p[1].1 - p[0].1).max(0.0).min(pending + cost);
            most += counted;
            // Can still show up later: this work, as the percentage lags, and what
            // hasn't added up to a whole point yet.
            pending = (pending + cost - counted).min(cost + ROUNDING);
        }
        Some(most)
    }

    pub fn share(&self) -> WeeklyShare {
        let used = self.last_pct.max(0.0);
        let watched_pc = self.pc_pct.min(used);
        let unsplit = self.unsplit_pct.min(used - watched_pc);
        // This PC's part of the unsplit usage, at the rate seen while watching.
        let (from_unsplit, still_unsplit) = if self.unsplit_units <= 0.0 {
            (0.0, 0.0)
        } else if watched_pc > 0.0 && self.watched_units > 0.0 {
            let est = (self.unsplit_units * watched_pc / self.watched_units).min(unsplit);
            (est, 0.0)
        } else {
            (0.0, unsplit)
        };
        let this_pc = (watched_pc + from_unsplit).min(self.most().unwrap_or(f64::INFINITY));
        WeeklyShare {
            used,
            this_pc,
            other: (used - this_pc - still_unsplit).max(0.0),
            unsplit: still_unsplit,
            estimated: from_unsplit > 0.0,
            tracked_since: self.tracked_since,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(min: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-10-12T00:00:00Z").unwrap().with_timezone(&Utc) + Duration::minutes(min)
    }

    const DAY: i64 = 24 * 60;

    fn step(prev: Option<&Track>, pct: f64, reset: i64, work: f64, now: i64) -> Track {
        let mut t = begin(prev, pct, Some(at(reset)), WEEK, at(now));
        t.observe(pct, work, at(now));
        t
    }

    fn parts(t: &Track) -> (f64, f64, f64, f64) {
        let s = t.share();
        (s.used, s.this_pc, s.other, s.unsplit)
    }

    #[test]
    fn first_look_mid_week_leaves_earlier_usage_unsplit() {
        let t = step(None, 30.0, 4 * DAY, 5_000.0, 0);
        assert_eq!(t.window_start, at(4 * DAY) - Duration::days(7));
        assert_eq!(parts(&t), (30.0, 0.0, 0.0, 30.0));
    }

    #[test]
    fn usage_before_watching_with_no_local_work_was_elsewhere() {
        let t = step(None, 30.0, 4 * DAY, 0.0, 0);
        assert_eq!(parts(&t), (30.0, 0.0, 30.0, 0.0));
    }

    #[test]
    fn a_rise_that_lags_the_work_still_counts_for_this_pc() {
        let t = step(None, 0.0, 4 * DAY, 0.0, 0);
        let t = step(Some(&t), 0.0, 4 * DAY, 1_000.0, 5); // working; % not updated yet
        let t = step(Some(&t), 4.0, 4 * DAY, 1_000.0, 10); // % catches up
        assert_eq!(parts(&t), (4.0, 4.0, 0.0, 0.0));
        // Long after this PC went quiet, a rise is another device's.
        let t = step(Some(&t), 6.0, 4 * DAY, 1_000.0, 45);
        let t = step(Some(&t), 9.0, 4 * DAY, 1_000.0, 50);
        assert_eq!(parts(&t), (9.0, 4.0, 5.0, 0.0));
    }

    #[test]
    fn earlier_usage_is_split_at_the_rate_seen_since() {
        // 30% used before watching, while this PC logged 3,000 units.
        let t = step(None, 30.0, 4 * DAY, 3_000.0, 0);
        // While watched, 1,000 units of this PC's work moved the limit 5%.
        let t = step(Some(&t), 30.0, 4 * DAY, 3_500.0, 5);
        let t = step(Some(&t), 35.0, 4 * DAY, 4_000.0, 10);
        let s = t.share();
        // So the 3,000 earlier units were about 15% of the 30%.
        assert_eq!((s.used, s.this_pc, s.other, s.unsplit), (35.0, 20.0, 15.0, 0.0));
        assert!(s.estimated);
    }

    #[test]
    fn a_long_gap_is_not_guessed_until_there_is_a_rate() {
        let t = step(None, 0.0, 4 * DAY, 0.0, 0);
        let t = step(Some(&t), 20.0, 4 * DAY, 9_000.0, 300); // PC asleep for 5 hours
        assert_eq!(parts(&t), (20.0, 0.0, 0.0, 20.0));
    }

    /// Refreshes every 5 minutes; each entry is half an hour of (this PC's
    /// work, the other device's), at 1,000 units a point.
    fn two_devices(halves: &[(f64, f64)]) -> (Track, Track) {
        let start = step(None, 0.0, 7 * DAY, 0.0, 0);
        let (mut a, mut b) = (start.clone(), start);
        let (mut work_a, mut work_b, mut now) = (0.0, 0.0, 0);
        for (da, db) in halves {
            for _ in 0..6 {
                now += 5;
                work_a += da / 6.0;
                work_b += db / 6.0;
                let pct = ((work_a + work_b) / 1_000.0 + 1e-9).floor();
                a = step(Some(&a), pct, 7 * DAY, work_a, now);
                b = step(Some(&b), pct, 7 * DAY, work_b, now);
            }
        }
        (a, b)
    }

    #[test]
    fn two_devices_busy_at_once_do_not_both_claim_the_rise() {
        // Both always busy, taking turns at the heavy work: 11.8 points and 35.8.
        let mut halves = vec![(200.0, 3_000.0); 6];
        halves.extend([(5_000.0, 200.0); 2]);
        halves.extend([(100.0, 2_900.0); 6]);
        let (a, b) = two_devices(&halves);
        assert_eq!(a.last_pct, 47.0);
        // Going by activity alone, each would claim everything.
        assert_eq!((a.pc_pct, b.pc_pct), (47.0, 47.0));
        let (a, b) = (a.share(), b.share());
        // Never less than its real part, and over by no more than rounding and
        // what the other device did while waiting for the percentage to catch up.
        assert!((11.8..19.0).contains(&a.this_pc), "{a:?}");
        assert!((35.8..43.0).contains(&b.this_pc), "{b:?}");
        assert_eq!(a.this_pc + a.other, 47.0);
    }

    #[test]
    fn a_device_on_its_own_keeps_the_whole_rise() {
        let mut halves = vec![(300.0, 0.0); 10];
        halves.extend([(6_000.0, 0.0), (0.0, 0.0), (50.0, 0.0), (4_000.0, 0.0), (900.0, 0.0)]);
        for n in 1..=halves.len() {
            let (a, _) = two_devices(&halves[..n]);
            assert_eq!(a.share().this_pc, a.last_pct, "after {n} half hours");
        }
    }

    #[test]
    fn work_the_percentage_has_not_caught_up_with_is_not_judged_yet() {
        let t = step(None, 0.0, 4 * DAY, 0.0, 0);
        let t = step(Some(&t), 5.0, 4 * DAY, 5_000.0, 5);
        let t = step(Some(&t), 5.0, 4 * DAY, 20_000.0, 35); // 15 points still to come
        let t = step(Some(&t), 20.0, 4 * DAY, 20_000.0, 60);
        assert_eq!(t.share().this_pc, 20.0);
        let t = step(Some(&t), 20.0, 4 * DAY, 20_000.0, 90);
        assert_eq!(t.share().this_pc, 20.0);
    }

    #[test]
    fn loads_what_older_versions_saved() {
        let t = step(None, 30.0, 4 * DAY, 5_000.0, 0);
        let mut old = serde_json::to_value(&t).unwrap();
        old.as_object_mut().unwrap().remove("readings");
        let back: Track = serde_json::from_value(old).unwrap();
        assert_eq!(back, Track { readings: Vec::new(), ..t });
    }

    #[test]
    fn an_early_reset_restarts_the_week() {
        let t = step(None, 30.0, 4 * DAY, 5_000.0, 0);
        let t = step(Some(&t), 80.0, 4 * DAY, 9_000.0, 5);
        // A banked reset: usage drops, the reset time doesn't move.
        let t = step(Some(&t), 2.0, 4 * DAY, 600.0, 10);
        assert_eq!(t.window_start, at(5));
        assert_eq!(parts(&t), (2.0, 2.0, 0.0, 0.0));
    }

    #[test]
    fn a_new_week_seen_from_its_start_is_fully_split() {
        let t = step(None, 90.0, 100, 5_000.0, 95);
        // The weekly reset passed between refreshes.
        let t = step(Some(&t), 1.0, 100 + 7 * DAY, 300.0, 102);
        assert_eq!(t.window_start, at(100));
        assert_eq!(parts(&t), (1.0, 1.0, 0.0, 0.0));
    }

    #[test]
    fn a_new_week_after_the_app_was_off_is_unsplit() {
        let t = step(None, 90.0, 100, 5_000.0, 95);
        // Quota was closed for two days; the new week began meanwhile.
        let t = step(Some(&t), 12.0, 100 + 7 * DAY, 3_000.0, 2 * DAY);
        assert_eq!(t.window_start, at(100));
        assert_eq!(parts(&t), (12.0, 0.0, 0.0, 12.0));
    }

    #[test]
    fn a_session_window_is_five_hours() {
        let mut t = begin(None, 10.0, Some(at(120)), SESSION, at(115));
        t.observe(10.0, 0.0, at(115));
        assert_eq!(t.window_start, at(120 - 300));
        // The session resets: a new one, watched from its start.
        let mut t = begin(Some(&t), 3.0, Some(at(120 + 300)), SESSION, at(125));
        t.observe(3.0, 200.0, at(125));
        assert_eq!(t.window_start, at(120));
        assert_eq!(parts(&t), (3.0, 3.0, 0.0, 0.0));
    }

    #[test]
    fn survives_a_save_and_load() {
        let t = step(None, 30.0, 4 * DAY, 5_000.0, 0);
        let back: Track = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }
}
