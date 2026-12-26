//! The tray icon and the menu it shares with the taskbar widget.

use usage_core::Unit;

use crate::app::{AppHandle, Event};

#[cfg(target_os = "linux")]
pub use linux::Tray;
#[cfg(windows)]
pub use win::{widget_menu, Tray};

/// Menu ids, the same in the tray's and the widget's menu.
const SHOW: &str = "show";
const REFRESH: &str = "refresh";
const WIDGET: &str = "widget";
const QUIT: &str = "quit";

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        SHOW => app.emit(Event::ShowMain),
        REFRESH => {
            app.spawn(crate::commands::refresh_all(app.clone()));
        }
        WIDGET => toggle_widget(app),
        QUIT => app.emit(Event::Quit),
        _ => {}
    }
}

pub fn toggle_widget(app: &AppHandle) {
    let settings = {
        let mut cfg = app.state.config.lock().unwrap();
        cfg.settings.widget.enabled = !cfg.settings.widget.enabled;
        let _ = app.state.persist(&cfg);
        cfg.settings.clone()
    };
    app.emit(Event::Settings(settings));
    app.emit(Event::WidgetSync);
}

#[cfg(windows)]
mod win {
    use tray_icon::menu::{CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::{on_menu, AppHandle, Event, QUIT, REFRESH, SHOW, WIDGET};

    pub struct Tray {
        icon: TrayIcon,
        widget: CheckMenuItem,
    }

    type Error = Box<dyn std::error::Error>;

    impl Tray {
        /// Call on the main thread: its message loop delivers the clicks.
        pub fn new(app: &AppHandle, widget_on: bool) -> Result<Self, Error> {
            let widget = CheckMenuItem::with_id(WIDGET, "Taskbar widget", true, widget_on, None);
            let menu = Menu::with_items(&[
                &MenuItem::with_id(SHOW, "Open Quota", true, None),
                &MenuItem::with_id(REFRESH, "Refresh all", true, None),
                &widget,
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id(QUIT, "Quit", true, None),
            ])?;
            let handle = app.clone();
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e| on_menu(&handle, e.id.as_ref()))));
            let handle = app.clone();
            TrayIconEvent::set_event_handler(Some(move |e| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    handle.emit(Event::ToggleMain);
                }
            }));
            let icon = TrayIconBuilder::new()
                .with_tooltip("Quota")
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_icon(Icon::from_resource(1, None)?)
                .build()?;
            Ok(Tray { icon, widget })
        }

        pub fn set_tooltip(&self, text: &str) {
            let _ = self.icon.set_tooltip(Some(text));
        }

        /// Matches the menu's checkmark to whether the widget is on.
        pub fn set_widget_checked(&self, on: bool) {
            self.widget.set_checked(on);
        }
    }

    /// Right-click on the widget: "Open app" and "Hide widget". Blocks until the
    /// menu closes, so never call it while the interface is being updated.
    pub fn widget_menu(hwnd: isize) {
        let items = Menu::with_items(&[
            &MenuItem::with_id(SHOW, "Open app", true, None),
            &MenuItem::with_id(WIDGET, "Hide widget", true, None),
        ]);
        if let Ok(menu) = items {
            // SAFETY: `hwnd` is the live widget window, on this thread.
            unsafe { menu.show_context_menu_for_hwnd(hwnd, None) };
        }
    }
}

