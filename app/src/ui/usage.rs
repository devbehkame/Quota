//! The usage page: how much of an account's limits was used each day, and which
//! projects its tokens on this PC went to.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Days, Local, NaiveDate};
use gpui::prelude::*;
use gpui::{div, px, relative, Animation, AnimationExt, AnyElement, Context, Div, MouseButton, ScrollHandle, SharedString, Stateful, Window};
use usage_core::providers::tokens::{LogCache, ProjectUsage};
use usage_core::{Account, ProviderKind};

use super::controls::{icon_button, link, para, text, tip, weight, Place, LINE};
use super::elements::{ease_out, spaced};
use super::format::{day_name, pct, short_day, tokens};
use super::main_window::{Action, MainView};
use super::meters::{bar, skeleton};
use super::theme::{halo, tabular, Theme, RADIUS_LG, RADIUS_SM};
use crate::commands;
use crate::history::Levels;

const RANGES: [u32; 2] = [7, 30];
/// Projects listed before "Show more".
const LISTED: usize = 8;
/// From here on, a limit counts as reached (the services round).
const FULL: f64 = 99.5;
const PLOT: f32 = 150.;
const AXIS: f32 = 38.;

pub struct UsagePage {
    account: String,
    days: u32,
    /// The gauge picked for the chart, if one was.
    gauge: Option<String>,
    /// The day under the pointer, counted from the left.
    hover: Option<usize>,
    show_all: bool,
    levels: Levels,
    labels: Vec<DayLabel>,
    /// `None` until counted.
    projects: Option<ProjectList>,
    loading: bool,
    /// Tells the answer that's still wanted from older ones.
    request: usize,
    /// What the logs held, so another look only reads what's new. Goes with the page.
    cache: Arc<Mutex<LogCache>>,
    pub(super) scroll: ScrollHandle,
}

struct DayLabel {
    day: NaiveDate,
    name: String,
    axis: Option<SharedString>,
}

/// Date formatting can call the OS. Keep labels through hover and scroll frames,
/// replacing them on a range change or at local midnight.
fn update_labels(labels: &mut Vec<DayLabel>, days: u32, today: NaiveDate) {
    if labels.len() == days as usize && labels.last().is_some_and(|label| label.day == today) {
        return;
    }
    let start = today - Days::new(u64::from(days) - 1);
    let every = if days > 10 { 7 } else { 1 };
    *labels = start.iter_days().take(days as usize).enumerate().map(|(n, day)| {
        let left = days as usize - 1 - n;
        let axis = left.is_multiple_of(every).then(|| if left == 0 { "Today".into() } else { short_day(day).into() });
        DayLabel { day, name: day_name(day), axis }
    }).collect();
}

#[derive(Default)]
struct ProjectList {
    all: u64,
    rows: Vec<(ProjectUsage, SharedString)>,
}

impl ProjectList {
    /// Compute totals and disambiguate names once, including projects hidden
    /// behind "Show more".
    fn new(projects: Vec<ProjectUsage>) -> Self {
        let all = projects.iter().map(|p| p.tokens.total()).sum();
        let names = project_names(&projects);
        let rows = projects.into_iter().zip(names.into_iter().map(SharedString::from)).collect();
        Self { all, rows }
    }
}

impl UsagePage {
    pub(super) fn prepare(&mut self) {
        update_labels(&mut self.labels, self.days, Local::now().date_naive());
    }
}

fn keeps_logs(kind: ProviderKind) -> bool {
    matches!(kind, ProviderKind::ClaudePlan | ProviderKind::CodexPlan)
}

/// A project's folder name, with the folder it's in where two are the same.
fn project_names(projects: &[ProjectUsage]) -> Vec<String> {
    let parts = |p: &ProjectUsage| {
        let mut parts = p.folder.rsplit(['/', '\\']).filter(|part| !part.is_empty()).map(str::to_string);
        (parts.next(), parts.next())
    };
    let (mut seen, mut twice) = (HashSet::new(), HashSet::new());
    for name in projects.iter().filter_map(|p| parts(p).0) {
        let name = name.to_lowercase();
        if !seen.insert(name.clone()) {
            twice.insert(name);
        }
    }
    let name = |p| match parts(p) {
        (None, _) => "Unknown folder".into(),
        (Some(name), Some(parent)) if twice.contains(&name.to_lowercase()) => format!("{parent}/{name}"),
        (Some(name), _) => name,
    };
    projects.iter().map(name).collect()
}

