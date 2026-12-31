//! What's on an account card: gauges, banked resets, and tokens used on this
//! PC. Shared by the main window and the widget's hover card.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{div, px, relative, AnimationExt, AnyElement, Div, Hsla, SharedString, Stateful};
use usage_core::{LimitResets, Meter, Period, TokenUsage, Unit, WeeklyShare};

use super::controls::{baseline, para, text, tip, weight, LINE};
use super::elements::spaced;
use super::format::{date_label, headline, left_pct, level, money, pct, reset_label, tokens, until, Level};
use super::theme::{tabular, Theme, RADIUS};

pub fn level_color(level: Level, t: &Theme) -> Hsla {
    match level {
        Level::Good => t.good,
        Level::Warn => t.warn,
        Level::Danger => t.danger,
        Level::Neutral => t.primary,
    }
}

/// A bold name on the left, something muted on the right.
fn heading(label: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(px(8.))
        .text_size(px(12.))
        // Makes up for the fractions GPUI rounds off below.
        .mb(px(0.6))
        .child(para(12., label).text_color(t.text_2).font_weight(weight(550.)))
}

/// A rounded bar, `fill` percent full.
pub fn bar(fill: f64, color: Hsla, t: &Theme) -> Div {
    div()
        .h(px(6.))
        .rounded_full()
        .bg(t.track)
        .overflow_hidden()
        .child(div().h_full().w(relative(fill as f32 / 100.)).rounded_full().bg(color))
}

/// One gauge.
pub fn meter(n: usize, m: &Meter, t: &'static Theme) -> Stateful<Div> {
    let (value, caption) = headline(m);
    let left = left_pct(m);
    let of = match (m.used, m.limit) {
        (Some(used), _) if m.unit == Unit::Percent => Some(format!("{} used", pct(used))),
        (Some(used), Some(limit)) => Some(format!("{} of {}", money(m.unit, used), money(m.unit, limit))),
        _ => None,
    };
    let big = (22., 22. * 1.1);
    div()
        .id(("meter", n))
        .child(heading(m.label.clone(), t).when_some(m.resets_at, |row, at| {
            row.child(
                text(12., format!("Resets {}", until(at)))
                    .id("reset")
                    .text_color(t.muted)
                    // Local date/time formatting can call the OS. Only do it on hover.
                    .tooltip(move |window, cx| tip(format!("Resets {}", reset_label(at)), t)(window, cx)),
            )
        }))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(5.))
                // GPUI rounds each length to whole pixels. This keeps the sum right.
                .min_h(px(25.8))
                .mt(px(3.))
                .mb(px(8.))
                .child(
                    div()
                        .flex_none()
                        .h(px(big.1))
                        .text_size(px(big.0))
                        .line_height(relative(1.1))
                        .font_weight(weight(650.))
                        .font_features(tabular())
                        .child(spaced(value, -0.02)),
                )
                .child(
                    text(12.5, caption)
                        .mt(baseline(big, (12.5, 12.5 * LINE)))
                        .text_color(t.muted)
                        .font_weight(weight(500.)),
                )
                .when_some(of, |row, of| {
                    row.child(
                        text(12., of)
                            .ml_auto()
                            .mt(baseline(big, (12., 12. * LINE)))
                            .text_color(t.muted)
                            .font_features(tabular()),
                    )
                }),
        )
        .when_some(left, |el, left| {
            el.child(
                bar(left, level_color(level(m), t), t)
                    .id("bar")
                    .role(gpui::accesskit::Role::ProgressIndicator)
                    .aria_label(SharedString::from(format!("{}: {} left", m.label, pct(left)))),
            )
        })
        .when_some(m.detail.clone(), |el, detail| el.child(para(12., detail).mt(px(6.)).text_color(t.muted)))
}

/// One line per reset, soonest first, up to `max`: what it is and when it expires.
pub fn reset_list(r: &LimitResets, max: usize, t: &Theme) -> Div {
    if r.items.is_empty() {
        let message = if r.available > 0 {
            "The expiry dates weren't reported."
        } else {
            "None right now. When you get one, it shows here with its expiry date."
        };
        return para(12., message).text_color(t.muted);
    }
    let more = r.items.len().saturating_sub(max);
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(r.items.iter().take(max).map(|item| {
            let name = item.label.clone().unwrap_or_else(|| "Limit reset".into());
            let when = match item.expires_at {
                Some(at) => format!("Expires {} · {}", date_label(at), until(at)),
                None => "No expiry date".into(),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div().flex().text_size(px(12.)).child(para(12., name).font_weight(weight(600.))).when(
                        item.count > 1,
                        |row| {
                            let times = text(12., format!("\u{a0}×{}", item.count));
                            row.child(times.text_color(t.muted).font_weight(weight(550.)))
                        },
                    ),
                )
                .child(para(12., when).text_color(t.muted))
        }))
        .when(more > 0, |list| list.child(text(12., format!("+{more} more")).text_color(t.muted)))
}

