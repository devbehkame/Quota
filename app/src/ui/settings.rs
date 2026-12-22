//! The Settings dialog. Every change is saved as it's made.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Div, MouseButton, SharedString, Stateful, Window};
use usage_core::{Account, ProviderKind};

use super::controls::{button, callout, caption, icon, icon_button, para, small, switch, text, tip, weight, Look, Place, Tone};
use super::dialogs::{dropdown, hint_text, Dialog};
use super::elements::{ease, mark, progress};
use super::format::ago;
use super::main_window::{cli_name, group_title, Action, Item, MainView, KEY_STORE};
use super::theme::{halo, RADIUS, RADIUS_LG};
use crate::app::{Event, VERSION};
use crate::commands::{self, AccountView};
use crate::config::{Settings, WidgetSlot, MAX_WIDGET_SLOTS};
use crate::updater::{self, Stage, UpdateStatus};
use crate::{startup, widget};

pub const FLIP: Duration = Duration::from_millis(150);

pub struct SettingsDialog {
    autostart: bool,
    /// What linking Claude to VS Code last said, and whether it's still at it.
    vscode: SharedString,
    linking: bool,
    checking: bool,
}

fn update_text(u: &UpdateStatus) -> String {
    let new = u.new_version.as_deref().unwrap_or_default();
    match u.stage {
        Stage::Checking => "Checking for updates…".into(),
        Stage::UpToDate => {
            let checked = u.checked_at.map(|at| format!(", checked {}", ago(at))).unwrap_or_default();
            format!("You're on the latest version ({VERSION}){checked}.")
        }
        Stage::Available => format!("Version {new} is ready. {}", u.message.as_deref().unwrap_or_default()),
        Stage::Downloading => format!("Downloading version {new}…"),
        Stage::Installing => format!("Installing version {new}. Quota will restart."),
        Stage::Error => u.message.clone().unwrap_or_else(|| "Couldn't check for updates.".into()),
        Stage::Idle => u.message.clone().unwrap_or_else(|| format!("You're on the latest version ({VERSION}).")),
    }
}

/// A card tracking a command-line profile, which a widget slot can follow.
fn local(a: &AccountView) -> bool {
    cli_name(a.account.kind).is_some() && !a.has_secret
}

/// The active profile (or else the first) of each command line.
fn active_profiles(accounts: &[AccountView]) -> Vec<(ProviderKind, &AccountView)> {
    let mut active: Vec<(ProviderKind, &AccountView)> = Vec::new();
    for a in accounts.iter().filter(|a| local(a)) {
        match active.iter_mut().find(|(kind, _)| *kind == a.account.kind) {
            Some(entry) if a.profile_active => entry.1 = a,
            Some(_) => {}
            None => active.push((a.account.kind, a)),
        }
    }
    active
}

/// The account a slot shows now.
fn displayed<'a>(slot: &WidgetSlot, accounts: &'a [AccountView]) -> Option<&'a AccountView> {
    let source = accounts.iter().find(|a| a.account.id == slot.account_id)?;
    if !local(source) || slot.follow_active != Some(true) {
        return Some(source);
    }
    accounts.iter().find(|a| local(a) && a.account.kind == source.account.kind && a.profile_active).or(Some(source))
}

/// What "Add slot" adds: an account that isn't shown yet, from another provider if possible.
fn suggest(slots: &[WidgetSlot], accounts: &[AccountView]) -> Option<WidgetSlot> {
    let used: Vec<_> = slots.iter().filter_map(|s| displayed(s, accounts)).collect();
    let unused: Vec<_> = accounts.iter().filter(|a| !used.iter().any(|u| u.account.id == a.account.id)).collect();
    let same_cli = |a: &AccountView| used.iter().any(|u| local(u) && u.account.kind == a.account.kind);
    let next = unused.iter().copied().find(|a| !local(a) || !same_cli(a)).or(unused.first().copied()).or(accounts.first())?;
    let followed = slots.iter().any(|s| {
        s.follow_active == Some(true) && displayed(s, accounts).is_some_and(|a| a.account.kind == next.account.kind)
    });
    Some(WidgetSlot { account_id: next.account.id.clone(), follow_active: Some(local(next) && !followed), meter: None })
}