/// What the chart shows, in words. `since` is when recording began, if that's
/// within these days: nothing is known about the ones before.
fn summary(shown: &[Option<f64>], since: Option<NaiveDate>) -> String {
    let seen: Vec<f64> = shown.iter().flatten().copied().collect();
    let when = match since {
        Some(day) => format!("since recording began on {}", short_day(day)),
        None => format!("in the last {} days", shown.len()),
    };
    if seen.is_empty() {
        return format!("No readings {when}.");
    }
    match (seen.iter().filter(|used| **used >= FULL).count(), since) {
        (0, _) => format!("Peaked at {} {when}.", pct(seen.iter().copied().fold(0., f64::max))),
        (n, None) => format!("Reached the limit on {n} of the last {} days.", shown.len()),
        (1, _) => format!("Reached the limit on 1 day {when}."),
        (n, _) => format!("Reached the limit on {n} days {when}."),
    }
}

fn card(t: &'static Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(18.))
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .rounded(px(RADIUS_LG))
        .shadow(t.shadow())
}

/// A card's title with a line under it, and something on the right.
fn header(title: &'static str, line: impl Into<SharedString>, right: Option<AnyElement>, t: &'static Theme) -> Div {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(text(14., title).font_weight(weight(620.)))
                .child(para(12.5, line).mt(px(2.)).text_color(t.muted)),
        )
        .children(right)
}

impl MainView {
    pub(super) fn open_usage(&mut self, account: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.state else { return };
        let accounts = || state.accounts.iter().map(|a| &a.account);
        let first = accounts().find(|a| keeps_logs(a.kind)).or_else(|| accounts().next());
        let Some(account) = account.map(str::to_string).or_else(|| first.map(|a| a.id.clone())) else { return };
        self.close_popup(window, cx);
        self.usage = Some(UsagePage {
            account,
            days: 30,
            gauge: None,
            hover: None,
            show_all: false,
            levels: Levels::new(),
            labels: Vec::new(),
            projects: None,
            loading: false,
            request: 0,
            cache: Default::default(),
            scroll: ScrollHandle::new(),
        });
        window.focus(&self.focus, cx);
        self.load_usage(cx);
    }

    pub(super) fn close_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popup(window, cx);
        self.usage = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// New numbers came in for an account.
    pub(super) fn usage_changed(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.usage.as_ref().is_some_and(|page| page.account == id) {
            self.load_usage(cx);
        }
    }

    fn load_usage(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.usage else { return };
        page.levels = self.app.history.of(&page.account);
        page.request += 1;
        let account = self.state.as_ref().and_then(|s| s.accounts.iter().find(|a| a.account.id == page.account));
        page.loading = account.is_some_and(|a| keeps_logs(a.account.kind));
        cx.notify();
        if !page.loading {
            return;
        }
        let request = page.request;
        // A newly opened page can reuse the request number, but has its own cache.
        let cache = Arc::downgrade(&page.cache);
        let work = commands::project_tokens(self.app.clone(), page.account.clone(), page.days, page.cache.clone());
        let work = async move { work.await.map(|projects| ProjectList::new(projects.unwrap_or_default())) };
        self.run(work, cx, move |this, result, _| {
            let Some(page) = this.usage.as_mut() else { return };
            if page.request != request || !cache.ptr_eq(&Arc::downgrade(&page.cache)) {
                return;
            }
            page.loading = false;
            page.projects = Some(result.unwrap_or_default());
        });
    }

