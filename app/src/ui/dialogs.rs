//! Dialogs: adding or editing an account, and confirming a removal.
//! (Settings is in `settings.rs`.)

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, svg, Animation, AnimationExt, AnyElement, Context, CursorStyle, Div, Entity, Focusable, KeyDownEvent, MouseButton,
    ScrollHandle, SharedString, Stateful, Window,
};
use usage_core::{ProviderKind, Snapshot};

use super::controls::{
    avatar, button, callout, caption, icon, icon_button, link, para, pill, small, spinner, text, tinted, weight, Look, Place, Tone,
    LINE,
};
use super::elements::{ease_out, spaced};
use super::format::headline;
use super::input::{self, Input};
use super::main_window::{choice, cli_name, watch, Action, MainView};
use super::providers::{provider, Provider, Secret, PROVIDERS};
use super::settings::SettingsDialog;
use super::theme::{mono_family, Theme, RADIUS};
use crate::commands::{self, AccountInput, AccountView};

pub enum Dialog {
    Confirm { title: SharedString, message: SharedString, button: SharedString, confirm: Action },
    Picker,
    Account(Box<Form>),
    Settings(Box<SettingsDialog>),
}

/// The outcome shown under a form. `None` = still going.
struct Outcome {
    ok: Option<bool>,
    text: SharedString,
}

impl Outcome {
    fn bad(text: impl Into<SharedString>) -> Option<Self> {
        Some(Outcome { ok: Some(false), text: text.into() })
    }

    fn good(text: impl Into<SharedString>) -> Option<Self> {
        Some(Outcome { ok: Some(true), text: text.into() })
    }

    fn pending(text: impl Into<SharedString>) -> Option<Self> {
        Some(Outcome { ok: None, text: text.into() })
    }
}

/// Adding or editing one account.
pub struct Form {
    /// Tells a late answer for a closed form from one for this form.
    id: usize,
    provider: &'static Provider,
    existing: Option<AccountView>,
    name: Entity<Input>,
    secret: Entity<Input>,
    budget: Entity<Input>,
    folder: Entity<Input>,
    advanced: bool,
    outcome: Option<Outcome>,
    testing: bool,
    saving: bool,
    creating: bool,
}

fn summarize(s: &Snapshot) -> Option<Outcome> {
    let Some(usage) = s.usage.as_ref().filter(|_| s.error.is_none()) else {
        return Outcome::bad(s.error.clone().unwrap_or_else(|| "No data returned.".into()));
    };
    Outcome::good(match usage.meters.first() {
        None => "Connected.".to_string(),
        Some(m) => {
            let (value, caption) = headline(m);
            format!("Connected · {}: {value} {caption}", m.label)
        }
    })
}

