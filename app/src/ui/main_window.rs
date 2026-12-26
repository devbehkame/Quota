//! The main window: a card per account, with its gauges and actions.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui::prelude::*;
use gpui::{
    anchored, canvas, div, img, point, px, relative, Anchor, Animation, AnimationExt, AnyElement, App, Context, CursorStyle, Div,
    FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Radians, ScrollHandle, SharedString, Size, Stateful, Task, Transformation, Window,
};
use serde::{Deserialize, Serialize};
use usage_core::{Account, LimitResets, Period, ProviderKind, Snapshot, TokenUsage};

use super::controls::{
    avatar, baseline, button, callout, caption, empty_pill, icon, icon_button, icon_button_with, link, para, pill, small, spinner, text, tinted, tip, weight,
    Look, Place, Tone, LINE,
};
use super::dialogs::Dialog;
use super::elements::{ease, ease_out, mark, progress, sliding, spaced, Slides, Spot};
use super::format::ago;
use super::meters;
use super::providers::{provider, Provider};
use super::theme::{halo, tabular, ui_font, Theme, RADIUS, RADIUS_LG, RADIUS_SM};
use super::usage::UsagePage;
use crate::app::AppHandle;
use crate::commands::{self, AccountInput, AccountView, AppView};
use crate::config::Settings;
use crate::updater::UpdateStatus;

/// Where API keys are kept, for messages.
pub const KEY_STORE: &str = if cfg!(windows) { "Windows Credential Manager" } else { "your system keyring" };

const POP: Duration = Duration::from_millis(120);
const PANEL: Duration = Duration::from_millis(220);
const RISE: Duration = Duration::from_millis(220);
const DROP: Duration = Duration::from_millis(150);
const TOAST_OUT: Duration = Duration::from_millis(250);

pub fn cli_name(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::ClaudePlan => Some("Claude Code"),
        ProviderKind::CodexPlan => Some("Codex"),
        _ => None,
    }
}

pub type Action = Rc<dyn Fn(&mut MainView, &mut Window, &mut Context<MainView>)>;

pub struct Item {
    pub label: SharedString,
    pub danger: bool,
    pub selected: bool,
    pub action: Action,
}

/// An open menu, or the list of a dropdown.
pub struct Popup {
    /// The control it belongs to.
    pub id: SharedString,
    pub spot: Spot,
    pub list: bool,
    pub items: Vec<Item>,
    /// The item the keyboard is on; only shown once the keyboard is used.
    active: usize,
    keyboard: bool,
    focus: FocusHandle,
    back: Option<FocusHandle>,
    scroll: ScrollHandle,
}

struct Toast {
    id: usize,
    message: SharedString,
    error: bool,
    leaving: bool,
}

/// A card being moved by the pointer.
struct Drag {
    id: String,
    start: Point<Pixels>,
    /// Where in the card it was picked up.
    grab: Point<Pixels>,
    pointer: Point<Pixels>,
    size: Size<Pixels>,
    /// It moved far enough to be a drag and not a click.
    moving: bool,
    /// It was let go and is gliding into place.
    dropped: Option<Instant>,
}

/// The scrollbar thumb being dragged.
struct ScrollDrag {
    handle: ScrollHandle,
    pointer: Pixels,
    offset: Pixels,
    /// Content pixels per thumb pixel.
    ratio: f32,
}

/// "On this PC" on each card: which tab is picked and whether it's open.
/// Remembered across restarts.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Panels {
    tabs: HashMap<String, Period>,
    open: HashSet<String>,
}

#[derive(Clone, Copy)]
enum PanelMove {
    Toggle,
    /// The tab changed: the panel's old height, and how many tabs over (and to
    /// which side) the new one is.
    Swap { from: f32, side: f32 },
}

pub struct MainView {
    pub(super) app: AppHandle,
    pub(super) focus: FocusHandle,
    pub(super) state: Option<AppView>,
    loading: bool,
    pending_settings: Option<Settings>,
    pub(super) snaps: HashMap<String, Snapshot>,
    busy: HashSet<String>,
    switching: Option<String>,
    opening: HashSet<String>,
    /// Cards that have been on screen, and when the newest ones appeared.
    shown: HashSet<String>,
    entering: HashMap<String, Instant>,
    pub(super) popup: Option<Popup>,
    tip: Option<(LimitResets, Spot)>,
    toasts: Vec<Toast>,
    next_toast: usize,
    pub(super) dialog: Option<Dialog>,
    drag: Option<Drag>,
    slides: Rc<RefCell<Slides>>,
    panels: Panels,
    panel_moves: HashMap<String, (PanelMove, Instant)>,
    spots: RefCell<HashMap<SharedString, Spot>>,
    /// The usage page, when it's shown instead of the cards.
    pub(super) usage: Option<UsagePage>,
    pub(super) page_scroll: ScrollHandle,
    pub(super) dialog_scroll: ScrollHandle,
    scroll_drag: Option<ScrollDrag>,
    pub(super) update: UpdateStatus,
    /// The switch flipped last, so only it slides.
    pub(super) flipped: Option<(SharedString, Instant)>,
    clock: Option<Task<()>>,
}

fn panels_path(app: &AppHandle) -> PathBuf {
    app.state.config_path.with_file_name("panels.json")
}

impl MainView {
    pub fn new(app: AppHandle, cx: &mut Context<Self>) -> Self {
        MainView {
            focus: cx.focus_handle(),
            state: None,
            loading: false,
            pending_settings: None,
            snaps: HashMap::new(),
            busy: HashSet::new(),
            switching: None,
            opening: HashSet::new(),
            shown: HashSet::new(),
            entering: HashMap::new(),
            popup: None,
            tip: None,
            toasts: Vec::new(),
            next_toast: 0,
            dialog: None,
            drag: None,
            slides: Default::default(),
            panels: Panels::default(),
            panel_moves: HashMap::new(),
            spots: Default::default(),
            usage: None,
            page_scroll: ScrollHandle::new(),
            dialog_scroll: ScrollHandle::new(),
            scroll_drag: None,
            update: crate::updater::current(&app),
            flipped: None,
            clock: None,
            app,
        }
    }

    // ------------------------------------------------------------ news from the backend

    /// Start the first load alongside window creation. A tray-only launch never
    /// needs the profile checks, tool detection or saved panel preferences.
    pub fn load_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.state.is_some() || self.loading {
            return;
        }
        self.loading = true;
        let app = self.app.clone();
        let load = self.app.spawn_blocking(move || {
            let panels = std::fs::read(panels_path(&app)).ok().and_then(|p| serde_json::from_slice::<Panels>(&p).ok());
            (commands::get_state(app), panels.unwrap_or_default())
        });
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                let Ok((mut state, panels)) = loaded else {
                    this.pending_settings = None;
                    return;
                };
                for snapshot in std::mem::take(&mut state.snapshots) {
                    this.merge(snapshot);
                }
                // The tray can change settings during detection.
                if let Some(settings) = this.pending_settings.take() {
                    state.settings = settings;
                }
                this.panels = panels;
                this.state = Some(state);
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps whichever snapshot is newer.
    fn merge(&mut self, s: Snapshot) {
        if self.snaps.get(&s.account_id).is_none_or(|old| s.fetched_at >= old.fetched_at) {
            self.snaps.insert(s.account_id.clone(), s);
        }
    }

