//! The taskbar widget's strip and the details card that opens above it, each in
//! a small transparent window of its own.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, point, px, size, svg, App, Bounds, Context, Div, Entity, Hsla, MouseButton, Pixels, SharedString,
    Stateful, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use usage_core::{Account, Meter, Snapshot};

use super::assets;
use super::controls::{avatar, callout, icon, nudge, para, text, Tone};
use super::elements::{mark, Spot};
use super::format::{ago, compact, left_pct, level, pick_meter, reset_label, tightest, until, Level};
use super::main_window::titles;
use super::meters;
use super::providers::provider;
use super::shell::Shell;
use super::theme::{shadow, tabular, ui_font, Theme, RADIUS_LG};
use crate::app::{AppHandle, Event};
use crate::widget::{self, WidgetItem, WidgetView};

const HIDE_DELAY: Duration = Duration::from_millis(250);
/// How often the open card checks where the pointer is.
#[cfg(windows)]
const WATCH_EVERY: Duration = Duration::from_millis(100);
/// Room around the card for its shadow.
const CARD_MARGIN: f32 = 10.;

// ---------------------------------------------------------------- the strip

/// The widget's own colours: they go with the taskbar, not with the app's theme.
struct Colors {
    text: Hsla,
    muted: Hsla,
    pill: Hsla,
    pill_hover: Hsla,
    track: Hsla,
    good: Hsla,
    warn: Hsla,
    danger: Hsla,
}

impl Colors {
    fn pick(light: bool) -> Self {
        let c = |color: u32| Hsla::from(gpui::rgb(color));
        if light {
            Colors {
                text: c(0x14161f),
                muted: c(0x14161f).alpha(0.6),
                pill: c(0).alpha(0.06),
                pill_hover: c(0).alpha(0.12),
                track: c(0).alpha(0.14),
                good: c(0x15803d),
                warn: c(0xb45309),
                danger: c(0xdc2626),
            }
        } else {
            Colors {
                text: c(0xf3f4f8),
                muted: c(0xf3f4f8).alpha(0.6),
                pill: c(0xffffff).alpha(0.08),
                pill_hover: c(0xffffff).alpha(0.16),
                track: c(0xffffff).alpha(0.16),
                good: c(0x4ade80),
                warn: c(0xfbbf24),
                danger: c(0xf87171),
            }
        }
    }

    fn level(&self, level: Level) -> Hsla {
        match level {
            Level::Good => self.good,
            Level::Warn => self.warn,
            Level::Danger => self.danger,
            Level::Neutral => self.text,
        }
    }
}

/// What one slot shows.
#[derive(Debug, PartialEq)]
struct Look {
    text: String,
    /// `None` = muted, nothing known yet.
    level: Option<Level>,
    about: String,
    /// The bar's fill, in percent.
    fill: Option<f64>,
    /// The weekly bar: how much of the week is left.
    week: Option<(f64, Level)>,
}

/// The weekly limit to show under a slot: the tightest "Weekly…" gauge. None when
/// the slot already shows a weekly gauge, or the account has no weekly limit.
fn weekly_meter<'a>(meters: &'a [Meter], shown: &Meter) -> Option<&'a Meter> {
    if shown.label.starts_with("Weekly") {
        return None;
    }
    tightest(meters.iter().filter(|m| m.label.starts_with("Weekly")))
}

fn look(item: &WidgetItem, snap: Option<&Snapshot>, weekly_bar: bool) -> Look {
    let usage = snap.and_then(|s| s.usage.as_ref());
    if let Some(error) = snap.and_then(|s| s.error.as_ref()).filter(|_| usage.is_none()) {
        let about = format!("{}: {error}", item.label);
        return Look { text: "!".into(), level: Some(Level::Danger), about, fill: None, week: None };
    }
    let Some((usage, m)) = usage.and_then(|u| Some((u, pick_meter(&u.meters, item.meter.as_deref())?))) else {
        let about = format!("{}: loading…", item.label);
        return Look { text: "…".into(), level: None, about, fill: None, week: None };
    };
    let text = compact(m);
    let mut about = format!("{} · {}: {text} left", item.label, m.label);
    if let Some(at) = m.resets_at {
        about += &format!(" · resets {} ({})", until(at), reset_label(at));
    }
    let week = weekly_meter(&usage.meters, m).filter(|_| weekly_bar).map(|w| {
        about += &format!(" · {}: {} left", w.label, compact(w));
        (left_pct(w).unwrap_or(0.).round(), level(w))
    });
    Look { text, level: Some(level(m)), about, fill: left_pct(m).map(f64::round), week }
}