impl MainView {
    pub(super) fn open_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.dialog = Some(dialog);
        self.dialog_scroll = ScrollHandle::new();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.dialog = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_some() {
            self.open_dialog(Dialog::Picker, window, cx);
        }
    }

    pub(super) fn open_add(&mut self, kind: ProviderKind, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(provider(kind), None, window, cx);
    }

    pub(super) fn open_edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.state.as_ref().and_then(|s| s.accounts.iter().find(|a| a.account.id == id)).cloned();
        if let Some(account) = account {
            self.open_form(provider(account.account.kind), Some(account), window, cx);
        }
    }

    /// "Claude", or "Claude 2" if that's taken.
    fn default_name(&self, p: &Provider) -> String {
        let base = match p.kind {
            ProviderKind::ClaudePlan => "Claude",
            ProviderKind::CodexPlan => "ChatGPT",
            _ => p.name,
        };
        let taken = |name: &str| {
            self.state.as_ref().is_some_and(|s| s.accounts.iter().any(|a| a.account.label == name))
        };
        let mut name = base.to_string();
        let mut n = 2;
        while taken(&name) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    fn open_form(
        &mut self,
        p: &'static Provider,
        existing: Option<AccountView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.state else { return };
        let edited = existing.as_ref().map(|a| &a.account);
        let label = edited.map_or_else(|| self.default_name(p), |a| a.label.clone());
        let saved = existing.as_ref().is_some_and(|a| a.has_secret);
        let key_hint = if saved { "Saved securely. Leave empty to keep it." } else { p.secret_placeholder };
        let budget = edited.and_then(|a| a.monthly_budget).map(|b| b.to_string()).unwrap_or_default();
        let first = !state.accounts.iter().any(|a| a.account.kind == p.kind && !a.has_secret);
        let found = match p.kind {
            ProviderKind::ClaudePlan => state.detected.claude,
            ProviderKind::CodexPlan => state.detected.codex,
            _ => false,
        };
        let folder = match edited {
            Some(a) => a.data_path.clone(),
            None => state.detected_folders.get(&p.kind).filter(|_| first && found).cloned(),
        };
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let form = Form {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            provider: p,
            name: cx.new(|cx| Input::new(&label, "", cx).max_chars(60)),
            secret: cx.new(|cx| Input::new("", key_hint, cx).hidden()),
            budget: cx.new(|cx| {
                Input::new(&budget, p.budget.as_ref().map_or("", |b| b.placeholder), cx).numeric().max_chars(20)
            }),
            folder: cx.new(|cx| {
                Input::new(&folder.unwrap_or_default(), p.folder.map_or("", |f| f.1), cx).max_chars(1024)
            }),
            advanced: false,
            outcome: None,
            testing: false,
            saving: false,
            creating: false,
            existing,
        };
        let first = if p.secret == Secret::Required && form.existing.is_none() { &form.secret } else { &form.name };
        let focus = first.focus_handle(cx);
        self.open_dialog(Dialog::Account(Box::new(form)), window, cx);
        window.focus(&focus, cx);
    }

    fn form(&mut self) -> Option<&mut Form> {
        match &mut self.dialog {
            Some(Dialog::Account(form)) => Some(form),
            _ => None,
        }
    }

    /// The form a backend answer belongs to, if it's still open.
    fn form_if(&mut self, id: usize) -> Option<&mut Form> {
        self.form().filter(|f| f.id == id)
    }

    /// What's typed in the form; tells the user and returns `None` if it can't be used.
    fn collect(&mut self, cx: &mut Context<Self>) -> Option<(usize, AccountInput)> {
        let form = self.form()?;
        let typed = |input: &Entity<Input>| {
            let text = input.read(cx).text().trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        let budget = match (&form.provider.budget, typed(&form.budget)) {
            (Some(budget), Some(text)) => match text.parse::<f64>() {
                Ok(v) if v.is_finite() && v >= 0. => Some(v),
                _ => {
                    form.outcome = Outcome::bad(format!("{} must be a positive number.", budget.label));
                    cx.notify();
                    return None;
                }
            },
            _ => None,
        };
        let input = AccountInput {
            kind: form.provider.kind,
            label: form.name.read(cx).text().to_string(),
            monthly_budget: budget,
            data_path: typed(&form.folder),
            secret: typed(&form.secret),
        };
        Some((form.id, input))
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let Some((id, input)) = self.collect(cx) else { return };
        let Some(form) = self.form() else { return };
        form.testing = true;
        form.outcome = Outcome::pending("Checking…");
        let existing = form.existing.as_ref().map(|a| a.account.id.clone());
        self.run(commands::test_account(self.app.clone(), input, existing), cx, move |this, result, _| {
            let Some(form) = this.form_if(id) else { return };
            form.testing = false;
            form.outcome = match result {
                Ok(snapshot) => summarize(&snapshot),
                Err(e) => Outcome::bad(e),
            };
        });
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form().is_none_or(|f| f.saving || f.creating) {
            return;
        }
        let Some((id, input)) = self.collect(cx) else { return };
        let Some(form) = self.form() else { return };
        form.saving = true;
        let existing = form.existing.clone();
        let app = self.app.clone();
        let edited = existing.as_ref().map(|a| a.account.id.clone());
        let work = async move {
            match edited {
                Some(id) => commands::update_account(app, id, input).await,
                None => commands::add_account(app, input),
            }
        };
        let window = window.window_handle();
        self.run(work, cx, move |this, result, cx| {
            let saved = match result {
                Ok(saved) => saved,
                Err(e) => {
                    if let Some(form) = this.form_if(id) {
                        form.saving = false;
                        form.outcome = Outcome::bad(e);
                    }
                    return;
                }
            };
            let account = saved.account.clone();
            if let Some(state) = &mut this.state {
                match &existing {
                    Some(old) => {
                        if old.account.data_path != account.data_path {
                            this.snaps.remove(&account.id);
                        }
                        if let Some(slot) = state.accounts.iter_mut().find(|a| a.account.id == account.id) {
                            *slot = saved;
                        }
                    }
                    None => state.accounts.push(saved),
                }
            }
            if this.form_if(id).is_some() {
                this.dialog = None;
                let focus = this.focus.clone();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| window.focus(&focus, cx));
                });
            }
            let done = if existing.is_some() { "Account updated".into() } else { format!("{} added", account.label) };
            this.toast(done, false, cx);
            this.refresh_one(&account.id, cx);
        });
        cx.notify();
    }

    fn new_profile(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form() else { return };
        let (id, kind) = (form.id, form.provider.kind);
        form.creating = true;
        self.run(crate::profiles::new_profile(kind), cx, move |this, result, cx| {
            let Some(form) = this.form_if(id) else { return };
            form.creating = false;
            form.outcome = match result {
                Ok(folder) => {
                    form.folder.update(cx, |input, cx| input.set_text(&folder, cx));
                    Outcome::good(if cfg!(windows) {
                        "Complete sign-in in the new window, then test the connection.".to_string()
                    } else {
                        let (variable, command) = match kind {
                            ProviderKind::ClaudePlan => ("CLAUDE_CONFIG_DIR", "claude auth login"),
                            _ => ("CODEX_HOME", "codex login"),
                        };
                        let folder = folder.replace('\'', "'\\''");
                        format!("Run env {variable}='{folder}' {command} in a terminal, then test the connection.")
                    })
                }
                Err(e) => Outcome::bad(e),
            };
        });
        cx.notify();
    }

    fn github_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.form().map(|f| f.id) else { return };
        self.run(commands::github_sign_in(), cx, move |this, result, _| {
            let Some(form) = this.form_if(id) else { return };
            form.outcome = match result {
                Ok(()) => {
                    Outcome::pending("Finish signing in in the window that opened, then click Test connection.")
                }
                Err(e) => Outcome::bad(e),
            };
        });
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn dialog_view(
        &self,
        t: &'static Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let dialog = self.dialog.as_ref()?;
        let at = Place { theme: t, behind: t.surface, active: true };
        let viewport = window.viewport_size();
        let (full_w, full_h) = (f32::from(viewport.width), f32::from(viewport.height));
        let narrow = matches!(dialog, Dialog::Confirm { .. });
        let width = (if narrow { 420f32 } else { 560. }).min(full_w - 32.);
        let bar = self.scrollbar("dialog-bar", &self.dialog_scroll, 0., t.bg, t, cx);
        let content = match dialog {
            Dialog::Confirm { title, message, button, confirm } => {
                self.confirm_view(title.clone(), message.clone(), button.clone(), confirm.clone(), at, cx)
            }
            Dialog::Picker => body().children(self.picker_view(at, cx)),
            Dialog::Account(form) => body().children(self.form_view(form, at, window, cx)),
            Dialog::Settings(dialog) => body().children(self.settings_view(dialog, full_w, at, cx)),
        };
        let panel = div()
            .id("dialog")
            .occlude()
            .relative()
            .w(px(width))
            .flex()
            .rounded(px(14.))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .shadow(t.shadow_lg())
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("dialog-scroll")
                    .flex_1()
                    .min_w_0()
                    .max_h(px(full_h - 50.))
                    .overflow_y_scroll()
                    .track_scroll(&self.dialog_scroll)
                    .child(content),
            )
            .children(bar)
            .child(watch(&self.dialog_scroll, cx))
            .with_animation(
                "dialog-in",
                Animation::new(std::time::Duration::from_millis(160)).with_easing(ease_out),
                |el, t| el.opacity(t),
            );
        Some(
            div()
                .id("backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(0x06070c80))
                // In the middle of the page, not counting its scrollbar.
                .when(self.page_scroll.max_offset().y > px(0.), |el| el.pr(px(10.)))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .child(panel),
        )
    }

    pub(super) fn head(&self, title: impl Into<SharedString>, back: bool, at: Place, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(back, |head| {
                head.child(
                    icon_button("back", "arrowLeft", 18., true, at)
                        .aria_label("Back")
                        .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(16.))
                    .h(px(16. * LINE))
                    .overflow_hidden()
                    .font_weight(weight(650.))
                    .child(spaced(title, -0.01)),
            )
            .child(
                icon_button("close", "close", 18., true, at)
                    .aria_label("Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
            )
    }

    fn confirm_view(
        &self,
        title: SharedString,
        message: SharedString,
        label: SharedString,
        confirm: Action,
        at: Place,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .pt(px(4.))
            .child(self.head(title, false, at, cx).px(px(20.)).pt(px(16.)))
            .child(para(13.5, message).px(px(20.)).pt(px(8.)).text_color(at.theme.muted))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .p(px(20.))
                    .child(
                        button("cancel", Look::Ghost, false, at)
                            .child(caption("Cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
                    )
                    .child(button("confirm", Look::Danger, false, at).child(label).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.close_dialog(window, cx);
                            confirm(this, window, cx);
                        },
                    ))),
            )
    }

    fn picker_view(&self, at: Place, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = at.theme;
        let detected = self.state.as_ref().map(|s| &s.detected);
        let picks = PROVIDERS.iter().enumerate().map(|(n, p)| {
            let found = detected.is_some_and(|d| match p.kind {
                ProviderKind::ClaudePlan => d.claude,
                ProviderKind::CodexPlan => d.codex,
                ProviderKind::Copilot => d.copilot,
                ProviderKind::Antigravity => d.antigravity,
                ProviderKind::Cursor => d.cursor,
                _ => false,
            });
            choice(("pick", n), p, at)
                .h_full()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(1.))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(6.))
                                .gap_y(px(2.))
                                .child(text(13.5, p.name).font_weight(weight(600.)))
                                .when(found, |el| el.child(tinted(pill("Detected", t), t.good))),
                        )
                        .child(para(12., p.tagline).text_color(t.muted)),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.open_form(p, None, window, cx)))
        });
        let picks: Vec<_> = picks.collect();
        vec![
            self.head("Add an account", false, at, cx).into_any_element(),
            para(13.5, "Choose what you want to keep an eye on.").text_color(t.muted).into_any_element(),
            div().grid().grid_cols(self.picker_columns()).gap(px(8.)).children(picks).into_any_element(),
        ]
    }

    /// As many 230px columns as fit.
    fn picker_columns(&self) -> u16 {
        let width = f32::from(self.dialog_scroll.bounds().size.width);
        if width > 0. && width - 44. < 468. { 1 } else { 2 }
    }

    fn form_view(&self, form: &Form, at: Place, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = at.theme;
        let p = form.provider;
        let editing = form.existing.is_some();
        let cli = cli_name(p.kind);

        let hidden = form.secret.read(cx).hidden;
        let secret = || {
            let eye = icon_button("eye", if hidden { "eye" } else { "eyeOff" }, 16., true, at)
                .aria_label("Show key")
                .absolute()
                .right(px(3.))
                .top(px(3.));
            (p.secret_label, eye)
        };
        let secret_field = |cx: &mut Context<Self>| {
            let (label, eye) = secret();
            let eye = eye.on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.form() {
                    form.secret.update(cx, |input, cx| {
                        input.hidden = !input.hidden;
                        cx.notify();
                    });
                    cx.notify();
                }
            }));
            let field = boxed(&form.secret, true, at, window, cx).pr(px(40.));
            labelled(label, &form.secret, t).child(div().relative().child(field).child(eye))
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(avatar(p))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(text(13.5, p.name).font_weight(weight(700.)))
                        // <small> is five sixths of the text around it.
                        .child(text(11.25, p.tagline).text_color(t.muted)),
                )
                .into_any_element(),
        );
        let (link_text, url) = p.link;
        rows.push(
            callout(Tone::Info, "lock", t)
                .child(para(12.5, p.help))
                .child(
                    link("learn", 12.5, link_text, false, Place { behind: t.info_soft, ..at })
                        .child(icon("external", 13., t.primary))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_url(url, cx))),
                )
                .into_any_element(),
        );
        if p.kind == ProviderKind::Copilot {
            rows.push(self.github_row(at, cx).into_any_element());
        }
        rows.push(
            labelled("Display name", &form.name, t).child(boxed(&form.name, false, at, window, cx)).into_any_element(),
        );
        if let (Some(_), Some((label, _))) = (cli, p.folder) {
            let busy = form.creating;
            let hint = if cfg!(windows) {
                "Use a separate trusted folder per account. Switch changes the CLI config folder for new terminals on this Windows account."
            } else {
                "Use a separate trusted folder per account. Switching requires the shell function in the README."
            };
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(field_label(label, &form.folder, t))
                            .when(!editing, |row| {
                                row.child(
                                    small(button("new-profile", Look::Plain, busy, at))
                                        .child(icon("plus", 14., t.text))
                                        .child(caption(if cfg!(windows) { "New profile & sign in" } else { "New profile" }))
                                        .when(!busy, |b| {
                                            b.on_click(cx.listener(|this, _, _, cx| this.new_profile(cx)))
                                        }),
                                )
                            }),
                    )
                    .child(boxed(&form.folder, true, at, window, cx))
                    .child(hint_text(hint, t))
                    .into_any_element(),
            );
        }
        if p.secret == Secret::Required {
            rows.push(secret_field(cx).into_any_element());
        }
        if let Some(budget) = &p.budget {
            let field = boxed(&form.budget, false, at, window, cx);
            let field = match budget.prefix {
                Some(prefix) => div().relative().child(field.pl(px(24.))).child(
                    text(13.5, prefix).absolute().left(px(11.)).top(px((34. - 13.5 * LINE) / 2.)).text_color(t.muted),
                ),
                None => div().child(field),
            };
            rows.push(
                labelled(budget.label, &form.budget, t)
                    .child(field)
                    .child(hint_text(budget.hint, t))
                    .into_any_element(),
            );
        }
        let folder_below = p.folder.filter(|_| cli.is_none());
        if p.secret == Secret::Optional || folder_below.is_some() {
            let mut inside = Vec::new();
            if form.advanced {
                if p.secret == Secret::Optional {
                    inside.push(secret_field(cx));
                }
                if let Some((label, _)) = folder_below {
                    inside.push(labelled(label, &form.folder, t).child(boxed(&form.folder, true, at, window, cx)));
                }
            }
            rows.push(self.advanced(form.advanced, inside, at, cx).into_any_element());
        }
        if let Some(outcome) = &form.outcome {
            rows.push(outcome_view(outcome, t).into_any_element());
        }
        let save = if editing { "Save changes" } else { "Add account" };
        let (no_test, no_save) = (form.testing || form.creating, form.saving || form.creating);
        rows.push(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .pt(px(2.))
                .child(
                    button("test", Look::Ghost, no_test, at)
                        .child(caption("Test connection"))
                        .when(!no_test, |b| b.on_click(cx.listener(|this, _, _, cx| this.test(cx)))),
                )
                .child(
                    button("save", Look::Primary, no_save, at)
                        .child(caption(save))
                        .when(!no_save, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))),
                )
                .into_any_element(),
        );

        let fields = [&form.name, &form.secret, &form.budget, &form.folder].map(|i| i.focus_handle(cx));
        let title = if editing { "Edit account".to_string() } else { format!("Add {}", p.name) };
        vec![
            self.head(title, !editing, at, cx).into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" && fields.iter().any(|f| f.is_focused(window)) {
                        cx.stop_propagation();
                        this.submit(window, cx);
                    }
                }))
                .children(rows)
                .into_any_element(),
        ]
    }

    fn advanced(&self, open: bool, inside: Vec<Div>, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let ring = t.focus_ring(at.behind);
        let triangle = if open { "triangleDown" } else { "triangleRight" };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .id("advanced")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(12.5 * LINE))
                    .text_color(t.muted)
                    .font_weight(weight(600.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(move |s| s.shadow(ring))
                    .child(svg().path(SharedString::from(format!("icon/{triangle}"))).size(px(9.)).text_color(t.muted))
                    .child(text(12.5, "Advanced"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(form) = this.form() {
                            form.advanced = !form.advanced;
                            cx.notify();
                        }
                    })),
            )
            .children(inside)
    }

    /// One-time GitHub CLI sign-in, for Copilot in VS Code.
    fn github_row(&self, at: Place, cx: &mut Context<Self>) -> Div {
        let t = at.theme;
        let needed = self.state.as_ref().is_some_and(|s| s.detected.copilot_needs_sign_in);
        let (title, hint, look) = if needed {
            (
                "Sign in once with GitHub",
                "Opens GitHub's official sign-in in your browser. Use the same account as Copilot in VS Code.",
                Look::Primary,
            )
        } else {
            ("GitHub sign-in", "Already signed in. Use this to switch GitHub accounts.", Look::Plain)
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(12.))
            .py(px(11.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(2.))
                    .child(text(13.5, title).font_weight(weight(700.)))
                    .child(hint_text(hint, t)),
            )
            .child(
                small(button("github", look, false, at))
                    .child(caption("Sign in with GitHub"))
                    .on_click(cx.listener(|this, _, _, cx| this.github_sign_in(cx))),
            )
    }
}