/// The StatusNotifierItem tray (KDE, and GNOME with its AppIndicator extension).
#[cfg(target_os = "linux")]
mod linux {
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};

    use super::{on_menu, toggle_widget, AppHandle, Event, QUIT, REFRESH, SHOW};

    struct Item {
        app: AppHandle,
        tooltip: String,
        widget_on: bool,
        icon: ksni::Icon,
    }

    fn entry(label: &str, id: &'static str) -> MenuItem<Item> {
        StandardItem {
            label: label.into(),
            activate: Box::new(move |item: &mut Item| on_menu(&item.app, id)),
            ..Default::default()
        }
        .into()
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            crate::app::ID.into()
        }
        fn title(&self) -> String {
            "Quota".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.icon.clone()]
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: "Quota".into(), description: self.tooltip.clone(), ..Default::default() }
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            self.app.emit(Event::ToggleMain);
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                entry("Open Quota", SHOW),
                entry("Refresh all", REFRESH),
                CheckmarkItem {
                    label: "Taskbar widget".into(),
                    checked: self.widget_on,
                    activate: Box::new(|item: &mut Item| toggle_widget(&item.app)),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                entry("Quit", QUIT),
            ]
        }
    }

    pub struct Tray(Handle<Item>);

    impl Tray {
        pub fn new(app: &AppHandle, widget_on: bool) -> Result<Self, Box<dyn std::error::Error>> {
            let image = image::load_from_memory(include_bytes!("../icons/32x32.png"))?.to_rgba8();
            let (width, height) = (image.width() as i32, image.height() as i32);
            let mut data = image.into_raw();
            // The protocol wants ARGB in network byte order.
            data.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.rotate_right(1));
            let icon = ksni::Icon { width, height, data };
            Ok(Tray(Item { app: app.clone(), tooltip: "Quota".into(), widget_on, icon }.spawn()?))
        }

        pub fn set_tooltip(&self, text: &str) {
            self.0.update(|item| item.tooltip = text.into());
        }

        pub fn set_widget_checked(&self, on: bool) {
            self.0.update(|item| item.widget_on = on);
        }
    }
}

/// Shows the tightest limit of each account when hovering the tray icon.
pub fn update_tooltip(app: &AppHandle) {
    let text = {
        let cfg = app.state.config.lock().unwrap();
        let snaps = app.state.snapshots.lock().unwrap();
        let lines = cfg.accounts
            .iter()
            .filter_map(|a| {
                let s = snaps.get(&a.id)?;
                let Some(usage) = &s.usage else { return Some(format!("{}: needs attention", a.label)) };
                let pct_left = usage
                    .meters
                    .iter()
                    .filter_map(|m| m.percent_used.map(|p| 100.0 - p))
                    .fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |a| a.min(v))));
                if let Some(p) = pct_left {
                    return Some(format!("{}: {:.0}% left", a.label, p));
                }
                let m = usage.meters.first()?;
                let v = m.remaining.or(m.used)?;
                let left = m.remaining.is_some();
                Some(match m.unit {
                    Unit::Count => format!("{}: {v:.0} {}", a.label, if left { "left" } else { "used" }),
                    unit => {
                        let sym = if unit == Unit::Cny { "¥" } else { "$" };
                        format!("{}: {sym}{v:.2} {}", a.label, if left { "left" } else { "spent" })
                    }
                })
            });
        tooltip(lines)
    };
    app.emit(Event::Tooltip(text));
}

/// Stop formatting accounts once the tray's text limit is reached.
fn tooltip(lines: impl Iterator<Item = String>) -> String {
    let mut text = String::with_capacity(128);
    for line in lines {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&line);
        if text.len() > 120 && text.chars().count() > 120 {
            text.truncate(text.char_indices().nth(117).unwrap().0);
            text.push('…');
            break;
        }
    }
    if text.is_empty() { text.push_str("Quota"); }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_only_formats_visible_lines_and_respects_unicode() {
        assert_eq!(tooltip(std::iter::empty()), "Quota");
        assert_eq!(tooltip(["A".into(), "B".into()].into_iter()), "A\nB");
        assert_eq!(tooltip(std::iter::once("é".repeat(120))), "é".repeat(120));
        let mut lines = (0..100).map(|_| "é".repeat(60));
        assert_eq!(tooltip(&mut lines), format!("{}\n{}…", "é".repeat(60), "é".repeat(56)));
        assert_eq!(lines.len(), 98);
    }
}