pub struct StripView {
    app: AppHandle,
    view: Option<WidgetView>,
    snaps: HashMap<String, Snapshot>,
    light: bool,
    /// The size of what's drawn, whatever the window's size.
    content: Spot,
    /// Where the pointer went down, until it's a drag or a click.
    #[cfg(not(windows))]
    press: Option<gpui::Point<Pixels>>,
}

impl StripView {
    fn merge(&mut self, s: Snapshot) {
        if self.snaps.get(&s.account_id).is_none_or(|old| s.fetched_at >= old.fetched_at) {
            self.snaps.insert(s.account_id.clone(), s);
        }
    }

    fn slot(&self, n: usize, item: &WidgetItem, colors: &Colors, zero: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = self.view.as_ref();
        let (weekly, hover_card) = view.map_or((false, true), |v| (v.weekly_bar, v.hover_card));
        let look = look(item, self.snaps.get(&item.account_id), weekly);
        let color = look.level.map_or(colors.muted, |l| colors.level(l));
        let hover = colors.pill_hover;
        // Empty bars keep their space, so the widget never changes height.
        let bar = |fill: Option<f64>, color: Hsla| {
            let track = div().h(px(2.)).w_full().rounded(px(2.)).overflow_hidden();
            match fill {
                Some(fill) => track
                    .bg(colors.track)
                    .child(div().h_full().w(gpui::relative(fill as f32 / 100.)).bg(color)),
                None => track,
            }
        };
        let spot = Spot::default();
        let id = item.account_id.clone();
        let show = move |cx: &mut App, spot: &Spot| {
            let (id, left) = (id.clone(), f32::from(spot.get().left()));
            Shell::with(cx, move |shell, cx| shell.widget.hover(id, left, cx));
        };
        let mut edge = super::theme::halo(1., gpui::white().opacity(0.12));
        edge.inset = true;
        let p = provider(item.kind);
        div()
            .id(("slot", n))
            .aria_label(SharedString::from(look.about))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .pl(px(4.))
            .pr(px(8.))
            .rounded(px(7.))
            .bg(colors.pill)
            .hover(move |s| s.bg(hover))
            .child(mark(&spot))
            .child(
                div()
                    .size(px(20.))
                    .flex_none()
                    .rounded(px(5.))
                    .bg(gpui::rgb(p.color))
                    .shadow(vec![edge])
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(svg().path(assets::logo(item.kind)).size(px(13.)).text_color(gpui::white())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(if weekly { 2. } else { 3. }))
                    .child(
                        // Wide enough for "100%", so a changing value doesn't resize the window.
                        div()
                            .min_w(px(4.4 * zero))
                            .h(px(14.))
                            .top(nudge(13.5, 13.5))
                            .text_size(px(13.5))
                            .line_height(px(13.5))
                            .font_features(tabular())
                            .whitespace_nowrap()
                            .text_color(color)
                            .child(look.text),
                    )
                    .child(bar(look.fill, color))
                    .when(weekly, |el| {
                        el.child(bar(
                            look.week.map(|w| w.0),
                            look.week.map_or(colors.muted, |w| colors.level(w.1)),
                        ))
                    }),
            )
            .when(hover_card, |el| {
                let (show, spot) = (show.clone(), spot.clone());
                el.on_hover(move |inside, _, cx| {
                    if *inside {
                        show(cx, &spot);
                    }
                })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                // Opens the app, or the card if hovering doesn't.
                if hover_card { this.app.emit(Event::ShowMain) } else { show(cx, &spot) }
            }))
    }
}