/// Banked limit resets: how many, and when the next one expires.
pub fn resets_row(r: &LimitResets, t: &Theme) -> Div {
    let next = r.items.iter().find_map(|i| i.expires_at);
    let count = if r.available > 0 { format!("{} available", r.available) } else { "None".into() };
    let count = text(12., count);
    div()
        .flex()
        .flex_wrap()
        .justify_between()
        .gap_x(px(8.))
        .gap_y(px(4.))
        .text_size(px(12.))
        .child(text(12., "Limit resets").text_color(t.text_2).font_weight(weight(550.)))
        .child(
            div()
                .flex()
                .gap(px(5.))
                .child(if r.available > 0 {
                    count.font_weight(weight(650.))
                } else {
                    count.text_color(t.muted).font_weight(weight(550.))
                })
                .when_some(next, |row, at| {
                    row.child(text(12., format!("· next expires {}", until(at))).text_color(t.muted))
                }),
        )
}

/// The hover card can't open a popup of its own, so the next two go under the row.
pub fn resets_inline(r: &LimitResets, t: &Theme) -> Div {
    let row = resets_row(r, t);
    if r.items.is_empty() {
        return row;
    }
    div().flex().flex_col().gap(px(8.)).child(row).child(
        div().px(px(11.)).py(px(9.)).rounded(px(RADIUS)).bg(t.surface_2).child(reset_list(r, 2, t)),
    )
}

pub fn notes(list: &[String], t: &Theme) -> Div {
    div()
        .px(px(11.))
        .py(px(9.))
        .rounded(px(RADIUS))
        .bg(t.surface_2)
        .text_color(t.muted)
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(list.iter().map(|note| para(12., note.clone())))
}

/// How a part of a split bar is drawn.
#[derive(Clone, Copy)]
enum Paint {
    Solid(Hsla),
    Striped(Hsla),
}

impl Paint {
    fn fill(self, el: Div) -> Div {
        match self {
            Paint::Solid(color) => el.bg(color),
            Paint::Striped(color) => el.bg(gpui::pattern_slash(color, 3., 3.)),
        }
    }
}

/// A bar split into parts (percent of its width).
fn split_bar(parts: &[(Paint, f64)], gap: f32, t: &Theme) -> Div {
    div().flex().gap(px(gap)).h(px(6.)).rounded_full().overflow_hidden().bg(t.track).children(
        parts.iter().filter(|(_, share)| *share > 0.).map(|(paint, share)| {
            // Taller than the bar, so only the top corners show as rounded.
            paint
                .fill(div())
                .h(px(28.))
                .min_w(px(24.))
                .w(relative(share.min(100.) as f32 / 100.))
                .flex_shrink(1.)
                .rounded(px(6.))
        }),
    )
}

/// One entry of the legend under a split bar.
fn legend(n: usize, paint: Paint, label: &'static str, value: String, share: Option<String>, t: &Theme) -> Stateful<Div> {
    div()
        .id(("legend", n))
        .flex()
        .items_center()
        .gap(px(5.))
        .font_features(tabular())
        .child(paint.fill(div()).flex_none().size(px(7.)).rounded(px(2.)))
        .child(text(12., label).text_color(t.text_2))
        .child(text(12., value).font_weight(weight(650.)))
        .when_some(share, |el, share| el.child(text(12., share).text_color(t.muted)))
}

fn legends(entries: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div().flex().flex_wrap().gap_x(px(14.)).gap_y(px(4.)).children(entries)
}

/// Tokens used in a limit window (from the local logs): the total, a bar split
/// into input / output / cache, each part's share of the whole, and this PC's
/// share of the limit.
pub fn tokens_view(u: &TokenUsage, source: &'static str, t: &'static Theme) -> Stateful<Div> {
    let (name, limit) = if u.period == Period::Session { ("session", "5-hour session") } else { ("week", "weekly") };
    let cache = u.cache_read + u.cache_write;
    let all = u.total();
    let share = |v: u64| if all > 0 { v as f64 / all as f64 * 100. } else { 0. };
    let share_text = |v: u64| match share(v) {
        p if p > 0. && p < 1. => "<1%".into(),
        p if p > 99. && p < 100. => ">99%".into(),
        p => pct(p),
    };
    let cache_tip = if u.cache_write > 0 {
        format!(" ({} read, {} written)", tokens(u.cache_read), tokens(u.cache_write))
    } else {
        " (read from the prompt cache)".into()
    };
    let exactly = |label: &str, v: u64| format!("{label}: {} tokens", super::format::count(v as f64));
    let parts = [
        (Paint::Solid(t.primary), "Input", u.input, exactly("Input", u.input)),
        (Paint::Solid(t.good), "Output", u.output, exactly("Output", u.output)),
        (Paint::Solid(t.muted), "Cache", cache, format!("Cache: {}{cache_tip}", tokens(cache))),
    ];
    let since = u.since;
    div()
        .id("tokens")
        .flex()
        .flex_col()
        .gap(px(7.))
        .tooltip(move |window, cx| {
            let text = format!(
                "Since {}, when this {limit} limit started (or was last reset). Counted from {source} on this PC.",
                date_label(since)
            );
            tip(text, t)(window, cx)
        })
        .child(
            heading(format!("Tokens this {name}"), t)
                .child(text(12., format!("{} total", tokens(all))).text_color(t.muted).font_features(tabular())),
        )
        .child(split_bar(&parts.each_ref().map(|(paint, _, v, _)| (*paint, share(*v))), 2., t))
        .child(legends(parts.into_iter().enumerate().map(|(n, (paint, label, v, about))| {
            legend(n, paint, label, tokens(v), Some(share_text(v)), t).tooltip(tip(about, t))
        })))
        .when_some(u.share.as_ref(), |el, s| el.child(share_view(s, name, t)))
}

