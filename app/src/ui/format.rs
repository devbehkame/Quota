//! Numbers and times as the interface writes them.

use std::sync::LazyLock;

use chrono::{DateTime, Local, NaiveDate, Utc};
use usage_core::{Meter, Unit};

/// How this PC writes numbers and times.
struct Locale {
    thousands: String,
    decimal: String,
    month_first: bool,
}

#[cfg(windows)]
static LOCALE: LazyLock<Locale> = LazyLock::new(|| {
    use windows_sys::Win32::Globalization::{LOCALE_IDATE, LOCALE_SDECIMAL, LOCALE_STHOUSAND};
    Locale {
        thousands: win::info(LOCALE_STHOUSAND).unwrap_or_else(|| ",".into()),
        decimal: win::info(LOCALE_SDECIMAL).unwrap_or_else(|| ".".into()),
        month_first: win::info(LOCALE_IDATE).is_none_or(|order| order == "0"),
    }
});

#[cfg(not(windows))]
static LOCALE: LazyLock<Locale> =
    LazyLock::new(|| Locale { thousands: ",".into(), decimal: ".".into(), month_first: true });

#[cfg(windows)]
mod win {
    use std::ptr::null;

    use chrono::{DateTime, Datelike, Local, Timelike};
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::Globalization::{GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, TIME_NOSECONDS};

    fn text(written: i32, buf: &[u16]) -> Option<String> {
        (written > 1).then(|| String::from_utf16_lossy(&buf[..written as usize - 1]))
    }

    pub fn info(kind: u32) -> Option<String> {
        let mut buf = [0u16; 16];
        // SAFETY: a null locale is the user's own; `buf` and its length match.
        let n = unsafe { GetLocaleInfoEx(null(), kind, buf.as_mut_ptr(), buf.len() as i32) };
        text(n, &buf)
    }

    fn system_time(t: &DateTime<Local>) -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: t.year() as u16,
            wMonth: t.month() as u16,
            wDayOfWeek: 0,
            wDay: t.day() as u16,
            wHour: t.hour() as u16,
            wMinute: t.minute() as u16,
            wSecond: t.second() as u16,
            wMilliseconds: 0,
        }
    }

    pub fn time(t: &DateTime<Local>) -> Option<String> {
        let mut buf = [0u16; 80];
        // SAFETY: valid SYSTEMTIME, and a buffer with its own length.
        let n = unsafe {
            GetTimeFormatEx(null(), TIME_NOSECONDS, &system_time(t), null(), buf.as_mut_ptr(), buf.len() as i32)
        };
        text(n, &buf)
    }

    pub fn date(t: &DateTime<Local>, picture: &str) -> Option<String> {
        let picture: Vec<u16> = picture.encode_utf16().chain(Some(0)).collect();
        let mut buf = [0u16; 80];
        // SAFETY: as above; `picture` is NUL-terminated.
        let n = unsafe {
            GetDateFormatEx(null(), 0, &system_time(t), picture.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, null())
        };
        text(n, &buf)
    }
}

pub fn clock(t: &DateTime<Local>) -> String {
    #[cfg(windows)]
    if let Some(s) = win::time(t) {
        return s;
    }
    t.format("%-I:%M %p").to_string()
}

fn day(t: &DateTime<Local>) -> String {
    #[cfg(windows)]
    if let Some(s) = win::date(t, if LOCALE.month_first { "ddd, MMM d" } else { "ddd, d MMM" }) {
        return s;
    }
    t.format(if LOCALE.month_first { "%a, %b %-d" } else { "%a, %-d %b" }).to_string()
}

/// A date without a year, e.g. "Oct 24".
pub fn short_day(date: NaiveDate) -> String {
    #[cfg(windows)]
    if let Some(s) = noon(date).and_then(|t| win::date(&t, if LOCALE.month_first { "MMM d" } else { "d MMM" })) {
        return s;
    }
    date.format(if LOCALE.month_first { "%b %-d" } else { "%-d %b" }).to_string()
}

/// With its weekday, e.g. "Fri, Oct 24".
pub fn day_name(date: NaiveDate) -> String {
    noon(date).map_or_else(|| short_day(date), |t| day(&t))
}

/// A moment that every day has, whatever its clocks do.
fn noon(date: NaiveDate) -> Option<DateTime<Local>> {
    date.and_hms_opt(12, 0, 0)?.and_local_timezone(Local).earliest()
}

/// "12345.678" as "12,345.68" (with this PC's separators).
fn grouped(v: f64, digits: usize) -> String {
    let plain = format!("{v:.digits$}");
    let (whole, fraction) = plain.split_once('.').unwrap_or((&plain, ""));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push_str(&LOCALE.thousands);
        }
        out.push(c);
    }
    if !fraction.is_empty() {
        out.push_str(&LOCALE.decimal);
        out.push_str(fraction);
    }
    out
}

/// Half rounds up, as on the web.
fn round(v: f64) -> f64 {
    (v + 0.5).floor()
}

pub fn count(v: f64) -> String {
    let v = round(v);
    if v < 0. { format!("-{}", grouped(-v, 0)) } else { grouped(v, 0) }
}

fn symbol(unit: Unit) -> &'static str {
    if unit == Unit::Cny { "¥" } else { "$" }
}

pub fn money(unit: Unit, v: f64) -> String {
    if unit == Unit::Count {
        return count(v);
    }
    let abs = v.abs();
    let sign = if v < 0. { "-" } else { "" };
    format!("{sign}{}{}", symbol(unit), grouped(abs, if abs >= 1000. { 0 } else { 2 }))
}

pub fn pct(v: f64) -> String {
    format!("{}%", round(v))
}