impl Render for StripView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = Colors::pick(self.light);
        let font = ui_font(cx, 600.);
        let zero = gpui::TextRun { len: 1, font: font.clone(), color: colors.text, ..Default::default() };
        let zero = f32::from(window.text_system().shape_line("0".into(), px(13.5), &[zero], None).width);
        let items = self.view.as_ref().map(|v| v.items.as_slice()).unwrap_or_default();
        let strip = div()
            .id("strip")
            .size_full()
            .font(font)
            .text_size(px(13.))
            .line_height(px(13.))
            .text_color(colors.text)
            .on_hover(|inside, _, cx| {
                if !inside {
                    Shell::with(cx, |shell, cx| shell.widget.unhover(cx));
                }
            });
        #[cfg(not(windows))]
        let strip = strip
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| this.press = Some(event.position)),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, window, _| {
                let Some(press) = this.press.filter(|_| event.pressed_button == Some(MouseButton::Left)) else { return };
                let d = event.position - press;
                if f32::from(d.x).hypot(f32::from(d.y)) > 4. {
                    this.press = None;
                    this.app.emit(Event::WidgetDragged(None));
                    window.start_window_move();
                }
            }));
        strip.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .p(px(2.))
                .child(mark(&self.content))
                .when(items.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(7.))
                            .bg(colors.pill)
                            .text_color(colors.muted)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .child(if self.view.is_some() { "Quota: pick accounts in Settings" } else { "…" }),
                    )
                })
                .children(items.iter().enumerate().map(|(n, item)| self.slot(n, item, &colors, zero, cx))),
        )
    }
}

// ---------------------------------------------------------------- the card

pub struct CardView {
    app: AppHandle,
    account: Option<Account>,
    snapshot: Option<Snapshot>,
    theme: String,
    content: Spot,
}

impl CardView {
    fn load(&mut self, id: &str) {
        let cfg = self.app.state.config.lock().unwrap();
        self.account = cfg.accounts.iter().find(|a| a.id == id).cloned();
        self.theme.clone_from(&cfg.settings.theme);
        drop(cfg);
        self.snapshot = self.app.state.snapshots.lock().unwrap().get(id).cloned();
    }
}

impl Render for CardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::pick(&self.theme, window.appearance());
        let root = div().size_full().font(ui_font(cx, 400.)).text_size(px(13.5)).line_height(gpui::relative(1.45));
        let Some(a) = &self.account else { return root };
        let p = provider(a.kind);
        let usage = self.snapshot.as_ref().and_then(|s| s.usage.as_ref());

        let body = div().flex().flex_col().gap(px(12.)).px(px(14.)).pt(px(10.)).pb(px(12.));
        let body = match &self.snapshot {
            None => body.child(text(13.5, "Checking…").text_color(t.muted)),
            Some(Snapshot { usage: None, error: Some(error), .. }) => {
                body.child(callout(Tone::Danger, "alert", t).child(para(12.5, error.clone())))
            }
            Some(_) => body
                .children(usage.iter().flat_map(|u| &u.meters).enumerate().map(|(n, m)| meters::meter(n, m, t)))
                .children(usage.and_then(|u| u.resets.as_ref()).map(|r| meters::resets_inline(r, t)))
                .children(usage.filter(|u| !u.notes.is_empty()).map(|u| meters::notes(&u.notes, t))),
        };
        let updated = match &self.snapshot {
            Some(s) => format!("Updated {}", ago(s.fetched_at)),
            None => "Waiting…".into(),
        };
        let who = usage.and_then(|u| u.signed_in_as.clone());
        let plan = usage.and_then(|u| u.plan.clone());
        root.child(
            div().absolute().top_0().left_0().p(px(CARD_MARGIN)).child(mark(&self.content)).child(
                div()
                    .id("card")
                    .w(px(340.))
                    .bg(t.surface)
                    .text_color(t.text)
                    .border_1()
                    .border_color(t.border)
                    .rounded(px(RADIUS_LG))
                    .shadow(vec![shadow(6., 20., 0x00000047)])
                    .on_hover(|inside, _, cx| {
                        let inside = *inside;
                        Shell::with(cx, move |shell, cx| shell.widget.card_hover(inside, cx));
                    })
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.app.emit(Event::ShowMain)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(11.))
                            .px(px(14.))
                            .pt(px(14.))
                            .pb(px(2.))
                            .child(avatar(p))
                            .child(titles(&a.label, who, p.name, plan, t)),
                    )
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(14.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(t.border)
                            .text_color(t.muted)
                            .child(icon("clock", 14., t.muted))
                            .child(text(12., updated).flex_1())
                            .child(text(12., "Click to open")),
                    ),
            ),
        )
    }
}

// ---------------------------------------------------------------- their windows

struct Pane<V> {
    handle: WindowHandle<V>,
    #[cfg(windows)]
    hwnd: isize,
    /// The size it was opened at (Linux can't move a window that's already open).
    #[cfg(not(windows))]
    bounds: Bounds<Pixels>,
}