fn body() -> Div {
    div().flex().flex_col().gap(px(18.)).px(px(22.)).pt(px(20.)).pb(px(22.))
}

pub fn hint_text(hint: impl Into<SharedString>, t: &Theme) -> Div {
    para(12., hint).line_height(gpui::relative(1.4)).text_color(t.muted)
}

/// A field's name; clicking it goes to the field.
fn field_label(label: &'static str, input: &Entity<Input>, t: &Theme) -> Stateful<Div> {
    let focus = Rc::new(input.downgrade());
    text(12.5, label)
        .id(label)
        .self_start()
        .font_weight(weight(600.))
        .text_color(t.text_2)
        .cursor(CursorStyle::Arrow)
        .on_click(move |_, window, cx| {
            if let Some(input) = focus.upgrade() {
                window.focus(&input.focus_handle(cx), cx);
            }
        })
}

fn labelled(label: &'static str, input: &Entity<Input>, t: &Theme) -> Div {
    div().flex().flex_col().gap(px(6.)).child(field_label(label, input, t))
}

/// The box every field and dropdown has.
pub fn field_box(focused: bool, t: &'static Theme) -> Div {
    let mut rings = t.shadow_sm();
    if focused {
        rings = t.field_ring();
    }
    div()
        .h(px(34.))
        .px(px(11.))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(if focused { t.primary } else { t.border })
        .bg(t.surface)
        .text_size(px(13.))
        .shadow(rings)
        .when(!focused, |b| b.hover(|s| s.border_color(t.border_strong)))
}