    pub fn on_snapshot(&mut self, s: Snapshot, cx: &mut Context<Self>) {
        let id = s.account_id.clone();
        self.merge(s);
        self.usage_changed(&id, cx);
        cx.notify();
    }

    pub fn on_busy(&mut self, id: String, busy: bool, cx: &mut Context<Self>) {
        let changed = if busy { self.busy.insert(id) } else { self.busy.remove(&id) };
        if changed && self.usage.is_none() {
            cx.notify();
        }
    }

    pub fn on_update(&mut self, status: UpdateStatus, cx: &mut Context<Self>) {
        self.update = status;
        cx.notify();
    }

    pub fn on_settings(&mut self, settings: Settings, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.state {
            state.settings = settings;
            cx.notify();
        } else if self.loading {
            self.pending_settings = Some(settings);
        }
    }

    /// The window is open (again).
    pub fn on_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Update countdowns only while the window exists. The entity outlives it.
        self.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Opens the screen named by `QUOTA_SHOW`, for working on it.
    #[cfg(debug_assertions)]
    pub fn demo_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(show) = std::env::var("QUOTA_SHOW") else { return };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let _ = this.update_in(cx, |this, window, cx| match show.split_once(':') {
                None if show == "settings" => this.open_settings(window, cx),
                None if show == "picker" => this.open_picker(window, cx),
                Some(("add", kind)) => {
                    if let Some(p) = super::providers::PROVIDERS.iter().find(|p| p.name == kind) {
                        this.open_add(p.kind, window, cx);
                    }
                }
                Some(("edit", id)) => this.open_edit(id, window, cx),
                Some(("usage", id)) => this.open_usage(Some(id), window, cx),
                _ => {}
            });
        })
        .detach();
    }

    /// The window closed: anything that was open over the cards is gone with it.
    pub fn on_closed(&mut self) {
        self.clock = None;
        self.popup = None;
        self.tip = None;
        self.dialog = None;
        self.usage = None;
        self.drag = None;
        self.scroll_drag = None;
        self.toasts.clear();
    }

    // ------------------------------------------------------------ actions

    /// Runs backend work and hands its result back to this view.
    pub(super) fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let result = app.call(work).await;
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_one(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.busy.insert(id.into()) {
            return;
        }
        let id = id.to_string();
        self.run(commands::refresh_account(self.app.clone(), id.clone()), cx, move |this, result, _| {
            let snapshot = result.unwrap_or_else(|error| Snapshot {
                account_id: id.clone(),
                fetched_at: Utc::now(),
                usage: None,
                error: Some(error),
            });
            this.snaps.insert(id.clone(), snapshot);
            this.busy.remove(&id);
        });
        cx.notify();
    }

    fn refresh_all(&self) {
        self.app.spawn(commands::refresh_all(self.app.clone()));
    }

    fn save_order(&self, cx: &mut Context<Self>) {
        let Some(state) = &self.state else { return };
        let ids = state.accounts.iter().map(|a| a.account.id.clone()).collect();
        let app = self.app.clone();
        self.run(async move { commands::reorder_accounts(app, ids) }, cx, |this, result, cx| {
            if let Err(e) = result {
                this.toast(e, true, cx);
            }
        });
    }

    fn move_account(&mut self, id: &str, delta: isize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.state else { return };
        let Some(i) = state.accounts.iter().position(|a| a.account.id == id) else { return };
        let Some(j) = i.checked_add_signed(delta).filter(|j| *j < state.accounts.len()) else { return };
        state.accounts.swap(i, j);
        self.save_order(cx);
        cx.notify();
    }

    fn open_codex(&mut self, a: &Account, switched: bool, cx: &mut Context<Self>) {
        if !self.opening.insert(a.id.clone()) {
            return;
        }
        let a = a.clone();
        self.run(commands::open_codex_vscode(self.app.clone(), a.id.clone()), cx, move |this, result, cx| {
            this.opening.remove(&a.id);
            match result {
                Ok(()) => this.toast(format!("Opening a separate VS Code window for {}.", a.label), false, cx),
                Err(e) if switched => this.toast(format!("{} selected for the CLI. {e}", a.label), true, cx),
                Err(e) => this.toast(e, true, cx),
            }
        });
        cx.notify();
    }

    fn switch_profile(&mut self, a: &Account, cx: &mut Context<Self>) {
        if self.state.is_none() || self.switching.is_some() {
            return;
        }
        self.switching = Some(a.id.clone());
        let a = a.clone();
        self.run(commands::switch_profile(self.app.clone(), a.id.clone()), cx, move |this, result, cx| {
            this.switching = None;
            let commands::Switched { accounts: updated, warning } = match result {
                Ok(switched) => switched,
                Err(e) => return this.toast(e, true, cx),
            };
            let Some(state) = &mut this.state else { return };
            for account in &mut state.accounts {
                if let Some(new) = updated.iter().find(|u| u.account.id == account.account.id) {
                    *account = new.clone();
                }
            }
            let cli = cli_name(a.kind).unwrap_or_default();
            let warned = warning.is_some();
            if let Some(warning) = warning {
                this.toast(format!("{} selected. {warning}", a.label), true, cx);
            }
            let Some(settings) = this.state.as_ref().map(|s| &s.settings) else { return };
            if cfg!(windows) && a.kind == ProviderKind::CodexPlan && settings.open_codex_vscode {
                this.open_codex(&a, true, cx);
            } else if !warned {
                let message = if !cfg!(windows) {
                    format!("{} selected. Launch {cli} with the Quota shell function.", a.label)
                } else if a.kind == ProviderKind::ClaudePlan && settings.sync_claude_vscode {
                    format!("{} selected. Start a new Claude chat in VS Code, or Claude in a new terminal.", a.label)
                } else {
                    format!("{} selected. Close open terminals, then start {cli} in a new one.", a.label)
                };
                this.toast(message, false, cx);
            }
            this.refresh_one(&a.id, cx);
        });
        cx.notify();
    }

    fn ask_remove(&mut self, a: &AccountView, window: &mut Window, cx: &mut Context<Self>) {
        let message = if cli_name(a.account.kind).is_some() && !a.has_secret {
            let active = if a.profile_active { " The CLI will keep using this profile." } else { "" };
            format!("This removes the card. Your profile folder and sign-in will stay on disk.{active}")
        } else {
            format!("Its saved key will be deleted from {KEY_STORE}.")
        };
        let (id, label) = (a.account.id.clone(), a.account.label.clone());
        let confirm: Action = Rc::new(move |this, _, cx| {
            let (id, label) = (id.clone(), label.clone());
            this.run(commands::remove_account(this.app.clone(), id.clone()), cx, move |this, result, cx| {
                if let Err(e) = result {
                    return this.toast(e, true, cx);
                }
                if let Some(state) = &mut this.state {
                    state.accounts.retain(|a| a.account.id != id);
                }
                this.snaps.remove(&id);
                this.toast(format!("Removed {label}"), false, cx);
            });
        });
        let title = format!("Remove “{}”?", a.account.label).into();
        self.open_dialog(Dialog::Confirm { title, message: message.into(), button: "Remove".into(), confirm }, window, cx);
    }

    fn quick_add(&mut self, kind: ProviderKind, label: &'static str, cx: &mut Context<Self>) {
        let Some(state) = &self.state else { return };
        let data_path = state.detected_folders.get(&kind).cloned();
        let app = self.app.clone();
        let input = AccountInput { kind, label: label.into(), monthly_budget: None, data_path, secret: None };
        self.run(async move { commands::add_account(app, input) }, cx, |this, result, cx| match result {
            Ok(account) => {
                let id = account.account.id.clone();
                if let Some(state) = &mut this.state {
                    state.accounts.push(account);
                }
                this.refresh_one(&id, cx);
            }
            Err(e) => this.toast(e, true, cx),
        });
    }

    pub(super) fn open_url(&self, url: &str, cx: &mut App) {
        cx.open_url(url);
    }

    pub(super) fn toast(&mut self, message: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let id = self.next_toast;
        self.next_toast += 1;
        let message = message.into();
        let long = message.len() > 50;
        self.toasts.push(Toast { id, message, error, leaving: false });
        let stay = Duration::from_millis(if error || long { 6000 } else { 2800 });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(stay).await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.iter_mut().filter(|t| t.id == id).for_each(|t| t.leaving = true);
                cx.notify();
            });
            cx.background_executor().timer(TOAST_OUT).await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ------------------------------------------------------------ menus

    /// Where a control was last drawn.
    pub(super) fn spot(&self, id: &SharedString) -> Spot {
        self.spots.borrow_mut().entry(id.clone()).or_default().clone()
    }

    pub(super) fn open_popup(
        &mut self,
        id: SharedString,
        list: bool,
        items: Vec<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = items.iter().position(|i| i.selected).unwrap_or(0);
        let focus = cx.focus_handle();
        // A list opened over another one goes back to the same place.
        let back = self.popup.take().map_or_else(|| window.focused(cx), |p| p.back);
        window.focus(&focus, cx);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(active);
        self.popup = Some(Popup {
            spot: self.spot(&id),
            id,
            list,
            items,
            active,
            keyboard: window.last_input_was_keyboard(),
            focus,
            back,
            scroll,
        });
        self.tip = None;
        cx.notify();
    }

    pub(super) fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.take() else { return };
        if popup.focus.is_focused(window) {
            let back = popup.back.unwrap_or_else(|| self.focus.clone());
            window.focus(&back, cx);
        }
        cx.notify();
    }

    fn pick(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let action = self.popup.as_ref().and_then(|p| p.items.get(n)).map(|i| i.action.clone());
        self.close_popup(window, cx);
        if let Some(action) = action {
            action(self, window, cx);
        }
    }

    fn popup_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.popup else { return };
        let last = popup.items.len().saturating_sub(1);
        match event.keystroke.key.as_str() {
            "down" => popup.active = (popup.active + 1).min(last),
            "up" => popup.active = popup.active.saturating_sub(1),
            "home" => popup.active = 0,
            "end" => popup.active = last,
            "tab" if popup.list => {
                self.close_popup(window, cx);
                return cx.stop_propagation();
            }
            "tab" if event.keystroke.modifiers.shift => popup.active = popup.active.saturating_sub(1),
            "tab" => popup.active = (popup.active + 1).min(last),
            "enter" | "space" => {
                let n = popup.active;
                self.pick(n, window, cx);
                return cx.stop_propagation();
            }
            "escape" => {
                self.close_popup(window, cx);
                return cx.stop_propagation();
            }
            _ => return,
        }
        popup.keyboard = true;
        popup.scroll.scroll_to_item(popup.active);
        cx.stop_propagation();
        cx.notify();
    }

    fn popup_view(&self, popup: &Popup, t: &'static Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let target = popup.spot.get();
        let gap = if popup.list { 4. } else { 6. };
        let items: Vec<_> = popup.items.iter().enumerate().map(|(n, item)| {
            let lit = popup.keyboard && popup.active == n;
            let hover = if item.selected { t.primary.alpha(0.2) } else { t.surface_2 };
            div()
                .id(("item", n))
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .when(popup.list, |el| el.min_h(px(32.)))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(RADIUS_SM))
                .cursor_pointer()
                .text_color(if item.danger { t.danger } else { t.text })
                .when(item.selected, |el| el.font_weight(weight(600.)).bg(t.primary_soft))
                .when(lit, |el| el.bg(hover))
                .hover(move |s| s.bg(hover))
                .child(text(13., item.label.clone()).flex_initial().min_w_0().truncate())
                .when(item.selected, |el| el.child(icon("check", 14., t.primary)))
                .on_click(cx.listener(move |this, _, window, cx| this.pick(n, window, cx)))
        }).collect();
        let spot = popup.spot.clone();
        let panel = div()
            .id("popup")
            .occlude()
            .track_focus(&popup.focus)
            .on_key_down(cx.listener(Self::popup_key))
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                // A click on the control itself decides what happens there.
                if !spot.get().contains(&event.position) {
                    this.close_popup(window, cx);
                }
            }))
            .min_w(if popup.list { target.size.width } else { px(168.) })
            .when(popup.list, |el| el.max_w(px(320.).max(target.size.width)))
            .flex()
            .overflow_hidden()
            .rounded(px(RADIUS_LG))
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .shadow(t.shadow_lg())
            .child(
                div()
                    .id("popup-items")
                    .flex_1()
                    .min_w_0()
                    .when(popup.list, |el| el.max_h(px(278.)))
                    .p(px(4.))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&popup.scroll)
                    .children(items),
            )
            .children(self.scrollbar("popup-bar", &popup.scroll, 0., t.surface, t, cx))
            .child(watch(&popup.scroll, cx))
            .with_animation("popup-in", Animation::new(POP).with_easing(ease_out), |el, t| el.opacity(t));
        let (corner, from) =
            if popup.list { (Anchor::BottomLeft, Anchor::TopLeft) } else { (Anchor::BottomRight, Anchor::TopRight) };
        anchored()
            .attach(target, corner)
            .anchor(from)
            .offset(point(px(0.), px(gap)))
            .snap_to_window_with_margin(px(8.))
            .child(panel)
    }

    fn tip_view(&self, resets: &LimitResets, spot: &Spot, t: &'static Theme) -> impl IntoElement + use<> {
        let panel = div()
            .max_w(px(320.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(RADIUS))
            .bg(t.surface)
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.shadow_lg())
            .child(meters::reset_list(resets, usize::MAX, t))
            .with_animation("tip-in", Animation::new(POP).with_easing(ease_out), |el, t| el.opacity(t));
        anchored()
            .attach(spot.get(), Anchor::BottomRight)
            .anchor(Anchor::TopRight)
            .offset(point(px(0.), px(6.)))
            .snap_to_window_with_margin(px(8.))
            .child(panel)
    }

    // ------------------------------------------------------------ dragging cards

    fn card_pressed(&mut self, id: &str, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            return;
        }
        let Some(place) = self.slides.borrow().places.get(id).copied() else { return };
        self.drag = Some(Drag {
            id: id.into(),
            start: event.position,
            grab: event.position - place.origin,
            pointer: event.position,
            size: place.size,
            moving: false,
            dropped: None,
        });
        cx.notify();
    }

    fn pointer_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            // The button was let go outside the window.
            return self.pointer_released(cx);
        }
        if let Some(scroll) = &self.scroll_drag {
            let moved = (event.position.y - scroll.pointer) * scroll.ratio;
            let y = (scroll.offset - moved).clamp(-scroll.handle.max_offset().y, px(0.));
            scroll.handle.set_offset(point(px(0.), y));
            return cx.notify();
        }
        let Some(drag) = self.drag.as_mut().filter(|d| d.dropped.is_none()) else { return };
        drag.pointer = event.position;
        if !drag.moving {
            let d = event.position - drag.start;
            if f32::from(d.x).hypot(f32::from(d.y)) < 6. {
                return;
            }
            drag.moving = true;
            self.popup = None;
            self.tip = None;
        }
        // Tested against where cards are laid out, not where their slide
        // currently draws them, so the order can't flip back and forth.
        let mut slides = self.slides.borrow_mut();
        if let Some(state) = self.state.as_mut().filter(|_| slides.settled()) {
            let at = |id: &str| state.accounts.iter().position(|a| a.account.id == id);
            let over = slides.places.iter().find(|(id, place)| **id != drag.id && place.contains(&drag.pointer));
            if let Some((from, to)) = over.and_then(|(id, _)| at(&drag.id).zip(at(id))) {
                let card = state.accounts.remove(from);
                state.accounts.insert(to, card);
                slides.start(&drag.id);
            }
        }
        drop(slides);
        cx.notify();
    }

    fn pointer_released(&mut self, cx: &mut Context<Self>) {
        self.scroll_drag = None;
        if let Some(drag) = &mut self.drag {
            if !drag.moving {
                self.drag = None; // it was a click, not a drag
            } else if drag.dropped.is_none() {
                drag.dropped = Some(Instant::now());
                self.save_order(cx);
            }
        }
        cx.notify();
    }

    /// Follows the pointer wherever it goes while something is being dragged.
    fn drag_events(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let moving = self.drag.as_ref().is_some_and(|d| d.moving);
        if self.drag.is_none() && self.scroll_drag.is_none() {
            return None;
        }
        let view = cx.entity().downgrade();
        Some(canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if moving {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                }
                let this = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = this.update(cx, |this, cx| this.pointer_moved(event, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = view.update(cx, |this, cx| this.pointer_released(cx));
                    }
                });
            },
        ))
    }

    fn ghost(&mut self, t: &'static Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let drag = self.drag.as_ref().filter(|d| d.moving)?;
        let held = drag.pointer - drag.grab;
        let at = match drag.dropped {
            None => held,
            Some(since) => match progress(since, DROP) {
                Some(p) => {
                    window.request_animation_frame();
                    let home = self.slides.borrow().places.get(&drag.id).map_or(held, |b| b.origin);
                    let p = ease_out(p);
                    held + point((home.x - held.x) * p, (home.y - held.y) * p)
                }
                None => {
                    self.drag = None;
                    return None;
                }
            },
        };
        let size = drag.size;
        let account = self.state.as_ref()?.accounts.iter().find(|a| a.account.id == drag.id)?;
        let place = Place { theme: t, behind: t.surface, active: false };
        let card = self.card(account, place, window, cx).h_full().shadow(t.shadow_lg()).border_color(t.primary);
        Some(div().absolute().left(at.x).top(at.y).w(size.width).h(size.height).child(div().id("ghost").size_full().child(card)))
    }

    // ------------------------------------------------------------ drawing

    fn topbar(&self, state: &AppView, narrow: bool, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let n = state.accounts.len();
        let found = || state.accounts.iter().filter_map(|a| self.snaps.get(&a.account.id));
        let oldest = found().map(|s| s.fetched_at).min();
        let failing = found().filter(|s| s.error.is_some()).count();
        let count = match n {
            0 => "All your AI limits in one place".to_string(),
            1 => "1 account".into(),
            n => format!("{n} accounts"),
        };
        let mut refresh = icon("refresh", 18., t.muted);
        if !self.busy.is_empty() {
            refresh = refresh.with_timed_transformation(gpui::TimedTransformation::rotation(
                Duration::from_millis(900),
                Transformation::default(),
            ));
        }
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .map(|bar| if narrow { bar.px(px(14.)).py(px(12.)) } else { bar.px(px(28.)).py(px(14.)) })
            .bg(t.bg)
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .child(img("app/34").size(px(34.)).flex_none())
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .h(px(15. * LINE))
                                    .text_size(px(15.))
                                    .font_weight(weight(650.))
                                    .child(spaced("Quota", -0.01)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .overflow_hidden()
                                    .text_color(t.muted)
                                    .child(text(12.5, count))
                                    .when_some(oldest, |el, at| el.child(text(12.5, format!("· updated {}", ago(at)))))
                                    .when(failing > 0 && !narrow, |el| {
                                        let s = if failing == 1 { "s" } else { "" };
                                        el.child(tinted(pill(format!("{failing} need{s} attention"), t), t.danger))
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .when(n > 0, |el| {
                        el.child(
                            icon_button_with("refresh", "refresh", refresh, false, at)
                                .aria_label("Refresh all")
                                .tooltip(tip("Refresh all (Ctrl+R)", t))
                                .on_click(cx.listener(|this, _, _, _| this.refresh_all())),
                        )
                        .child(
                            icon_button("usage", "chart", 18., false, at)
                                .aria_label("Usage history")
                                .tooltip(tip("Usage history", t))
                                .on_click(cx.listener(|this, _, window, cx| this.open_usage(None, window, cx))),
                        )
                    })
                    .child(
                        icon_button("settings", "settings", 18., false, at)
                            .aria_label("Settings")
                            .tooltip(tip("Settings", t))
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    )
                    .child(
                        button("add", Look::Primary, false, at)
                            .when(narrow, |b| b.w(px(32.)).px_0())
                            .aria_label("Add account")
                            .child(icon("plus", 16., t.primary_text))
                            .when(!narrow, |b| b.child(caption("Add account")))
                            .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
                    ),
            )
    }

    fn empty(&self, state: &AppView, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let d = &state.detected;
        let copilot = if d.copilot_needs_sign_in { "Copilot found (sign in once with GitHub)" } else { "Copilot found" };
        let cursor = if d.cursor_needs_sign_in { "Cursor found (run cursor-agent login once)" } else { "Cursor found" };
        let quick: Vec<_> = [
            (d.claude, ProviderKind::ClaudePlan, "Claude", "Claude Code sign-in found"),
            (d.codex, ProviderKind::CodexPlan, "ChatGPT", "Codex CLI sign-in found"),
            (d.copilot, ProviderKind::Copilot, "GitHub Copilot", copilot),
            (d.antigravity, ProviderKind::Antigravity, "Antigravity", "Antigravity found"),
            (d.cursor, ProviderKind::Cursor, "Cursor", cursor),
        ]
        .into_iter()
        .filter(|(found, ..)| *found)
        .map(|(_, kind, label, hint)| {
            let p = provider(kind);
            choice(("quick", kind as usize), p, at)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(1.))
                        .child(text(13.5, format!("Add {}", p.name)).font_weight(weight(700.)))
                        .child(para(12., hint).text_color(t.muted)),
                )
                .child(icon("plus", 16., t.muted).ml_auto())
                .on_click(cx.listener(move |this, _, _, cx| this.quick_add(kind, label, cx)))
        })
        .collect();
        let about = format!(
            "Add your Claude, ChatGPT and API accounts to see how much usage is left, and when it resets. \
             Keys stay encrypted in {KEY_STORE}."
        );
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .px(px(24.))
            .py(px(48.))
            .w_full()
            .max_w(px(480.))
            .mx_auto()
            .child(img("app/72").size(px(72.)).flex_none().mb(px(6.)))
            .child(
                div()
                    .flex_none()
                    .h(px(20. * LINE))
                    .text_size(px(20.))
                    .font_weight(weight(650.))
                    .child(spaced("Track every AI plan in one place", -0.01)),
            )
            .child(para(13.5, about).text_color(t.muted).text_center())
            .when(!quick.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .my(px(6.))
                        .child(group_title("FOUND ON THIS PC", 0.06, t))
                        .children(quick),
                )
            })
            .child(
                button("add-first", Look::Primary, false, at)
                    .h(px(38.))
                    .px(px(18.))
                    .text_size(px(14.))
                    .child(icon("plus", 16., t.primary_text))
                    .child(caption("Add an account"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
            )
    }

    fn grid(
        &self,
        accounts: &[AccountView],
        width: f32,
        narrow: bool,
        at: Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let inside = width.min(1360.) - 56.;
        let columns = if narrow { 1 } else { (((inside + 16.) / 346.).floor() as u16).max(1) };
        let grid = div()
            .grid()
            .grid_cols(columns)
            .gap(px(16.))
            .items_start()
            .w_full()
            .max_w(px(1360.))
            .mx_auto()
            .map(|g| if narrow { g.p(px(14.)) } else { g.px(px(28.)).pt(px(24.)).pb(px(40.)) });
        let dragged = self.drag.as_ref().filter(|d| d.moving);
        grid.children(accounts.iter().map(|a| {
            let id = &a.account.id;
            let card = match dragged {
                Some(drag) if drag.id == *id => div()
                    .h(drag.size.height)
                    .rounded(px(RADIUS_LG))
                    .border(px(1.5))
                    .border_dashed()
                    .border_color(at.theme.border_strong)
                    .into_any_element(),
                _ => self.card(a, at, window, cx).into_any_element(),
            };
            sliding(id, &self.slides, card)
        }))
    }

    /// Do the animation bookkeeping up front so cards can borrow accounts and snapshots.
    fn prepare_cards(&mut self, window: &Window) {
        let Some(state) = &self.state else { return };
        self.entering.retain(|_, start| start.elapsed() < RISE);
        self.panel_moves.retain(|_, (_, start)| start.elapsed() < PANEL);
        for a in &state.accounts {
            let id = &a.account.id;
            if !self.shown.contains(id) {
                self.shown.insert(id.clone());
                self.entering.insert(id.clone(), Instant::now());
            }
        }
        if !self.entering.is_empty() || !self.panel_moves.is_empty() {
            window.request_animation_frame();
        }
    }

    fn card(&self, a: &AccountView, at: Place, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = at.theme;
        let at = Place { behind: t.surface, ..at };
        let account = &a.account;
        let id = &account.id;
        let p = provider(account.kind);
        let entrance = self.entering.get(id).and_then(|start| progress(*start, RISE)).map_or(1., ease_out);
        let snap = self.snaps.get(id);
        let busy = self.busy.contains(id);
        let usage = snap.and_then(|s| s.usage.as_ref());

        let body = div().flex().flex_col().gap(px(14.)).px(px(16.)).pt(px(12.)).pb(px(16.)).when(busy, |b| b.opacity(0.55));
        let body = match snap {
            None => body.child(meters::skeleton(0, t)).child(meters::skeleton(1, t)),
            Some(Snapshot { error: Some(error), .. }) => body
                .child(callout(Tone::Danger, "alert", t).child(para(12.5, error.clone())))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            small(button("retry", Look::Plain, false, at))
                                .child(caption("Try again"))
                                .on_click(cx.listener(with(id, |this, id, _, cx| this.refresh_one(id, cx)))),
                        )
                        .child(
                            small(button("edit", Look::Ghost, false, at))
                                .child(caption("Edit account"))
                                .on_click(cx.listener(with(id, |this, id, window, cx| this.open_edit(id, window, cx)))),
                        ),
                ),
            Some(_) => {
                let source =
                    if account.kind == ProviderKind::CodexPlan { "Codex's session logs" } else { "Claude Code's logs" };
                let list = usage.map(|u| u.tokens.as_slice()).unwrap_or_default();
                let panel = self.tokens_panel(id, list, source, at, window, cx);
                body.children(usage.iter().flat_map(|u| &u.meters).enumerate().map(|(n, m)| meters::meter(n, m, t)))
                    .children(usage.and_then(|u| u.resets.as_ref()).map(|r| self.resets(id, r, at, cx)))
                    .children(panel)
                    .children(usage.filter(|u| !u.notes.is_empty()).map(|u| meters::notes(&u.notes, t)))
            }
        };

        let subtitle = if account.label == p.name { p.tagline.split(" · ").next().unwrap_or_default() } else { p.name };
        let menu_id: SharedString = format!("menu-{id}").into();
        let who = usage.and_then(|u| u.signed_in_as.clone());
        let head = div()
            .flex()
            .items_center()
            .gap(px(11.))
            .pt(px(14.))
            .pr(px(10.))
            .pb(px(4.))
            .pl(px(16.))
            .cursor(CursorStyle::OpenHand)
            .child(avatar(p).id("avatar").tooltip(tip(p.name, t)))
            .child(titles(&account.label, who, subtitle, usage.and_then(|u| u.plan.clone()), t))
            .child(
                icon_button("options", "more", 18., true, at)
                    .child(mark(&self.spot(&menu_id)))
                    .aria_label("Account options")
                    .when(self.popup.is_none(), |b| b.tooltip(tip("Options", t)))
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, window, cx| this.open_menu(&id, menu_id.clone(), window, cx)
                    })),
            );

        let status = match snap {
            _ if busy => "Refreshing…".to_string(),
            None => "Waiting…".into(),
            Some(s) => format!("Updated {}", ago(s.fetched_at)),
        };
        let codex = cfg!(windows) && account.kind == ProviderKind::CodexPlan;
        let opening = self.opening.contains(id);
        let foot = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(16.))
            .py(px(9.))
            .border_t_1()
            .border_color(t.border)
            .text_color(t.muted)
            .child(if busy { spinner(t).into_any_element() } else { icon("clock", 14., t.muted).into_any_element() })
            .child(para(12., status).flex_1())
            .child(link("refresh", 12., "Refresh", busy, at).when(!busy, |l| {
                l.on_click(cx.listener(with(id, |this, id, _, cx| this.refresh_one(id, cx))))
            }))
            .when(codex, |foot| {
                let disabled = self.switching.is_some() || opening;
                let account = account.clone();
                foot.child(
                    small(button("vscode", Look::Plain, disabled, at))
                        .ml(px(4.))
                        .px(px(8.))
                        .aria_label(SharedString::from(format!("Open {} in VS Code", account.label)))
                        .tooltip(tip(
                            "Open this Codex profile in its own VS Code window. Other windows and your CLI selection stay unchanged.",
                            t,
                        ))
                        .child(caption(if opening { "Opening…" } else { "VS Code" }))
                        .when(!disabled, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| this.open_codex(&account, false, cx)))
                        }),
                )
            })
            .children(self.profile_control(a, codex, at, cx));

        div()
            .id(SharedString::from(format!("card-{id}")))
            .relative()
            .top(px(4. * (1. - entrance)))
            .opacity(entrance)
            .flex()
            .flex_col()
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .rounded(px(RADIUS_LG))
            .shadow(t.shadow())
            .hover(|s| s.border_color(t.border_strong))
            .when(at.active, |card| {
                let id = id.clone();
                card.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event, _, cx| this.card_pressed(&id, event, cx)),
                )
            })
            .child(head)
            .child(body)
            .child(foot)
    }

    fn profile_control(
        &self,
        a: &AccountView,
        after_codex: bool,
        at: Place,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = at.theme;
        let cli = cli_name(a.account.kind)?;
        if a.has_secret {
            return None;
        }
        let gap = px(if after_codex { 0. } else { 6. });
        let path = a.account.data_path.as_deref().unwrap_or_default();
        if a.profile_active {
            let synced = self.state.as_ref().is_some_and(|s| s.settings.sync_claude_vscode);
            let linked = cfg!(windows) && a.account.kind == ProviderKind::ClaudePlan && synced;
            let label = text(11., if linked { "CLI + VS Code" } else { "CLI active" });
            let pill = tinted(empty_pill(t), t.good).h(px(24.)).px(px(9.)).gap(px(4.)).ml(gap);
            let pill = pill.child(icon("check", 12., t.good)).child(label);
            let limits = if !cfg!(windows) {
                " Needs the shell function in the README."
            } else if a.account.kind == ProviderKind::ClaudePlan && !linked {
                " Open terminals and VS Code keep their account. To include VS Code, turn on its sync in Settings."
            } else {
                " Open terminals keep their account."
            };
            return Some(
                pill.id("active")
                    .tooltip(tip(format!("Selected folder for new sessions: {path}.{limits}"), t))
                    .into_any_element(),
            );
        }
        let disabled = self.switching.is_some();
        let account = a.account.clone();
        let here = self.switching.as_deref() == Some(&account.id);
        Some(
            small(button("switch", Look::Plain, disabled, at))
                .ml(gap)
                .aria_label(SharedString::from(format!("Switch {cli} to {}", account.label)))
                .tooltip(tip(format!("Use {path} for new {cli} sessions"), t))
                .child(caption(if here { "Switching…" } else { "Switch" }))
                .when(!disabled, |b| b.on_click(cx.listener(move |this, _, _, cx| this.switch_profile(&account, cx))))
                .into_any_element(),
        )
    }

    fn open_menu(&mut self, id: &str, menu_id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.state.as_ref().and_then(|s| s.accounts.iter().find(|a| a.account.id == id)).cloned() else {
            return;
        };
        let item = |label: &'static str, action: fn(&mut Self, &AccountView, &mut Window, &mut Context<Self>)| {
            let a = a.clone();
            let action: Action = Rc::new(move |this, window, cx| action(this, &a, window, cx));
            Item { label: label.into(), danger: false, selected: false, action }
        };
        let mut items = vec![
            item("Refresh", |this, a, _, cx| this.refresh_one(&a.account.id, cx)),
            item("Usage history", |this, a, window, cx| this.open_usage(Some(&a.account.id), window, cx)),
            item("Edit", |this, a, window, cx| this.open_edit(&a.account.id, window, cx)),
        ];
        if cli_name(a.account.kind).is_some() {
            items.push(item("Add profile", |this, a, window, cx| this.open_add(a.account.kind, window, cx)));
        }
        items.push(item("Move earlier", |this, a, _, cx| this.move_account(&a.account.id, -1, cx)));
        items.push(item("Move later", |this, a, _, cx| this.move_account(&a.account.id, 1, cx)));
        items.push(Item { danger: true, ..item("Remove", |this, a, window, cx| this.ask_remove(a, window, cx)) });
        self.open_popup(menu_id, false, items, window, cx);
    }

    /// Banked limit resets: the count, and each one's expiry date on hover.
    fn resets(&self, id: &str, r: &LimitResets, at: Place, cx: &mut Context<Self>) -> Stateful<Div> {
        let spot = self.spot(&format!("resets-{id}").into());
        let mut ring = vec![halo(5., at.theme.ring), halo(3., at.behind)];
        if !at.active {
            ring.clear();
        }
        let tip = (r.clone(), spot.clone());
        div()
            .id("resets")
            .relative()
            .rounded(px(RADIUS_SM))
            .when(at.active, |row| row.tab_index(0).focus_visible(move |s| s.shadow(ring)))
            .on_hover(cx.listener(move |this, inside, _, cx| {
                this.tip = (*inside && this.popup.is_none() && this.drag.is_none()).then(|| tip.clone());
                cx.notify();
            }))
            .child(mark(&spot))
            .child(meters::resets_row(r, at.theme))
    }

    // ------------------------------------------------------------ "On this PC"

    fn save_panels(&self) {
        if let Ok(json) = serde_json::to_vec(&self.panels) {
            let path = panels_path(&self.app);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, json);
        }
    }

    /// The token sections of a card, closed to one summary line until opened, and
    /// with a Session | Week switch when the plan has both limits.
    fn tokens_panel(
        &self,
        id: &str,
        list: &[TokenUsage],
        source: &'static str,
        at: Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let t = at.theme;
        let picked = self.panels.tabs.get(id);
        let current = list.iter().position(|u| Some(&u.period) == picked).unwrap_or(0);
        let shown = list.get(current)?;
        let many = list.len() > 1;
        let open = self.panels.open.contains(id);

        let moving = self.panel_moves.get(id).copied().and_then(|(kind, start)| Some((kind, progress(start, PANEL)?)));
        let toggling = matches!(moving, Some((PanelMove::Toggle, _))).then(|| ease(moving.map_or(1., |m| m.1)));
        // 0 = closed, 1 = open.
        let openness = match toggling {
            Some(p) if open => p,
            Some(p) => 1. - p,
            None => f32::from(u8::from(open)),
        };

        // Opening, closing and changing tabs ease the height of what's inside.
        let group: SharedString = format!("tokens-{id}").into();
        let spot = self.spot(&group);
        let full = f32::from(spot.get().size.height);
        let view = div().pt(px(10.));
        let drawer = match moving {
            Some((PanelMove::Swap { from, side }, p)) if open => {
                let p = ease(p);
                let view = view.child(
                    div().relative().left(px(side * 14. * (1. - p))).opacity(p).child(meters::tokens_view(shown, source, t)),
                );
                Some(clip(from + (full - from) * p, 1., view, &spot))
            }
            _ if toggling.is_some() => {
                let view = view.child(meters::tokens_view(shown, source, t));
                Some(clip(full * openness, openness, view, &spot))
            }
            _ if open => Some(div().relative().child(mark(&spot)).child(view.child(meters::tokens_view(shown, source, t)))),
            _ => None,
        };

        let fade = toggling.unwrap_or(1.);
        let toggle = div()
            .id("toggle")
            .group(group.clone())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .py(px(2.))
            .pr(px(4.))
            .rounded(px(RADIUS_SM))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(at.active, |b| {
                let ring = t.focus_ring(at.behind);
                b.tab_index(0).focus_visible(move |s| s.shadow(ring))
            })
            .child(
                icon("chevron", 14., t.muted)
                    .with_transformation(Transformation::rotate(Radians(-std::f32::consts::FRAC_PI_2 * (1. - openness))))
                    .group_hover(group.clone(), |s| s.text_color(t.text)),
            )
            .child(
                text(12., "On this PC")
                    .text_color(t.text_2)
                    .font_weight(weight(550.))
                    .group_hover(group, |s| s.text_color(t.text)),
            )
            .when(!open, |b| {
                b.child(
                    text(12., meters::summary(shown, many))
                        .flex_initial()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .font_features(tabular())
                        .opacity(fade),
                )
            })
            .on_click(cx.listener(with(id, |this, id, _, cx| {
                if !this.panels.open.remove(id) {
                    this.panels.open.insert(id.into());
                }
                this.panel_moves.insert(id.into(), (PanelMove::Toggle, Instant::now()));
                this.save_panels();
                cx.notify();
            })));

        let tabs = (many && open).then(|| {
            let slid = match moving {
                Some((PanelMove::Swap { side, .. }, p)) => current as f32 - side * (1. - ease(p)),
                _ => current as f32,
            };
            let height = spot.clone();
            self.tabs(id, list, current, slid, height, at, window, cx).opacity(fade)
        });

        Some(
            div()
                .flex()
                .flex_col()
                .pt(px(12.))
                .border_t_1()
                .border_color(t.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .min_h(px(26.))
                        .child(toggle)
                        .children(tabs),
                )
                .children(drawer),
        )
    }

    /// Equal-width tabs, with a highlight that slides between them.
    #[allow(clippy::too_many_arguments)]
    fn tabs(
        &self,
        id: &str,
        list: &[TokenUsage],
        current: usize,
        slid: f32,
        panel: Spot,
        at: Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = at.theme;
        let name = |period| if period == Period::Session { "Session" } else { "Week" };
        let font = ui_font(cx, 550.);
        let width = |label: &'static str| {
            let run = gpui::TextRun { len: label.len(), font: font.clone(), color: t.text, ..Default::default() };
            f32::from(window.text_system().shape_line(label.into(), px(12.), &[run], None).width)
        };
        let width = list.iter().map(|u| width(name(u.period))).fold(0., f32::max) + 20.;
        let mut raised = vec![halo(1., t.border)];
        raised.extend(t.shadow_sm());
        div()
            .relative()
            .flex_none()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(RADIUS_SM))
            .bg(t.surface_2)
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .bottom(px(2.))
                    .left(px(2. + slid * (width + 2.)))
                    .w(px(width))
                    .rounded(px(4.))
                    .bg(t.surface)
                    .shadow(raised),
            )
            .children(list.iter().enumerate().map(|(n, u)| {
                let (period, id, panel) = (u.period, id.to_string(), panel.clone());
                let ring = vec![halo(3., t.ring), halo(1., t.surface_2)];
                div()
                    .id(("tab", n))
                    .relative()
                    .w(px(width))
                    .py(px(3.))
                    .flex()
                    .justify_center()
                    .rounded(px(4.))
                    .font_weight(weight(550.))
                    .text_color(if n == current { t.text } else { t.muted })
                    .hover(|s| s.text_color(t.text))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(at.active, |b| b.tab_index(0).focus_visible(move |s| s.shadow(ring)))
                    .child(text(12., name(period)))
                    .when(n != current, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            let swap = PanelMove::Swap {
                                from: f32::from(panel.get().size.height),
                                side: n as f32 - current as f32,
                            };
                            this.panel_moves.insert(id.clone(), (swap, Instant::now()));
                            this.panels.tabs.insert(id.clone(), period);
                            this.save_panels();
                            cx.notify();
                        }))
                    })
            }))
    }

    // ------------------------------------------------------------ toasts and scrolling

    fn toasts(&self, width: f32, t: &'static Theme) -> Option<Div> {
        if self.toasts.is_empty() {
            return None;
        }
        let list = self.toasts.iter().map(|toast| {
            let (name, color) = if toast.error { ("alert", t.danger) } else { ("check", t.good) };
            let leaving = toast.leaving;
            let time = if leaving { TOAST_OUT } else { Duration::from_millis(180) };
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(8.))
                .max_w(px(520f32.min(width * 0.9)))
                .px(px(14.))
                .py(px(9.))
                .rounded(px(RADIUS_LG))
                .bg(t.text)
                .text_color(t.bg)
                .shadow(t.shadow_lg())
                .font_weight(weight(500.))
                .child(icon(name, 16., color))
                .child(para(13., toast.message.clone()))
                .with_animation(
                    SharedString::from(format!("toast-{}-{leaving}", toast.id)),
                    Animation::new(time).with_easing(if leaving { ease } else { ease_out }),
                    move |el, at| if leaving { el.opacity(1. - at).top(px(6. * at)) } else { el.opacity(at) },
                )
        });
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .children(list),
        )
    }

    /// A 10px scrollbar with a slim thumb, for `handle`'s content. `extra` is how
    /// much taller than the scrolled area the bar itself is.
    pub(super) fn scrollbar(
        &self,
        id: &'static str,
        handle: &ScrollHandle,
        extra: f32,
        edge: gpui::Hsla,
        t: &'static Theme,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let hidden = f32::from(handle.max_offset().y);
        if hidden <= 0.5 {
            return None;
        }
        let track = f32::from(handle.bounds().size.height) + extra;
        let thumb = (track * track / (track + hidden)).max(20.);
        let room = track - thumb;
        let top = room * (f32::from(-handle.offset().y) / hidden).clamp(0., 1.);
        let ratio = if room > 0. { hidden / room } else { 0. };
        let (grabbed, paged) = (handle.clone(), handle.clone());
        Some(
            div()
                .id(id)
                .relative()
                .flex_none()
                .w(px(10.))
                .h(px(track))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        // Beside the thumb: go there, then keep following the pointer.
                        let start = paged.bounds().bottom() - px(track);
                        let at = f32::from(event.position.y - start);
                        if !(top..top + thumb).contains(&at) {
                            let to = ((at - thumb / 2.) / room.max(1.)).clamp(0., 1.) * hidden;
                            paged.set_offset(point(px(0.), px(-to)));
                        }
                        this.scroll_drag = Some(ScrollDrag {
                            handle: paged.clone(),
                            pointer: event.position.y,
                            offset: paged.offset().y,
                            ratio,
                        });
                        cx.notify();
                    }),
                )
                .child(
                    div().absolute().left_0().top(px(top)).w(px(10.)).h(px(thumb)).rounded_full().bg(edge).p(px(3.)).child(
                        div().size_full().rounded_full().bg(t.border_strong),
                    ),
                )
                .child(watch(&grabbed, cx)),
        )
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = event.keystroke.modifiers;
        let ctrl = m.control || m.platform;
        match event.keystroke.key.as_str() {
            "tab" if m.shift => window.focus_prev(cx),
            "tab" if !ctrl => window.focus_next(cx),
            "escape" if self.popup.is_some() => self.close_popup(window, cx),
            "escape" if self.dialog.is_some() => self.close_dialog(window, cx),
            "escape" if self.usage.is_some() => self.close_usage(window, cx),
            "left" if m.alt && self.usage.is_some() && self.dialog.is_none() => self.close_usage(window, cx),
            "f5" => self.refresh_all(),
            "r" if ctrl => self.refresh_all(),
            "n" if ctrl && self.dialog.is_none() => self.open_picker(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// Redraws once when the scrolled content changes size, which is only known
/// after it's been laid out.
pub(super) fn watch(handle: &ScrollHandle, cx: &mut Context<MainView>) -> impl IntoElement + use<> {
    let (handle, before, view) = (handle.clone(), handle.max_offset(), cx.entity().downgrade());
    let height = handle.bounds().size.height;
    canvas(
        move |_, window, _| {
            if handle.max_offset() != before || handle.bounds().size.height != height {
                window.on_next_frame(move |_, cx| {
                    let _ = view.update(cx, |_: &mut MainView, cx| cx.notify());
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

/// Content shown at `height` whatever its own height, which `spot` learns.
fn clip(height: f32, opacity: f32, view: Div, spot: &Spot) -> Div {
    div()
        .relative()
        .h(px(height))
        .overflow_hidden()
        .opacity(opacity)
        .child(div().absolute().top_0().left_0().right_0().child(mark(spot)).child(view))
}

/// A listener that acts on one account.
fn with<E>(
    id: &str,
    f: impl Fn(&mut MainView, &str, &mut Window, &mut Context<MainView>) + 'static,
) -> impl Fn(&mut MainView, &E, &mut Window, &mut Context<MainView>) + 'static {
    let id = id.to_string();
    move |this, _, window, cx| f(this, &id, window, cx)
}

/// The label, signed-in account, provider and plan at the top of a card.
pub fn titles(label: &str, who: Option<String>, subtitle: &str, plan: Option<String>, t: &'static Theme) -> Div {
    let label: SharedString = label.to_string().into();
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(16.))
                .child(
                    text(14., label.clone())
                        .id("title")
                        .flex_initial()
                        .min_w_0()
                        .truncate()
                        .font_weight(weight(620.))
                        .tooltip(tip(label, t)),
                )
                .when_some(who, |row, who| {
                    row.child(
                        text(12., who.clone())
                            .id("who")
                            .flex_initial()
                            .min_w_0()
                            .ml_auto()
                            .mt(baseline((14., 14. * LINE), (12., 12. * LINE)))
                            .truncate()
                            .text_color(t.muted)
                            .tooltip(tip(who, t)),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(t.muted)
                .child(text(12., subtitle.to_string()))
                .when_some(plan, |row, plan| row.child(pill(plan, t))),
        )
}

/// A big button with a provider's logo, to pick what to add.
pub fn choice(id: impl Into<gpui::ElementId>, p: &Provider, at: Place) -> Stateful<Div> {
    let t = at.theme;
    let ring = t.focus_ring(at.behind);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .px(px(12.))
        .py(px(11.))
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(t.border)
        .bg(t.surface)
        .cursor_pointer()
        .hover(|s| s.border_color(t.primary).shadow(t.field_ring()))
        .when(at.active, |b| b.tab_index(0).focus_visible(move |s| s.shadow(ring)))
        .child(avatar(p))
}

pub fn group_title(title: &'static str, spacing: f32, t: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(11. * LINE))
        .text_size(px(11.))
        .font_weight(weight(650.))
        .text_color(t.muted)
        .child(spaced(title, spacing))
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.state.as_ref().map_or("system", |s| s.settings.theme.as_str());
        let t = Theme::pick(theme, window.appearance());
        let full = f32::from(window.viewport_size().width);
        let narrow = full <= 560.;
        let at = Place { theme: t, behind: t.bg, active: self.dialog.is_none() };

        if self.flipped.as_ref().is_some_and(|(_, start)| progress(*start, super::settings::FLIP).is_some()) {
            window.request_animation_frame();
        }
        let topbar_spot = self.spot(&"topbar".into());
        let topbar_height = f32::from(topbar_spot.get().size.height);
        let scroll = self.usage.as_ref().map_or(&self.page_scroll, |usage| &usage.scroll).clone();
        let bar = self.scrollbar("page-bar", &scroll, topbar_height, t.bg, t, cx);
        let width = full - if bar.is_some() { 10. } else { 0. };

        if let Some(usage) = &mut self.usage {
            usage.prepare();
        } else {
            self.prepare_cards(window);
        }
        let page = self.state.as_ref().map(|state| {
            let (topbar, content) = if let Some(usage) = &self.usage {
                (self.usage_topbar(narrow, at, cx), self.usage_view(usage, narrow, at, cx))
            } else if state.accounts.is_empty() {
                (self.topbar(state, narrow, at, cx), self.empty(state, at, cx).into_any_element())
            } else {
                (self.topbar(state, narrow, at, cx), self.grid(&state.accounts, width, narrow, at, window, cx).into_any_element())
            };
            let topbar = topbar.relative().child(mark(&topbar_spot));
            div().flex_1().min_w_0().h_full().flex().flex_col().child(topbar).child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("page")
                            .size_full()
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .on_scroll(cx.listener(|this, _, _, cx| {
                                if this.tip.take().is_some() {
                                    cx.notify();
                                }
                            }))
                            .child(content),
                    )
                    .child(watch(&scroll, cx)),
            )
        });

        let ghost = self.ghost(t, window, cx);
        let dialog = self.dialog_view(t, window, cx);
        let popup = self.popup.as_ref().map(|popup| self.popup_view(popup, t, cx));
        let tip = self.tip.as_ref().map(|(resets, spot)| self.tip_view(resets, spot, t));
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .size_full()
            .flex()
            .bg(t.bg)
            .text_color(t.text)
            .font(ui_font(cx, 400.))
            .text_size(px(13.5))
            .line_height(relative(LINE))
            .children(page)
            .children(bar)
            .children(ghost)
            .children(dialog)
            .children(popup)
            .children(tip)
            .children(self.toasts(full, t))
            .children(self.drag_events(cx))
    }
}