/// Opens, places and closes the strip and the card.
pub struct Widget {
    app: AppHandle,
    strip: Entity<StripView>,
    card: Entity<CardView>,
    strip_pane: Option<Pane<StripView>>,
    card_pane: Option<Pane<CardView>>,
    opening: bool,
    /// Bumped by each reload, so only the newest one counts.
    reloads: usize,
    reloading: bool,
    keeper: Option<Task<()>>,
    /// Hidden because a full-screen app is in front.
    #[cfg(windows)]
    fullscreen: bool,
    /// The account the card is for, and its slot's left edge inside the strip.
    target: Option<(String, f32)>,
    over_strip: bool,
    over_card: bool,
    hide: Option<Task<()>>,
    /// Closes the card once the pointer is really gone, even if "left" was never heard.
    #[cfg(windows)]
    watch: Option<Task<()>>,
}

fn options(bounds: Bounds<Pixels>, show: bool) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        show,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("quota-widget".into()),
        ..Default::default()
    }
}

/// The content's size in whole pixels, once it has been laid out.
fn measure<V: 'static + Render>(
    handle: WindowHandle<V>,
    content: &Spot,
    min: (f32, f32),
    max: (f32, f32),
    cx: &mut App,
) -> Option<((f32, f32), f32)> {
    let scale = handle
        .update(cx, |_, window, cx| {
            cx.notify();
            window.scale_factor()
        })
        .ok()?;
    // Hidden windows aren't drawn on their own.
    let any: gpui::AnyWindowHandle = handle.into();
    any.update(cx, |_, window, cx| window.draw(cx).clear(cx)).ok()?;
    let size = content.get().size;
    let fit = |v: Pixels, min: f32, max: f32| f32::from(v).clamp(min, max).ceil();
    Some(((fit(size.width, min.0, max.0), fit(size.height, min.1, max.1)), scale))
}

impl Widget {
    pub fn new(app: AppHandle, cx: &mut App) -> Self {
        let strip = cx.new(|_| StripView {
            app: app.clone(),
            view: None,
            snaps: HashMap::new(),
            light: false,
            content: Spot::default(),
            #[cfg(not(windows))]
            press: None,
        });
        let card = cx.new(|_| CardView {
            app: app.clone(),
            account: None,
            snapshot: None,
            theme: "system".into(),
            content: Spot::default(),
        });
        Widget {
            app,
            strip,
            card,
            strip_pane: None,
            card_pane: None,
            opening: false,
            reloads: 0,
            reloading: false,
            keeper: None,
            #[cfg(windows)]
            fullscreen: false,
            target: None,
            over_strip: false,
            over_card: false,
            hide: None,
            #[cfg(windows)]
            watch: None,
        }
    }

    /// Opens or closes the strip to match Settings, or reloads it.
    pub fn sync(&mut self, on: bool, cx: &mut App) {
        if on {
            self.reload(cx);
        } else {
            self.close(cx);
        }
    }