fn span(ms: i64) -> String {
    let m = ((ms as f64 / 60_000.).round() as i64).max(1);
    let (h, d) = (m / 60, m / 1440);
    match () {
        _ if m < 60 => format!("{m}m"),
        _ if h < 24 && m % 60 != 0 => format!("{h}h {}m", m % 60),
        _ if h < 24 => format!("{h}h"),
        _ if h % 24 != 0 => format!("{d}d {}h", h % 24),
        _ => format!("{d}d"),
    }
}

pub fn until(t: DateTime<Utc>) -> String {
    let ms = (t - Utc::now()).num_milliseconds();
    if ms <= 0 { "now".into() } else { format!("in {}", span(ms)) }
}

pub fn ago(t: DateTime<Utc>) -> String {
    let ms = (Utc::now() - t).num_milliseconds();
    if ms < 45_000 { "just now".into() } else { format!("{} ago", span(ms)) }
}

/// The time if it's today, else the date and time.
pub fn reset_label(t: DateTime<Utc>) -> String {
    if t.with_timezone(&Local).date_naive() == Local::now().date_naive() {
        clock(&t.with_timezone(&Local))
    } else {
        date_label(t)
    }
}

/// A full date and time, e.g. "Fri, Oct 24, 3:00 PM".
pub fn date_label(t: DateTime<Utc>) -> String {
    let t = t.with_timezone(&Local);
    format!("{}, {}", day(&t), clock(&t))
}

/// A token count in a few characters: 950, 12.4K, 3.1M, 1.2B.
pub fn tokens(n: u64) -> String {
    for (size, unit) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
        let v = n as f64 / size;
        if v >= 100. {
            return format!("{}{unit}", round(v));
        }
        if v >= 1. {
            let text = format!("{v:.1}");
            return format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text));
        }
    }
    n.to_string()
}

/// Remaining share of the limit, 0–100, if the meter has a limit.
pub fn left_pct(m: &Meter) -> Option<f64> {
    m.percent_used.map(|used| (100. - used).max(0.))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Good,
    Warn,
    Danger,
    Neutral,
}

pub fn level(m: &Meter) -> Level {
    match left_pct(m) {
        None => Level::Neutral,
        Some(left) if left < 15. => Level::Danger,
        Some(left) if left < 40. => Level::Warn,
        Some(_) => Level::Good,
    }
}

/// The headline number and caption for a meter.
pub fn headline(m: &Meter) -> (String, &'static str) {
    if m.unit == Unit::Percent {
        return (pct(left_pct(m).unwrap_or(0.)), "left");
    }
    if let Some(remaining) = m.remaining {
        return (money(m.unit, remaining), "left");
    }
    (money(m.unit, m.used.unwrap_or(0.)), if m.unit == Unit::Count { "used" } else { "spent" })
}

/// The meter to show for a widget slot: the named one, or the one with least left.
pub fn pick_meter<'a>(meters: &'a [Meter], wanted: Option<&str>) -> Option<&'a Meter> {
    if let Some(m) = wanted.and_then(|w| meters.iter().find(|m| m.label == w)) {
        return Some(m);
    }
    tightest(meters.iter()).or_else(|| meters.first())
}

/// The first of the meters with the least left.
pub fn tightest<'a>(meters: impl Iterator<Item = &'a Meter>) -> Option<&'a Meter> {
    let mut best: Option<(&Meter, f64)> = None;
    for m in meters {
        let Some(left) = left_pct(m) else { continue };
        if best.is_none_or(|(_, least)| left < least) {
            best = Some((m, left));
        }
    }
    best.map(|(m, _)| m)
}

/// A very short value for tight spaces: "65%", "$74", "71".
pub fn compact(m: &Meter) -> String {
    if m.unit == Unit::Percent {
        return pct(left_pct(m).unwrap_or(0.));
    }
    if let Some(left) = left_pct(m).filter(|_| m.unit != Unit::Count) {
        return pct(left);
    }
    let v = m.remaining.or(m.used).unwrap_or(0.);
    if m.unit == Unit::Count {
        return count(v);
    }
    let sym = symbol(m.unit);
    match v {
        _ if v >= 100. => format!("{sym}{}", round(v)),
        _ if v >= 10. => format!("{sym}{v:.0}"),
        _ => format!("{sym}{v:.1}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_read_naturally() {
        let m = 60_000;
        assert_eq!(span(0), "1m");
        assert_eq!(span(59 * m), "59m");
        assert_eq!(span(60 * m), "1h");
        assert_eq!(span(135 * m), "2h 15m");
        assert_eq!(span(24 * 60 * m), "1d");
        assert_eq!(span(51 * 60 * m), "2d 3h");
    }

    #[test]
    fn token_counts_are_short() {
        let got = [950, 12_400, 3_000_000, 293_400_000, 1_250_000_000].map(tokens);
        assert_eq!(got, ["950", "12.4K", "3M", "293M", "1.2B"]);
    }

    #[test]
    fn compact_values_fit_the_widget() {
        let spend = |used| Meter::spend("Month", Unit::Usd, used, None);
        assert_eq!(compact(&spend(4.25)), "$4.2");
        assert_eq!(compact(&spend(74.2)), "$74");
        assert_eq!(compact(&spend(1234.)), "$1234");
        assert_eq!(compact(&Meter::percent("Session", 35., None)), "65%");
    }

    #[test]
    fn widgets_show_the_tightest_limit_unless_told() {
        let meters = [Meter::percent("Session", 20., None), Meter::percent("Weekly", 70., None)];
        assert_eq!(pick_meter(&meters, None).unwrap().label, "Weekly");
        assert_eq!(pick_meter(&meters, Some("Session")).unwrap().label, "Session");
        assert_eq!(pick_meter(&meters, Some("gone")).unwrap().label, "Weekly");
        assert!(pick_meter(&[], None).is_none());
    }
}