impl MainView {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_none() {
            return;
        }
        let dialog =
            SettingsDialog { autostart: startup::enabled(), vscode: "".into(), linking: false, checking: false };
        self.open_dialog(Dialog::Settings(Box::new(dialog)), window, cx);
    }

    fn dialog_settings(&mut self) -> Option<&mut SettingsDialog> {
        match &mut self.dialog {
            Some(Dialog::Settings(dialog)) => Some(dialog),
            _ => None,
        }
    }

    /// Applies a change at once and saves it.
    fn change(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let Some(state) = &mut self.state else { return };
        change(&mut state.settings);
        let wanted = state.settings.clone();
        self.run(commands::save_settings(self.app.clone(), wanted), cx, |this, result, cx| {
            if let Err(e) = result {
                // Back to what's really saved.
                let saved = this.app.state.config.lock().unwrap().settings.clone();
                if let Some(state) = &mut this.state {
                    state.settings = saved;
                }
                this.toast(e, true, cx);
            }
        });
        cx.notify();
    }

    /// A switch that changes one setting.
    fn toggle(
        &self,
        id: &'static str,
        on: bool,
        at: Place,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.toggle_unless(false, id, on, at, cx, change)
    }

    fn toggle_unless(
        &self,
        disabled: bool,
        id: &'static str,
        on: bool,
        at: Place,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let target = f32::from(u8::from(on));
        let slide = match &self.flipped {
            Some((flipped, start)) if flipped == id => progress(*start, FLIP).map_or(target, |p| {
                let from = 1. - target;
                from + (target - from) * ease(p)
            }),
            _ => target,
        };
        switch(id, on, slide, disabled, at).when(!disabled, |s| {
            s.on_click(cx.listener(move |this, _, _, cx| {
                this.flipped = Some((id.into(), Instant::now()));
                change(this, !on, cx);
                cx.notify();
            }))
        })
    }

    fn set_autostart(&mut self, on: bool, cx: &mut Context<Self>) {
        self.run(async move { startup::set_enabled(on) }, cx, move |this, result, cx| match result {
            Ok(()) => {
                if let Some(dialog) = this.dialog_settings() {
                    dialog.autostart = on;
                }
                // Remembered too, so the app can put the startup entry back if it goes missing.
                this.change(|s| s.start_with_windows = on, cx);
            }
            Err(e) => this.toast(e, true, cx),
        });
    }

    fn link_vscode(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(state) = &self.state else { return };
        let wanted = Settings { sync_claude_vscode: on, ..state.settings.clone() };
        if let Some(dialog) = self.dialog_settings() {
            dialog.linking = true;
        }
        self.run(commands::save_settings(self.app.clone(), wanted), cx, move |this, result, _| {
            let message = match result {
                Ok(saved) => {
                    if let Some(state) = &mut this.state {
                        state.settings = saved;
                    }
                    if on { "Linked. Start a new Claude chat in VS Code." } else { "VS Code override removed." }.into()
                }
                Err(e) => e.into(),
            };
            if let Some(dialog) = this.dialog_settings() {
                dialog.linking = false;
                dialog.vscode = message;
            }
        });
        cx.notify();
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog_settings() else { return };
        dialog.checking = true;
        let app = self.app.clone();
        self.run(async move { Ok(updater::check_for_updates(app).await) }, cx, |this, result, _| {
            if let Ok(status) = result {
                this.update = status;
            }
            if let Some(dialog) = this.dialog_settings() {
                dialog.checking = false;
            }
        });
        cx.notify();
    }

    fn set_slots(&mut self, slots: Vec<WidgetSlot>, cx: &mut Context<Self>) {
        self.change(|s| s.widget.slots = slots, cx);
    }

    fn set_widget(&mut self, on: bool, cx: &mut Context<Self>) {
        let accounts = self.state.as_ref().map(|s| s.accounts.clone()).unwrap_or_default();
        self.change(
            |s| {
                s.widget.enabled = on;
                if on && s.widget.slots.is_empty() {
                    for _ in 0..accounts.len().min(2) {
                        s.widget.slots.extend(suggest(&s.widget.slots, &accounts));
                    }
                }
            },
            cx,
        );
    }

    // ------------------------------------------------------------ drawing

    /// A dropdown with its list of (label, what picking it does).
    pub(super) fn dropdown(
        &self,
        id: impl Into<SharedString>,
        width: Option<f32>,
        selected: usize,
        choices: Vec<(SharedString, Action)>,
        at: Place,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let open = self.popup.as_ref().is_some_and(|p| p.id == id);
        let label = choices.get(selected).map(|c| c.0.clone()).unwrap_or_default();
        let choices = Rc::new(choices);
        let show = {
            let id = id.clone();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let items = choices
                    .iter()
                    .enumerate()
                    .map(|(n, (label, action))| {
                        let (selected, action) = (n == selected, action.clone());
                        let action: Action = Rc::new(move |this, window, cx| {
                            if !selected {
                                action(this, window, cx);
                            }
                        });
                        Item { label: label.clone(), danger: false, selected, action }
                    })
                    .collect();
                this.open_popup(id.clone(), true, items, window, cx);
            }
        };
        let on_key = show.clone();
        dropdown(id.clone(), label, width, open, at)
            .child(mark(&self.spot(&id)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "down" | "up") {
                    cx.stop_propagation();
                    on_key(this, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if open { this.close_popup(window, cx) } else { show(this, window, cx) }
            }))
    }

    pub(super) fn settings_view(
        &self,
        dialog: &SettingsDialog,
        window_width: f32,
        at: Place,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(state) = &self.state else { return Vec::new() };
        let s = &state.settings;
        let t = at.theme;

        let intervals = [0, 1, 2, 3, 4, 5, 10, 15, 30, 60];
        let current = intervals.iter().position(|m| *m == s.refresh_minutes).unwrap_or(5);
        let choices = intervals
            .iter()
            .map(|&m| {
                let label = match m {
                    0 => "Off".to_string(),
                    1 => "Every minute".into(),
                    m => format!("Every {m} minutes"),
                };
                let pick: Action = Rc::new(move |this, _, cx| this.change(|s| s.refresh_minutes = m, cx));
                (label.into(), pick)
            })
            .collect();

        let mut rows = vec![
            row("Theme", None, t).child(self.theme_picker(&s.theme, at, cx)),
            row("Auto-refresh", Some("How often to check all accounts."), t)
                .child(self.dropdown("interval", None, current, choices, at, cx)),
            row("Keep running in the tray", Some("Closing the window hides it to the system tray."), t).child(
                self.toggle("tray", s.close_to_tray, at, cx, |this, on, cx| this.change(|s| s.close_to_tray = on, cx)),
            ),
            row(
                if cfg!(windows) { "Start with Windows" } else { "Start at login" },
                Some("Launch minimized to the tray when you sign in."),
                t,
            )
            .child(self.toggle("autostart", dialog.autostart, at, cx, Self::set_autostart)),
        ];
        if cfg!(windows) {
            let about = "Set CLAUDE_CONFIG_DIR in VS Code user settings now and on each switch. Turning this off removes that override.";
            let words = words("Sync Claude with VS Code", Some(about), t)
                .when(!dialog.vscode.is_empty(), |el| el.child(hint_text(dialog.vscode.clone(), t)));
            let link = self.toggle_unless(dialog.linking, "vscode", s.sync_claude_vscode, at, cx, Self::link_vscode);
            rows.push(setting().child(words).child(link));
            rows.push(
                row(
                    "Open VS Code on Codex switch",
                    Some("Launch a separate VS Code instance for the selected account. Existing windows stay on their current accounts."),
                    t,
                )
                .child(self.toggle("codex", s.open_codex_vscode, at, cx, |this, on, cx| {
                    this.change(|s| s.open_codex_vscode = on, cx)
                })),
            );
        }
        rows.push(
            row(
                "Split Claude usage by login",
                Some("If you switch Claude accounts with /login, “On this PC” counts only what the signed-in account used. A switch is noticed at the next refresh."),
                t,
            )
            .child(self.toggle("split", s.split_claude_logins, at, cx, |this, on, cx| {
                this.change(|s| s.split_claude_logins = on, cx)
            })),
        );

        let checking = dialog.checking;
        let updates = setting()
            .child(div().min_w_0().child(para(13., update_text(&self.update).trim().to_string())))
            .when(cfg!(windows), |row| {
                row.child(
                    small(button("check", Look::Plain, checking, at))
                        .child(caption("Check now"))
                        .when(!checking, |b| b.on_click(cx.listener(|this, _, _, cx| this.check_updates(cx)))),
                )
            });

        let privacy = format!(
            "API keys are encrypted in {KEY_STORE} and are only ever sent to their own provider. \
             The interface never sees them after you save."
        );
        vec![
            self.head("Settings", false, at, cx).into_any_element(),
            group(rows, t).into_any_element(),
            titled("TASKBAR WIDGET", group(self.widget_rows(s, &state.accounts, window_width, at, cx), t), t)
                .into_any_element(),
            titled("UPDATES", group(vec![updates], t), t).into_any_element(),
            callout(Tone::Info, "lock", t).child(para(12.5, privacy)).into_any_element(),
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .pt(px(2.))
                .child(text(11.25, format!("Quota {VERSION}")).text_color(t.muted))
                .child(
                    button("quit", Look::Ghost, false, at)
                        .child(caption("Quit app"))
                        .on_click(cx.listener(|this, _, _, _| this.app.emit(Event::Quit))),
                )
                .into_any_element(),
        ]
    }

    fn theme_picker(&self, current: &str, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let mut raised = vec![halo(1., t.border)];
        raised.extend(t.shadow_sm());
        div()
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(RADIUS))
            .bg(t.surface_2)
            .border_1()
            .border_color(t.border)
            .children([("system", "System"), ("light", "Light"), ("dark", "Dark")].map(|(value, label)| {
                let on = current == value;
                let ring = t.focus_ring(t.surface_2);
                div()
                    .id(value)
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px(px(12.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_color(if on { t.text } else { t.muted })
                    .font_weight(weight(550.))
                    .hover(|s| s.text_color(t.text))
                    .when(on, |el| el.bg(t.surface).shadow(raised.clone()))
                    .tab_index(0)
                    .focus_visible(move |s| s.shadow(ring))
                    .child(text(12.5, label))
                    .on_click(cx.listener(move |this, _, _, cx| this.change(|s| s.theme = value.into(), cx)))
            }))
    }

    /// "Taskbar widget": on/off, and which accounts (and gauges) it shows.
    fn widget_rows(
        &self,
        s: &Settings,
        accounts: &[AccountView],
        window_width: f32,
        at: Place,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let t = at.theme;
        let mut rows = vec![row(
            "Show on the taskbar",
            Some("Active Claude and Active Codex follow the Switch button. Choose a named account to keep a slot fixed."),
            t,
        )
        .child(self.toggle("widget", s.widget.enabled, at, cx, Self::set_widget))];
        if s.widget.enabled {
            let width = if window_width <= 560. { 112. } else { 150. };
            let slots = &s.widget.slots;
            rows.extend((0..slots.len()).map(|n| self.slot_row(n, slots, accounts, width, at, cx)));
            let full = accounts.is_empty() || slots.len() >= MAX_WIDGET_SLOTS;
            let shown = match slots.len() {
                0 => "Nothing shown yet".to_string(),
                n => format!("{n} shown"),
            };
            let about = format!(
                "Show as many as you like (up to {MAX_WIDGET_SLOTS}). The same account can appear twice with different gauges."
            );
            rows.push(
                setting().child(words(shown, Some(&about), t)).child(
                    small(button("add-slot", Look::Plain, full, at))
                        .child(icon("plus", 14., t.text))
                        .child(caption("Add slot"))
                        .when(!full, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let Some(state) = &this.state else { return };
                                let mut slots = state.settings.widget.slots.clone();
                                slots.extend(suggest(&slots, &state.accounts));
                                this.set_slots(slots, cx);
                            }))
                        }),
                ),
            );
        }
        rows.push(
            row(
                "Weekly bar",
                Some("A second, thinner bar under each account for its weekly limit, coloured yellow or red when it runs low."),
                t,
            )
            .child(self.toggle("weekly", s.widget.weekly_bar, at, cx, |this, on, cx| {
                this.change(|s| s.widget.weekly_bar = on, cx)
            })),
        );
        rows.push(
            row(
                "Details on hover",
                Some("Hovering an account shows its details card. Turn off to show it on click instead (right-click still opens Quota)."),
                t,
            )
            .child(self.toggle("hover", s.widget.hover_card, at, cx, |this, on, cx| {
                this.change(|s| s.widget.hover_card = on, cx)
            })),
        );
        rows.push(
            row("Position", Some("Put the widget back next to the clock after moving it."), t).child(
                small(button("dock", Look::Plain, false, at)).child(caption("Dock to clock")).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Err(e) = widget::reset_position(&this.app) {
                            this.toast(e, true, cx);
                        }
                    },
                )),
            ),
        );
        rows
    }

    fn slot_row(
        &self,
        n: usize,
        slots: &[WidgetSlot],
        accounts: &[AccountView],
        width: f32,
        at: Place,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = at.theme;
        let slot = &slots[n];
        let shown = displayed(slot, accounts);
        let active = active_profiles(accounts);
        let replace = |slot: WidgetSlot| {
            let mut slots = slots.to_vec();
            slots[n] = slot;
            let pick: Action = Rc::new(move |this, _, cx| this.set_slots(slots.clone(), cx));
            pick
        };
        // Another account of the same provider keeps the gauge.
        let account = |a: &Account, follow: bool| {
            let same = shown.is_some_and(|s| s.account.kind == a.kind);
            replace(WidgetSlot {
                account_id: a.id.clone(),
                follow_active: Some(follow),
                meter: slot.meter.clone().filter(|_| same),
            })
        };
        let mut choices: Vec<(SharedString, Action)> = active
            .iter()
            .map(|(kind, a)| {
                let label = if *kind == ProviderKind::ClaudePlan { "Active Claude" } else { "Active Codex" };
                (label.into(), account(&a.account, true))
            })
            .collect();
        choices.extend(accounts.iter().map(|a| (a.account.label.clone().into(), account(&a.account, false))));
        let following = shown.filter(|a| local(a) && slot.follow_active == Some(true));
        let selected = match following {
            Some(a) => active.iter().position(|(kind, _)| *kind == a.account.kind),
            None => accounts.iter().position(|a| a.account.id == slot.account_id).map(|i| i + active.len()),
        };

        let id = shown.map_or(&slot.account_id, |a| &a.account.id);
        let usage = self.snaps.get(id).and_then(|s| s.usage.as_ref());
        let mut gauges: Vec<String> = usage.iter().flat_map(|u| &u.meters).map(|m| m.label.clone()).collect();
        gauges.extend(slot.meter.clone().filter(|m| !gauges.contains(m)));
        let gauge = slot.meter.as_ref().and_then(|m| gauges.iter().position(|g| g == m)).map_or(0, |i| i + 1);
        let gauges = std::iter::once(None)
            .chain(gauges.into_iter().map(Some))
            .map(|meter| {
                let label = meter.clone().unwrap_or_else(|| "Tightest limit".into());
                (label.into(), replace(WidgetSlot { meter, ..slot.clone() }))
            })
            .collect();

        let rest: Vec<_> = slots.iter().enumerate().filter(|(i, _)| *i != n).map(|(_, s)| s.clone()).collect();
        setting().child(words(format!("Slot {}", n + 1), None, t)).child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(self.dropdown(
                    format!("slot-{n}-account"),
                    Some(width),
                    selected.unwrap_or(usize::MAX),
                    choices,
                    at,
                    cx,
                ))
                .child(self.dropdown(format!("slot-{n}-gauge"), Some(width), gauge, gauges, at, cx))
                .child(
                    icon_button(("remove-slot", n), "close", 16., true, at)
                        .aria_label(SharedString::from(format!("Remove slot {}", n + 1)))
                        .tooltip(tip("Remove", t))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_slots(rest.clone(), cx))),
                ),
        )
    }
}