    fn close(&mut self, cx: &mut App) {
        self.reloads += 1;
        self.reloading = false;
        self.strip.update(cx, |strip, _| {
            strip.view = None;
            strip.snaps.clear();
        });
        self.keeper = None;
        self.hide_card(cx);
        if let Some(pane) = self.card_pane.take() {
            let _ = pane.handle.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(pane) = self.strip_pane.take() {
            let _ = pane.handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// Asks the backend what to show (it looks up the active profiles), then shows it.
    pub fn reload(&mut self, cx: &mut App) {
        if !self.enabled() {
            return;
        }
        self.reloads += 1;
        self.reloading = true;
        let reload = self.reloads;
        let app = self.app.clone();
        let load = self.app.spawn_blocking(move || (widget::widget_state(app), widget::light_taskbar()));
        cx.spawn(async move |cx| {
            let loaded = load.await;
            cx.update(|cx| {
                Shell::now(cx, |shell, cx| {
                    let this = &mut shell.widget;
                    if this.reloads != reload {
                        return;
                    }
                    this.reloading = false;
                    let Ok((mut view, light)) = loaded else { return };
                    this.strip.update(cx, |strip, cx| {
                        strip.light = light;
                        strip.snaps.retain(|id, _| view.items.iter().any(|item| item.account_id == *id));
                        for snapshot in std::mem::take(&mut view.snapshots) {
                            strip.merge(snapshot);
                        }
                        strip.view = Some(view);
                        cx.notify();
                    });
                    if this.enabled() {
                        this.place(cx);
                    }
                });
            });
        })
        .detach();
    }

    fn enabled(&self) -> bool {
        self.app.state.config.lock().unwrap().settings.widget.enabled
    }

    pub fn on_snapshot(&mut self, s: &Snapshot, cx: &mut App) {
        let shown = self.strip.read(cx).view.as_ref().is_some_and(|v| v.items.iter().any(|i| i.account_id == s.account_id));
        // During reload the next slots are unknown. Keep incoming snapshots
        // until the load finishes so its older results cannot replace them.
        if shown || self.reloading {
            self.strip.update(cx, |strip, _| strip.merge(s.clone()));
        }
        if shown && self.strip_pane.is_some() {
            // place() invalidates and draws the strip to measure its contents.
            self.place(cx);
        }
        if self.target.as_ref().is_some_and(|(id, _)| *id == s.account_id) {
            self.show_card(cx);
        }
    }

    pub fn on_settings(&mut self, cx: &mut App) {
        if let Some((id, _)) = &self.target {
            let id = id.clone();
            self.card.update(cx, |card, cx| {
                card.load(&id);
                cx.notify();
            });
        }
    }

    /// The strip started (`None`) or finished being dragged.
    pub fn dragged(&mut self, to: Option<(i32, i32)>, cx: &mut App) {
        self.over_strip = false;
        self.hide_card(cx);
        if to.is_some() {
            let _ = widget::save_position(&self.app, to);
            // It may now be on a screen with another scale.
            self.place(cx);
        }
    }

    // ------------------------------------------------------------ the card comes and goes

    pub fn hover(&mut self, id: String, left: f32, cx: &mut App) {
        if self.strip_pane.is_none() {
            return;
        }
        self.over_strip = true;
        self.hide = None;
        self.target = Some((id, left));
        self.show_card(cx);
    }

    pub fn unhover(&mut self, cx: &mut App) {
        self.over_strip = false;
        self.schedule_hide(cx);
    }

    /// The pointer entered or left the card itself, so it can be read without vanishing.
    pub fn card_hover(&mut self, inside: bool, cx: &mut App) {
        self.over_card = inside;
        if inside {
            self.hide = None;
        } else {
            self.schedule_hide(cx);
        }
    }

    fn schedule_hide(&mut self, cx: &mut App) {
        self.hide = Some(cx.spawn(async move |cx| {
            cx.background_executor().timer(HIDE_DELAY).await;
            cx.update(|cx| {
                Shell::now(cx, |shell, cx| {
                    if !shell.widget.over_strip && !shell.widget.over_card {
                        shell.widget.hide_card(cx);
                    }
                });
            });
        }));
    }
}

/// Runs native window calls once nothing is being updated: they send messages
/// straight back to the window, which must be free to handle them.
#[cfg(windows)]
fn native(cx: &App, work: impl FnOnce() + 'static) {
    cx.spawn(async move |_: &mut gpui::AsyncApp| work()).detach();
}

#[cfg(windows)]
impl Widget {
    /// Opens a hidden window with the right style.
    async fn open<V: 'static + Render>(
        view: Entity<V>,
        bounds: (f32, f32),
        cx: &mut gpui::AsyncApp,
    ) -> Option<Pane<V>> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(bounds.0), px(bounds.1)));
        let opened = cx.update(|cx| cx.open_window(options(bounds, false), move |_, _| view)).await;
        let handle = opened.inspect_err(|e| eprintln!("could not create the taskbar widget: {e}")).ok()?;
        let hwnd = handle.update(cx, |_, window, _| match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        });
        let hwnd = hwnd.ok()??;
        widget::win::make_tool_window(hwnd as _);
        Some(Pane { handle, hwnd })
    }

    fn open_panes(&mut self, cx: &mut App) {
        if std::mem::replace(&mut self.opening, true) {
            return;
        }
        let (strip, card, app) = (self.strip.clone(), self.card.clone(), self.app.clone());
        cx.spawn(async move |cx| {
            let strip = Self::open(strip, (150., 32.), cx).await;
            let card = Self::open(card, (360., 200.), cx).await;
            if let Some(pane) = &strip {
                widget::win::make_draggable(pane.hwnd as _, app.clone());
                widget::win::spawn_zorder_guard(pane.hwnd as _);
            }
            cx.update(|cx| {
                Shell::now(cx, |shell, cx| {
                    let this = &mut shell.widget;
                    this.opening = false;
                    this.keeper = strip.as_ref().map(|pane| {
                        let hwnd = pane.hwnd;
                        cx.spawn(async move |cx| keep(app, hwnd, cx).await)
                    });
                    (this.strip_pane, this.card_pane) = (strip, card);
                    if !this.enabled() {
                        this.close(cx); // turned off again meanwhile
                    } else if this.strip_pane.is_some() {
                        this.place(cx);
                    }
                });
            });
        })
        .detach();
    }

    /// Sizes the strip to its content and puts it where it belongs.
    pub fn place(&mut self, cx: &mut App) {
        let Some(pane) = &self.strip_pane else { return self.open_panes(cx) };
        if self.fullscreen {
            return;
        }
        let content = self.strip.read(cx).content.clone();
        let Some((size, scale)) = measure(pane.handle, &content, (24., 20.), (480., 72.), cx) else { return };
        let size = ((size.0 * scale).round() as i32, (size.1 * scale).round() as i32);
        let (hwnd, app) = (pane.hwnd, self.app.clone());
        native(cx, move || {
            let (x, y) = widget::position(&app, size);
            let wanted = (x, y, x + size.0, y + size.1);
            if widget::win::rect_of(hwnd as _) != Some(wanted) || !widget::win::visible(hwnd as _) {
                widget::win::set_bounds(hwnd as _, (x, y), size, true);
            }
        });
    }

    /// Shows the card for the hovered slot, or updates the one that's open.
    fn show_card(&mut self, cx: &mut App) {
        let (Some((id, left)), Some(strip), Some(card)) = (&self.target, &self.strip_pane, &self.card_pane) else {
            return;
        };
        let (id, left) = (id.clone(), *left);
        let found = self.card.update(cx, |card, _| {
            card.load(&id);
            card.account.is_some()
        });
        if !found {
            return self.hide_card(cx);
        }
        let content = self.card.read(cx).content.clone();
        let Some((size, scale)) = measure(card.handle, &content, (200., 60.), (420., 640.), cx) else { return };
        let size = ((size.0 * scale).round() as i32, (size.1 * scale).round() as i32);
        let hovered = self.over_strip || self.over_card;
        let (strip, card) = (strip.hwnd, card.hwnd);
        self.watch_card(strip, card, cx);
        native(cx, move || {
            // A refresh redraws the card too; it must only appear if the pointer is
            // really there (a missed "pointer left" would otherwise pop it up on
            // every update).
            if !hovered || !widget::win::pointer_over(&[strip as _, card as _]) {
                return widget::win::hide(card as _);
            }
            let Some(at) = widget::win::rect_of(strip as _) else { return };
            let screen = widget::win::monitor_of(strip as _);
            let position = widget::card_position(at, at.0 + (left * scale) as i32, size, screen);
            widget::win::set_bounds(card as _, position, size, true);
        });
    }

    /// Neither window takes focus, so a click elsewhere never reaches them, and
    /// Windows can drop "pointer left" (after a press, or a quick exit). Then the
    /// card would stay up for good. While it's open, also look at where the
    /// pointer really is, and close it once it has been off both windows.
    fn watch_card(&mut self, strip: isize, card: isize, cx: &mut App) {
        if self.watch.is_some() {
            return;
        }
        self.watch = Some(cx.spawn(async move |cx| {
            let mut away = Duration::ZERO;
            loop {
                cx.background_executor().timer(WATCH_EVERY).await;
                if widget::win::pointer_over(&[strip as _, card as _]) {
                    away = Duration::ZERO;
                    continue;
                }
                away += WATCH_EVERY;
                if away > HIDE_DELAY {
                    cx.update(|cx| {
                        Shell::now(cx, |shell, cx| {
                            shell.widget.over_strip = false;
                            shell.widget.hide_card(cx);
                        });
                    });
                    return;
                }
            }
        }));
    }

    pub fn hide_card(&mut self, cx: &mut App) {
        self.over_card = false;
        self.hide = None;
        self.watch = None;
        self.target = None;
        if let Some(card) = &self.card_pane {
            let hwnd = card.hwnd;
            native(cx, move || widget::win::hide(hwnd as _));
        }
    }
}

