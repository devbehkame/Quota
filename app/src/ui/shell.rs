//! Owns the windows and the tray, and passes on what the backend reports.

use std::sync::atomic::Ordering;

use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui::prelude::*;
use gpui::{px, size, App, Bounds, Entity, Global, Pixels, Subscription, WindowBounds, WindowHandle, WindowOptions};

use super::main_window::MainView;
use super::strip::Widget;
use crate::app::{AppHandle, Event};
use crate::tray::Tray;

pub struct Shell {
    app: AppHandle,
    main: Entity<MainView>,
    /// The main window, while it's open. Closing it to the tray frees everything it used.
    window: Option<WindowHandle<MainView>>,
    opening: bool,
    /// Where the window was, so it comes back there.
    bounds: Option<WindowBounds>,
    watching: Vec<Subscription>,
    pub widget: Widget,
    tray: Option<Tray>,
}

impl Global for Shell {}

pub fn start(app: AppHandle, mut inbox: UnboundedReceiver<Event>, show: bool, cx: &mut App) {
    let widget_on = app.state.config.lock().unwrap().settings.widget.enabled;
    let tray = Tray::new(&app, widget_on).inspect_err(|e| eprintln!("could not create the tray icon: {e}")).ok();
    // Without a tray icon there would be no way to reach a hidden Quota.
    let show = show || tray.is_none();
    let main = cx.new(|cx| MainView::new(app.clone(), cx));
    let widget = Widget::new(app.clone(), cx);
    cx.set_global(Shell {
        app: app.clone(),
        main,
        window: None,
        opening: false,
        bounds: None,
        watching: Vec::new(),
        widget,
        tray,
    });
    cx.spawn(async move |cx| {
        while let Some(event) = inbox.next().await {
            cx.update(|cx| Shell::now(cx, |shell, cx| shell.handle(event, cx)));
        }
    })
    .detach();
    if show {
        app.emit(Event::ShowMain);
    }
    app.emit(Event::WidgetSync);
}

impl Shell {
    /// Runs `f` once whatever is being updated now is done.
    pub fn with(cx: &mut App, f: impl FnOnce(&mut Shell, &mut App) + 'static) {
        cx.defer(move |cx| Self::now(cx, f));
    }

    /// For when nothing is being updated, as at the top of a task.
    pub fn now<R>(cx: &mut App, f: impl FnOnce(&mut Shell, &mut App) -> R) -> R {
        cx.update_global(f)
    }

    fn handle(&mut self, event: Event, cx: &mut App) {
        match event {
            Event::Snapshot(s) => {
                self.widget.on_snapshot(&s, cx);
                self.main.update(cx, |main, cx| main.on_snapshot(s, cx));
            }
            Event::Busy(id, busy) => self.main.update(cx, |main, cx| main.on_busy(id, busy, cx)),
            Event::Update(status) => self.main.update(cx, |main, cx| main.on_update(status, cx)),
            Event::Settings(settings) => {
                self.widget.on_settings(cx);
                self.main.update(cx, |main, cx| main.on_settings(settings, cx));
            }
            Event::WidgetSync => {
                let on = self.app.state.config.lock().unwrap().settings.widget.enabled;
                if let Some(tray) = &self.tray {
                    tray.set_widget_checked(on);
                }
                self.widget.sync(on, cx);
            }
            Event::WidgetReload => self.widget.reload(cx),
            Event::WidgetDock => self.widget.place(cx),
            Event::WidgetDragged(to) => self.widget.dragged(to, cx),
            Event::HideCard => self.widget.hide_card(cx),
            Event::Tooltip(text) => {
                if let Some(tray) = &self.tray {
                    tray.set_tooltip(&text);
                }
            }
            Event::ShowMain => self.show(cx),
            Event::ToggleMain => self.toggle(cx),
            Event::Quit => {
                // Removes the icon from the tray at once.
                self.tray = None;
                cx.quit();
            }
        }
    }

    fn toggle(&mut self, cx: &mut App) {
        let Some(window) = self.window else { return self.show(cx) };
        #[cfg(windows)]
        let minimized = window.update(cx, |_, window, _| is_minimized(window)).unwrap_or(false);
        #[cfg(not(windows))]
        let minimized = false;
        if minimized {
            return self.show(cx);
        }
        let _ = window.update(cx, |_, window, _| window.remove_window());
        self.closed(cx);
    }

    fn closed(&mut self, cx: &mut App) {
        #[cfg(windows)]
        crate::widget::win::windows_changed();
        if let Some(window) = self.window.take() {
            self.bounds = window.update(cx, |_, window, _| window.window_bounds()).ok().or(self.bounds);
        }
        self.watching.clear();
        self.app.main_open.store(false, Ordering::Relaxed);
        self.app.main_focused.store(false, Ordering::Relaxed);
        self.main.update(cx, |main, _| main.on_closed());
    }

    fn show(&mut self, cx: &mut App) {
        if let Some(window) = self.window {
            let _ = window.update(cx, |_, window, _| window.activate_window());
            return;
        }
        if std::mem::replace(&mut self.opening, true) {
            return;
        }
        self.main.update(cx, |main, cx| main.load_if_needed(cx));
        let bounds = self.bounds.unwrap_or_else(|| {
            WindowBounds::Windowed(Bounds::<Pixels>::centered(None, size(px(1100.), px(720.)), cx))
        });
        let options = WindowOptions {
            window_bounds: Some(bounds),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Quota".into()), ..Default::default() }),
            window_min_size: Some(size(px(420.), px(480.))),
            app_id: Some("quota".into()),
            ..Default::default()
        };
        let main = self.main.clone();
        let opening = cx.open_window(options, move |window, cx| {
            window.on_window_should_close(cx, |_, cx| {
                Shell::now(cx, |shell, cx| {
                    let to_tray = shell.app.state.config.lock().unwrap().settings.close_to_tray;
                    if to_tray && shell.tray.is_some() {
                        Shell::with(cx, |shell, cx| shell.closed(cx));
                    } else {
                        shell.app.emit(Event::Quit);
                    }
                    true
                })
            });
            main
        });
        cx.spawn(async move |cx| {
            let opened = opening.await;
            cx.update(|cx| Shell::now(cx, |shell, cx| shell.opened(opened, cx)));
        })
        .detach();
    }

    fn opened(&mut self, opened: gpui::Result<WindowHandle<MainView>>, cx: &mut App) {
        self.opening = false;
        let window = match opened {
            Ok(window) => window,
            Err(e) => return eprintln!("could not open the window: {e}"),
        };
        self.window = Some(window);
        #[cfg(windows)]
        crate::widget::win::windows_changed();
        self.app.main_open.store(true, Ordering::Relaxed);
        let app = self.app.clone();
        let watching = window.update(cx, |main, window, cx| {
            window.activate_window();
            app.main_focused.store(true, Ordering::Relaxed);
            main.on_opened(window, cx);
            #[cfg(debug_assertions)]
            main.demo_show(window, cx);
            vec![
                cx.observe_window_activation(window, move |_, window, cx| {
                    app.main_focused.store(window.is_window_active(), Ordering::Relaxed);
                    cx.notify();
                }),
                cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            ]
        });
        self.watching = watching.unwrap_or_default();
    }
}

#[cfg(windows)]
fn is_minimized(window: &gpui::Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false };
    // SAFETY: plain query on our own window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(handle.hwnd.get() as _) != 0 }
}