    fn change_usage(&mut self, change: impl FnOnce(&mut UsagePage), cx: &mut Context<Self>) {
        if let Some(page) = &mut self.usage {
            change(page);
            page.hover = None;
        }
        cx.notify();
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn usage_topbar(&self, narrow: bool, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            // As tall as the bar over the cards, so nothing jumps.
            .min_h(px(if narrow { 64. } else { 68. }))
            .px(px(if narrow { 14. } else { 28. }))
            .bg(t.bg)
            .border_b_1()
            .border_color(t.border)
            .child(
                icon_button("back", "arrowLeft", 18., false, at)
                    .aria_label("Back to accounts")
                    .tooltip(tip("Back (Esc)", t))
                    .on_click(cx.listener(|this, _, window, cx| this.close_usage(window, cx))),
            )
            .child(
                div()
                    .h(px(15. * LINE))
                    .text_size(px(15.))
                    .font_weight(weight(650.))
                    .child(spaced("Usage history", -0.01)),
            )
    }

    pub(super) fn usage_view(&self, page: &UsagePage, narrow: bool, at: Place, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = &self.state else { return div().into_any_element() };
        let accounts: Vec<&Account> = state.accounts.iter().map(|a| &a.account).collect();
        let Some(current) = accounts.iter().position(|a| a.id == page.account) else { return div().into_any_element() };

        let choices = accounts
            .iter()
            .map(|a| {
                let id = a.id.clone();
                let pick: Action = Rc::new(move |this, _, cx| {
                    let id = id.clone();
                    this.change_usage(
                        |page| {
                            page.account = id;
                            (page.gauge, page.projects, page.show_all) = (None, None, false);
                            page.cache = Default::default();
                        },
                        cx,
                    );
                    this.load_usage(cx);
                });
                (a.label.clone().into(), pick)
            })
            .collect();
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(self.dropdown("usage-account", Some(220.), current, choices, at, cx).aria_label("Account"))
            .child(self.ranges(page.days, at, cx));

        let kind = accounts[current].kind;
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .w_full()
            .max_w(px(880.))
            .mx_auto()
            .map(|el| if narrow { el.p(px(14.)) } else { el.px(px(28.)).pt(px(24.)).pb(px(40.)) })
            .child(filters)
            .child(self.limits_card(page, at, cx))
            .when(keeps_logs(kind), |el| el.child(self.projects_card(page, kind, at, cx)))
            .with_animation("usage-in", Animation::new(Duration::from_millis(140)).with_easing(ease_out), |el, t| el.opacity(t))
            .into_any_element()
    }

    /// "7 days | 30 days".
    fn ranges(&self, days: u32, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let mut raised = vec![halo(1., t.border)];
        raised.extend(t.shadow_sm());
        div()
            .flex_none()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .h(px(34.))
            .rounded(px(RADIUS_SM + 2.))
            .bg(t.surface_2)
            .border_1()
            .border_color(t.border)
            .children(RANGES.map(|range| {
                let ring = vec![halo(3., t.ring), halo(1., t.surface_2)];
                let picked = range == days;
                div()
                    .id(("range", range as usize))
                    .h_full()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_SM))
                    .font_weight(weight(550.))
                    .text_color(if picked { t.text } else { t.muted })
                    .when(picked, |b| b.bg(t.surface).shadow(raised.clone()))
                    .hover(|s| s.text_color(t.text))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(at.active, |b| b.tab_index(0).focus_visible(move |s| s.shadow(ring)))
                    .child(text(12.5, format!("{range} days")))
                    .when(!picked, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.change_usage(|page| page.days = range, cx);
                            this.load_usage(cx);
                        }))
                    })
            }))
    }

    /// The gauges with readings or a limit now: as the account's card has them,
    /// then ones it no longer has.
    fn gauges(&self, page: &UsagePage) -> Vec<String> {
        let usage = self.snaps.get(&page.account).and_then(|s| s.usage.as_ref());
        let now = usage.iter().flat_map(|u| &u.meters).filter(|m| m.percent_used.is_some()).map(|m| &m.label);
        let mut names: Vec<String> = Vec::new();
        for name in now.chain(page.levels.values().flat_map(|gauges| gauges.keys())) {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        names
    }

    fn limits_card(&self, page: &UsagePage, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let at = Place { behind: t.surface, ..at };
        let gauges = self.gauges(page);
        let title = "Limit used each day";
        // The week says most about whether the plan fits.
        let usual = gauges.iter().position(|g| g.starts_with("Weekly · all")).or_else(|| gauges.iter().position(|g| g.starts_with("Weekly")));
        let picked = page.gauge.as_ref().and_then(|name| gauges.iter().position(|g| g == name)).or(usual).unwrap_or(0);
        let Some(gauge) = gauges.get(picked) else {
            let why = if self.snaps.get(&page.account).is_some_and(|s| s.usage.is_some()) {
                "This account doesn't report a limit, so there's nothing to chart."
            } else {
                "Nothing recorded yet. Each refresh notes how much of the limit is used."
            };
            return card(t).child(header(title, why, None, t));
        };

        let days = &page.labels;
        let shown: Vec<Option<f64>> = days.iter().map(|label| page.levels.get(&label.day)?.get(gauge).copied()).collect();
        // Said only while the record is shorter than the range.
        let first = page.levels.iter().find(|(_, gauges)| gauges.contains_key(gauge)).map(|(day, _)| *day);
        let line = match page.hover.and_then(|n| days.get(n).zip(shown.get(n))) {
            Some((day, Some(used))) => format!("{}: up to {} used", day.name, pct(*used)),
            Some((day, None)) => format!("{}: no reading", day.name),
            None => summary(&shown, first.filter(|day| days.first().is_some_and(|label| *day > label.day))),
        };
        let picker = (gauges.len() > 1).then(|| {
            let choices = gauges
                .iter()
                .map(|name| {
                    let name = name.clone();
                    let label = name.clone().into();
                    let pick: Action = Rc::new(move |this, _, cx| this.change_usage(|page| page.gauge = Some(name.clone()), cx));
                    (label, pick)
                })
                .collect();
            self.dropdown("usage-gauge", None, picked, choices, at, cx).aria_label("Limit").into_any_element()
        });
        let full = shown.iter().flatten().any(|used| *used >= FULL);
        card(t)
            .child(header(title, line, picker, t))
            .child(self.chart(days, &shown, page.hover, t, cx).mt(px(18.)))
            .when(full, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .mt(px(10.))
                        .pl(px(AXIS))
                        .child(div().size(px(8.)).rounded(px(2.)).bg(t.danger))
                        .child(text(12., "Reached the limit").text_color(t.muted)),
                )
            })
    }

    /// A column a day, from 0 to 100%.
    fn chart(&self, days: &[DayLabel], shown: &[Option<f64>], hover: Option<usize>, t: &'static Theme, cx: &mut Context<Self>) -> Div {
        let count = days.len();
        let grid = [100, 50, 0].map(|level| {
            let y = PLOT * (1. - level as f32 / 100.);
            let line = 11. * LINE;
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(y))
                .child(div().absolute().left(px(AXIS)).right_0().top_0().h(px(1.)).bg(if level == 0 { t.border_strong } else { t.border }))
                .child(
                    text(11., format!("{level}%"))
                        .absolute()
                        .left_0()
                        .top(px(-line / 2.))
                        .text_color(t.muted)
                        .font_features(tabular()),
                )
        });
        let columns = days.iter().zip(shown).enumerate().map(|(n, (day, used))| {
            let said = used.map_or_else(|| "no reading".into(), |used| format!("up to {} used", pct(used)));
            div()
                .id(("day", n))
                .aria_label(SharedString::from(format!("{}: {said}", day.name)))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .justify_center()
                .items_end()
                .rounded(px(4.))
                .when(hover == Some(n), |el| el.bg(t.text.alpha(0.05)))
                .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                    let Some(page) = &mut this.usage else { return };
                    if *inside {
                        page.hover = Some(n);
                    } else if page.hover == Some(n) {
                        page.hover = None;
                    }
                    cx.notify();
                }))
                .children(used.map(|used| {
                    div()
                        .w(relative(0.68))
                        .max_w(px(24.))
                        // Even 0% leaves a trace, unlike a day without readings.
                        .h(px((PLOT * used as f32 / 100.).max(2.)))
                        .rounded_t(px(if used > 4. { 4. } else { 1. }))
                        .bg(if used >= FULL { t.danger } else { t.primary })
                }))
        });
        let labels = days.iter().enumerate().filter_map(|(n, day)| {
            let label = text(11., day.axis.clone()?).text_color(t.muted);
            let slot = div().absolute().top_0().flex().child(label);
            // Under its column. A narrow last one would stick out of the chart.
            Some(if n + 1 == count && count > 10 {
                slot.right_0()
            } else {
                slot.left(relative(n as f32 / count as f32)).w(relative(1. / count as f32)).justify_center()
            })
        });
        div()
            .child(
                div()
                    .relative()
                    .h(px(PLOT))
                    .children(grid)
                    .child(div().absolute().top_0().bottom_0().left(px(AXIS)).right_0().flex().children(columns)),
            )
            .child(div().relative().h(px(11. * LINE)).mt(px(8.)).ml(px(AXIS)).children(labels))
    }

    fn projects_card(&self, page: &UsagePage, kind: ProviderKind, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let at = Place { behind: t.surface, ..at };
        let title = "Tokens by project";
        let tool = if kind == ProviderKind::CodexPlan { "Codex" } else { "Claude Code" };
        let Some(projects) = &page.projects else {
            return card(t)
                .child(header(title, format!("Reading {tool}'s logs…"), None, t))
                .child(div().mt(px(16.)).child(skeleton(0, t)));
        };
        let all = projects.all;
        let projects = &projects.rows;
        if projects.is_empty() {
            return card(t).child(header(title, format!("{tool} wasn't used on this PC in the last {} days.", page.days), None, t));
        }
        // One more fits where the link would go.
        let many = projects.len() > LISTED + 1;
        let listed = if many && !page.show_all { LISTED } else { projects.len() };
        let rows = projects.iter().take(listed).enumerate().map(|(n, (p, name))| project_row(n, p, name.clone(), all, t));
        let sum = text(14., format!("{} tokens", tokens(all))).font_weight(weight(620.)).into_any_element();
        card(t)
            .child(header(title, format!("From {tool}'s logs on this PC, cached input included."), Some(sum), t))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .mt(px(18.))
                    // The numbers of the range picked before, until the new ones are in.
                    .when(page.loading, |el| el.opacity(0.55))
                    .children(rows),
            )
            .when(many, |el| {
                let label = if page.show_all { "Show fewer".to_string() } else { format!("Show {} more", projects.len() - LISTED) };
                el.child(div().flex().mt(px(16.)).child(link("more-projects", 12.5, label, false, at).on_click(cx.listener(|this, _, _, cx| {
                    this.change_usage(|page| page.show_all = !page.show_all, cx);
                }))))
            })
    }
}