/// Keeps the widget above the taskbar, re-docks it when the taskbar changes, and
/// hides it while a full-screen app (game, video, presentation) is in front.
#[cfg(windows)]
async fn keep(app: AppHandle, hwnd: isize, cx: &mut gpui::AsyncApp) {
    use widget::win;
    let mut pacer = widget::ScanPacer::default();
    let mut hidden = false;
    let mut tick = 0u32;
    loop {
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        tick = tick.wrapping_add(1);
        let fullscreen = win::fullscreen_app_active(hwnd as _);
        if fullscreen != hidden {
            hidden = fullscreen;
            if hidden {
                win::hide(hwnd as _);
            }
            cx.update(|cx| {
                Shell::now(cx, |shell, cx| {
                    shell.widget.fullscreen = fullscreen;
                    if fullscreen { shell.widget.hide_card(cx) } else { shell.widget.place(cx) }
                });
            });
        }
        if hidden {
            continue;
        }
        win::raise(hwnd as _);
        // Re-dock when the taskbar moves or resizes, the tray grows, or apps open
        // and close (the buttons are read on a worker thread). Dragged elsewhere,
        // the widget has no need to know; what changed is looked at once it's back.
        let bar = win::taskbar().map(|t| t.tray.unwrap_or(t.bar));
        if widget::docked(&app) && pacer.due(bar, win::take_windows_changed()) {
            let scan = app.clone();
            let scanned = app.spawn_blocking(move || widget::rescan_layout(&scan));
            if scanned.await.unwrap_or(false) && widget::docked(&app) {
                pacer.moved();
                cx.update(|cx| Shell::now(cx, |shell, cx| shell.widget.place(cx)));
            }
        }
        if tick.is_multiple_of(10) {
            let light = win::light_taskbar();
            cx.update(|cx| Shell::now(cx, |shell, cx| {
                if shell.widget.strip.read(cx).light != light {
                    shell.widget.strip.update(cx, |strip, cx| {
                        strip.light = light;
                        cx.notify();
                    });
                }
            }));
        }
    }
}