/// This PC's estimated share of a limit (session or week), next to other devices.
fn share_view(s: &WeeklyShare, name: &'static str, t: &'static Theme) -> Stateful<Div> {
    let p = |v: f64| if v > 0. && v < 1. { "<1%".into() } else { pct(v) };
    let mut parts =
        vec![(Paint::Solid(t.primary), "This PC", s.this_pc), (Paint::Solid(t.muted), "Other devices", s.other)];
    if s.unsplit > 0. {
        parts.push((Paint::Striped(t.muted), "Not split yet", s.unsplit));
    }
    let (tracked_since, estimated, unsplit) = (s.tracked_since, s.estimated, s.unsplit > 0.);
    div()
        .id("share")
        .flex()
        .flex_col()
        .gap(px(7.))
        .mt(px(4.))
        .tooltip(move |window, cx| {
            let mut about = format!(
                "Estimated. Your {name}'s usage that went up while this PC was in use (within half an hour) counts as this PC, \
                 up to what its tokens can explain; the rest was another device, the website or the phone app."
            );
            if estimated || unsplit {
                let since = date_label(tracked_since);
                if estimated {
                    about += &format!(
                        "\n\nUsage from before Quota started watching ({since}) is split by the tokens this PC logged then, at the rate seen since."
                    );
                }
                if unsplit {
                    about += &format!(
                        "\n\n\"Not split yet\" is usage from before Quota started watching ({since}) or from a long gap between checks. \
                         It gets split once Quota has seen this PC at work."
                    );
                }
            }
            tip(about, t)(window, cx)
        })
        .child(
            heading(format!("This PC's share of the {name}"), t).child(
                text(12., format!("≈ {} of {} used", p(s.this_pc), p(s.used)))
                    .text_color(t.muted)
                    .font_features(tabular()),
            ),
        )
        .child(split_bar(&parts.iter().map(|(paint, _, v)| (*paint, *v)).collect::<Vec<_>>(), 0., t))
        .child(legends(
            parts.into_iter().enumerate().map(|(n, (paint, label, v))| legend(n, paint, label, p(v), None, t)),
        ))
}

/// One line for the closed section: "· Week 293M tokens · this PC 36%".
pub fn summary(u: &TokenUsage, with_name: bool) -> String {
    let name = match u.period {
        _ if !with_name => "",
        Period::Session => "Session ",
        Period::Week => "Week ",
    };
    let mut out = format!("· {name}{} tokens", tokens(u.total()));
    if let Some(share) = &u.share {
        out += &format!(" · this PC {}", pct(share.this_pc));
    }
    out
}

/// What a card shows until its first result: two grey gauges, shimmering.
pub fn skeleton(n: usize, t: &'static Theme) -> AnyElement {
    let block = |id: &'static str, h: f32, w: Option<f32>| {
        // A lit band as wide as the block: grey to lighter and back.
        let side = |from, to| {
            div().h_full().flex_1().bg(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(from, 0.),
                gpui::linear_color_stop(to, 1.),
            ))
        };
        let band = div().absolute().top_0().h_full().w_full().flex().child(side(t.track, t.surface_2)).child(side(t.surface_2, t.track));
        div()
            .relative()
            .overflow_hidden()
            .h(px(h))
            .rounded(px(if h < 10. { 3. } else { 5. }))
            .bg(t.track)
            .when_some(w, |el, w| el.w(relative(w)))
            .child(band.with_animation(
                (id, n),
                // Each step redraws the window, so not at every frame.
                gpui::Animation::new(Duration::from_millis(1200)).repeat_synced().with_max_fps(30.),
                // Crosses the block twice in each run, with a block's width between passes.
                |band, at| {
                    let x = (at * 4. + 1.5).rem_euclid(2.) - 1.;
                    band.left(relative(x))
                },
            ))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(block("line", 11., Some(0.4)))
        .child(block("big", 22., Some(0.5)))
        .child(block("bar", 6., None))
        .into_any_element()
}