fn boxed(input: &Entity<Input>, mono: bool, at: Place, window: &Window, cx: &mut Context<MainView>) -> Div {
    let focused = input.focus_handle(cx).is_focused(window);
    let family = mono.then(|| mono_family(cx));
    field_box(focused, at.theme)
        .w_full()
        .when_some(family, |b, family| b.font_family(family).text_size(px(12.5)))
        .child(input::line(input, at.theme, window, cx))
}

fn outcome_view(outcome: &Outcome, t: &'static Theme) -> Div {
    let (bg, mark) = match outcome.ok {
        None => (t.surface_2, spinner(t).into_any_element()),
        Some(true) => (t.good.alpha(0.1), icon("check", 16., t.good).into_any_element()),
        Some(false) => (t.danger_soft, icon("alert", 16., t.danger).into_any_element()),
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(RADIUS))
        .bg(bg)
        .child(mark)
        .child(para(12.5, outcome.text.clone()))
}

/// A dropdown's button, `width` wide or at least 170.
pub fn dropdown(
    id: SharedString,
    label: SharedString,
    width: Option<f32>,
    open: bool,
    at: Place,
) -> Stateful<Div> {
    let t = at.theme;
    field_box(open, t)
        .id(id)
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .pr(px(30.))
        .map(|b| match width {
            Some(width) => b.w(px(width)),
            None => b.min_w(px(170.)),
        })
        .cursor_pointer()
        .tab_index(0)
        .focus(|s| s.border_color(t.primary).shadow(t.field_ring()))
        .child(div().flex_1().min_w_0().h(px(13. * LINE)).truncate().child(label))
        .child(icon("dropdown", 12., t.muted).absolute().right(px(10.)).top(px(10.)))
}