/// On Linux a window can't be moved once it's open, so it's opened again when
/// its size or place changes.
#[cfg(not(windows))]
impl Widget {
    fn open<V: 'static + Render>(
        view: Entity<V>,
        bounds: Bounds<Pixels>,
        cx: &mut App,
        done: impl FnOnce(&mut Widget, Pane<V>, &mut App) + 'static,
    ) {
        let opening = cx.open_window(options(bounds, true), move |_, _| view);
        cx.spawn(async move |cx| match opening.await {
            Ok(handle) => {
                cx.update(|cx| Shell::now(cx, |shell, cx| done(&mut shell.widget, Pane { handle, bounds }, cx)));
            }
            Err(e) => eprintln!("could not create the taskbar widget: {e}"),
        })
        .detach();
    }

    fn strip_bounds(&self, (w, h): (f32, f32), cx: &App) -> Bounds<Pixels> {
        let rect = |b: Bounds<Pixels>| {
            let i = |v: Pixels| f32::from(v) as i32;
            (i(b.left()), i(b.top()), i(b.right()), i(b.bottom()))
        };
        let visible = |(x, y): &(i32, i32)| {
            cx.displays().iter().any(|d| {
                let (l, t, r, b) = rect(d.bounds());
                *x >= l && *y >= t && *x < r - 8 && *y < b - 8
            })
        };
        let (x, y) = widget::saved_position(&self.app).filter(visible).unwrap_or_else(|| {
            let screen = cx.primary_display().map(|d| rect(d.bounds()));
            screen.map_or((100, 100), |screen| widget::fallback_position(screen, (w as i32, h as i32)))
        });
        Bounds::new(point(px(x as f32), px(y as f32)), size(px(w), px(h)))
    }

    /// Sizes the strip to its content and puts it where it belongs.
    pub fn place(&mut self, cx: &mut App) {
        if self.opening {
            return;
        }
        let mut wanted = self.strip_bounds((150., 32.), cx);
        if let Some(pane) = &self.strip_pane {
            let content = self.strip.read(cx).content.clone();
            let Some((size, _)) = measure(pane.handle, &content, (24., 20.), (480., 72.), cx) else { return };
            wanted = self.strip_bounds(size, cx);
            if wanted == pane.bounds {
                return;
            }
        }
        self.opening = true;
        Self::open(self.strip.clone(), wanted, cx, |this, pane, cx| {
            this.opening = false;
            let follow = pane.handle.update(cx, |_, window, cx| {
                let opened = window.bounds().origin;
                let app = this.app.clone();
                cx.observe_window_bounds(window, move |_, window, _| {
                    // Only the desktop moves this window, when it's dragged.
                    let at = window.bounds().origin;
                    if at != opened {
                        let _ = widget::save_position(&app, Some((f32::from(at.x) as i32, f32::from(at.y) as i32)));
                    }
                })
                .detach();
            });
            let _ = follow;
            if let Some(old) = this.strip_pane.replace(pane) {
                let _ = old.handle.update(cx, |_, window, _| window.remove_window());
            }
            if this.enabled() { this.place(cx) } else { this.close(cx) }
        });
    }

    /// Shows the card for the hovered slot, or updates the one that's open.
    fn show_card(&mut self, cx: &mut App) {
        let (Some((id, left)), Some(strip)) = (self.target.clone(), &self.strip_pane) else { return };
        let found = self.card.update(cx, |card, _| {
            card.load(&id);
            card.account.is_some()
        });
        if !found || !(self.over_strip || self.over_card) {
            return self.hide_card(cx);
        }
        let rect = |b: Bounds<Pixels>| {
            let i = |v: Pixels| f32::from(v) as i32;
            (i(b.left()), i(b.top()), i(b.right()), i(b.bottom()))
        };
        let Ok(strip) = strip.handle.update(cx, |_, window, _| rect(window.bounds())) else { return };
        let content = self.card.read(cx).content.clone();
        let size_now = self
            .card_pane
            .as_ref()
            .and_then(|pane| measure(pane.handle, &content, (200., 60.), (420., 640.), cx))
            .map_or((360., 320.), |(size, _)| size);
        let screens: Vec<_> = cx.displays().iter().map(|d| rect(d.bounds())).collect();
        let screen = screens.into_iter().find(|s| strip.0 >= s.0 && strip.0 < s.2 && strip.1 >= s.1 && strip.1 < s.3);
        let (x, y) =
            widget::card_position(strip, strip.0 + left as i32, (size_now.0 as i32, size_now.1 as i32), screen);
        let wanted = Bounds::new(point(px(x as f32), px(y as f32)), size(px(size_now.0), px(size_now.1)));
        if self.card_pane.as_ref().is_some_and(|pane| pane.bounds == wanted) {
            return;
        }
        Self::open(self.card.clone(), wanted, cx, |this, pane, cx| {
            if let Some(old) = this.card_pane.replace(pane) {
                let _ = old.handle.update(cx, |_, window, _| window.remove_window());
            }
            // Now that it has been laid out, its real size is known.
            this.show_card(cx);
        });
    }

    pub fn hide_card(&mut self, cx: &mut App) {
        self.over_card = false;
        self.hide = None;
        self.target = None;
        if let Some(pane) = self.card_pane.take() {
            let _ = pane.handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use usage_core::{ProviderKind, Usage};

    use super::*;

    fn snapshot(meters: Vec<Meter>) -> Snapshot {
        let usage = Usage { meters, ..Default::default() };
        Snapshot { account_id: "a".into(), fetched_at: Utc::now(), usage: Some(usage), error: None }
    }

    #[test]
    fn slots_show_the_chosen_gauge_and_the_week() {
        let item =
            WidgetItem { account_id: "a".into(), kind: ProviderKind::ClaudePlan, label: "Claude".into(), meter: None };
        assert_eq!(look(&item, None, true).text, "…");

        let failed = Snapshot { account_id: "a".into(), fetched_at: Utc::now(), usage: None, error: Some("No".into()) };
        assert_eq!(look(&item, Some(&failed), true).text, "!");

        let snap = snapshot(vec![
            Meter::percent("Session", 90., None),
            Meter::percent("Weekly", 30., None),
            Meter::percent("Weekly (Opus)", 65., None),
        ]);
        let shown = look(&item, Some(&snap), true);
        assert_eq!((shown.text.as_str(), shown.level, shown.fill), ("10%", Some(Level::Danger), Some(10.)));
        assert_eq!(shown.week, Some((35., Level::Warn)));
        assert_eq!(look(&item, Some(&snap), false).week, None);

        // A slot that shows a weekly gauge doesn't repeat it.
        let weekly = WidgetItem { meter: Some("Weekly".into()), ..item };
        assert_eq!(look(&weekly, Some(&snap), true).week, None);
    }
}