fn project_row(n: usize, p: &ProjectUsage, name: SharedString, all: u64, t: &'static Theme) -> Stateful<Div> {
    let u = &p.tokens;
    let share = u.total() as f64 / all.max(1) as f64 * 100.;
    let share_text = if share < 1. { "<1%".to_string() } else { pct(share) };
    let folder = if p.folder.is_empty() { "The logs don't say which folder." } else { &p.folder };
    let about = format!(
        "{folder}\n{} input · {} output · {} cache",
        tokens(u.input),
        tokens(u.output),
        tokens(u.cache_read + u.cache_write)
    );
    div()
        .id(("project", n))
        .aria_label(SharedString::from(format!("{name}: {} tokens, {share_text}", tokens(u.total()))))
        .tooltip(tip(about, t))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .mb(px(6.))
                .font_features(tabular())
                .child(text(13., name).flex_1().min_w_0().truncate().font_weight(weight(550.)))
                .child(text(12.5, tokens(u.total())).text_color(t.text_2))
                .child(div().flex_none().w(px(36.)).flex().justify_end().child(text(12.5, share_text).text_color(t.muted))),
        )
        .child(bar(share, t.primary, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_with_the_same_name_show_where_they_are() {
        let project = |folder: &str| ProjectUsage { folder: folder.into(), tokens: Default::default() };
        let folders = [r"d:\code\quota", r"d:\work\shop\api", "/home/me/weather/API", "", r"d:\"].map(project);
        assert_eq!(project_names(&folders), ["quota", "shop/api", "weather/API", "Unknown folder", "d:"]);
    }

    #[test]
    fn hidden_projects_count_for_totals_and_duplicate_names() {
        let mut projects = Vec::new();
        for n in 0..LISTED + 2 {
            let folder = format!("root/{n}/{}", if n == 0 || n > LISTED { "api" } else { "other" });
            projects.push(ProjectUsage { folder, tokens: usage_core::TokenUsage { input: 2, ..Default::default() } });
        }
        let list = ProjectList::new(projects);
        assert_eq!(list.all, 2 * (LISTED as u64 + 2));
        assert_eq!(list.rows[0].1.as_ref(), "0/api");
    }

    #[test]
    fn labels_are_reused_until_the_day_or_range_changes() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let mut labels = Vec::new();
        update_labels(&mut labels, 30, today);
        let indices: Vec<_> = labels.iter().enumerate().filter_map(|(n, l)| l.axis.as_ref().map(|_| n)).collect();
        assert_eq!(indices, [1, 8, 15, 22, 29]);
        labels[0].name = "cached".into();
        update_labels(&mut labels, 30, today);
        assert_eq!(labels[0].name, "cached");
        update_labels(&mut labels, 7, today);
        assert_eq!(labels.len(), 7);
        assert!(labels.iter().all(|l| l.axis.is_some()));
        update_labels(&mut labels, 7, today + Days::new(1));
        assert_eq!(labels[6].day, today + Days::new(1));
        assert_eq!(labels[6].axis.as_deref(), Some("Today"));
    }

    /// Isolates the work around the GPUI elements, including the first cache fill.
    /// Run with `cargo test usage_redraw_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "local performance measurement"]
    fn usage_redraw_cost() {
        use std::hint::black_box;
        use std::time::Instant;

        const FRAMES: usize = 100;
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let projects: Vec<_> = (0..200).map(|n| ProjectUsage {
            folder: format!("root/team{}/repo{}", n / 25, n % 25),
            tokens: usage_core::TokenUsage { input: n + 1, ..Default::default() },
        }).collect();

        let start = Instant::now();
        for _ in 0..FRAMES {
            // Previously formatted the dates of every column and axis label.
            for (n, day) in (today - Days::new(29)).iter_days().take(30).enumerate() {
                black_box(day_name(day));
                if n != 29 && (29 - n).is_multiple_of(7) {
                    black_box(short_day(day));
                }
            }
            black_box(black_box(&projects).iter().map(|p| p.tokens.total()).sum::<u64>());
            for name in project_names(&projects).into_iter().take(LISTED) {
                black_box(SharedString::from(name));
            }
        }
        let before = start.elapsed();

        let start = Instant::now();
        let mut labels = Vec::new();
        let list = ProjectList::new(projects);
        for _ in 0..FRAMES {
            update_labels(&mut labels, 30, black_box(today));
            black_box(&labels);
            black_box(list.all);
            for (_, name) in list.rows.iter().take(LISTED) {
                black_box(name.clone());
            }
        }
        let after = start.elapsed();
        eprintln!("{FRAMES} redraws (date labels and project names/totals only), uncached {before:?}, cached {after:?}");
    }

    #[test]
    fn the_summary_says_how_often_the_limit_was_reached() {
        assert_eq!(summary(&[None, Some(40.), Some(71.2)], None), "Peaked at 71% in the last 3 days.");
        assert_eq!(summary(&[Some(100.), None, Some(99.6), Some(99.)], None), "Reached the limit on 2 of the last 4 days.");
        assert_eq!(summary(&[None; 7], None), "No readings in the last 7 days.");
        // Nothing is claimed about days before the record.
        let day = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let text = summary(&[None, Some(45.)], Some(day));
        assert_eq!(text, format!("Peaked at 45% since recording began on {}.", short_day(day)));
    }
}