fn setting() -> Div {
    div().flex().items_center().justify_between().gap(px(16.)).min_h(px(56.)).px(px(14.)).py(px(10.))
}

/// A setting's name and what it does.
fn words(title: impl Into<SharedString>, about: Option<&str>, t: &super::theme::Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w_0()
        .child(text(13., title).font_weight(weight(600.)))
        .when_some(about, |el, about| el.child(hint_text(about.to_string(), t)))
}

fn row(title: &'static str, about: Option<&str>, t: &super::theme::Theme) -> Div {
    setting().child(words(title, about, t))
}

/// Settings in one box, with lines between them.
fn group(rows: Vec<Div>, t: &super::theme::Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(t.border)
        .bg(t.surface)
        .children(rows.into_iter().enumerate().map(|(n, row)| row.when(n > 0, |r| r.border_t_1().border_color(t.border))))
}

fn titled(title: &'static str, group: Div, t: &super::theme::Theme) -> Div {
    div().flex().flex_col().gap(px(8.)).child(group_title(title, 0.07, t).pl(px(2.))).child(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, kind: ProviderKind, active: bool) -> AccountView {
        let account = Account { id: id.into(), kind, label: id.into(), monthly_budget: None, data_path: None };
        AccountView { account, has_secret: false, profile_active: active }
    }

    #[test]
    fn suggested_slots_cover_other_providers_first() {
        use ProviderKind::{ClaudePlan, CodexPlan, Copilot};
        let accounts = [
            account("c1", ClaudePlan, false),
            account("c2", ClaudePlan, true),
            account("x1", CodexPlan, true),
            account("gh", Copilot, false),
        ];
        let mut slots: Vec<WidgetSlot> = Vec::new();
        for _ in 0..5 {
            slots.push(suggest(&slots, &accounts).unwrap());
        }
        let got: std::collections::HashMap<_, _> = slots.iter().map(|s| (s.account_id.as_str(), s.follow_active.unwrap())).collect();
        // Following Claude shows c2, so c1 is what's left for a second Claude slot.
        assert_eq!(slots[0].account_id, "c1");
        assert!(slots[0].follow_active.unwrap());
        assert_eq!(slots[1].account_id, "x1");
        assert_eq!(slots[2].account_id, "gh");
        assert!(!got["gh"]);
        assert!(suggest(&[], &[]).is_none());
    }
}
