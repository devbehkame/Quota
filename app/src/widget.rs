//! The taskbar widget: a tiny borderless, always-on-top strip that sits on the
//! Windows taskbar next to the clock and shows up to eight accounts as
//! "icon + percentage". Windows 11 no longer lets apps embed into the taskbar, so
//! the strip floats over it, re-docks when the taskbar moves, steps aside for
//! full-screen apps, and can be dragged anywhere.
//!
//! This file decides what the strip shows and where it goes; `ui::strip` draws it.

#[cfg(windows)]
use std::sync::Mutex;

use usage_core::{ProviderKind, Snapshot};

use crate::app::{AppHandle, Event};
use crate::commands::{self, AccountView};
use crate::config::WidgetSlot;

/// Gap between the widget and the clock / notification area, in physical pixels.
#[cfg_attr(not(windows), allow(dead_code))]
const GAP: i32 = 8;

#[cfg(windows)]
#[derive(Default)]
pub struct WidgetState {
    /// Where the taskbar's own buttons are, refreshed while the widget is open.
    layout: Mutex<Option<TaskbarLayout>>,
}

/// Decides when to read the taskbar's buttons again. That takes Explorer some
/// 25 ms of work each time, so it's done when an app's window came or went, or
/// the taskbar itself changed, and only now and then otherwise.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
pub struct ScanPacer {
    bar: Option<Rect>,
    /// Checks since the last scan.
    since: u32,
    /// Scans still to do for the last change: a button can appear after its window.
    left: u32,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl ScanPacer {
    /// Checks between scans while windows keep coming and going (3 seconds).
    const BUSY: u32 = 2;
    /// Checks between scans otherwise (30 seconds), for what no event tells of,
    /// such as an app being pinned.
    const IDLE: u32 = 20;

    /// Called every 1.5 seconds with where the taskbar (or its tray) is, and
    /// whether windows changed since the last call.
    pub fn due(&mut self, bar: Option<Rect>, windows_changed: bool) -> bool {
        self.since += 1;
        let moved = std::mem::replace(&mut self.bar, bar) != bar;
        if windows_changed || moved {
            self.left = 2;
        }
        let due = moved || self.since >= if self.left > 0 { Self::BUSY } else { Self::IDLE };
        if due {
            self.since = 0;
            self.left = self.left.saturating_sub(1);
        }
        due
    }

    /// The last scan found the buttons moved: they may still be moving.
    pub fn moved(&mut self) {
        self.left = self.left.max(1);
    }
}

/// Opens or closes the widget to match Settings, and tells it to redraw.
pub fn sync(app: &AppHandle) {
    app.emit(Event::WidgetSync);
}

/// Asks the widget to reload what it shows (accounts or slots changed).
pub fn notify(app: &AppHandle) {
    app.emit(Event::WidgetReload);
}

#[derive(Clone)]
pub struct WidgetItem {
    pub account_id: String,
    pub kind: ProviderKind,
    pub label: String,
    /// The gauge to show; `None` = the tightest one.
    pub meter: Option<String>,
}

pub struct WidgetView {
    pub items: Vec<WidgetItem>,
    pub snapshots: Vec<Snapshot>,
    /// Show the weekly bar under each slot.
    pub weekly_bar: bool,
    /// Show the details card on hover (otherwise on click).
    pub hover_card: bool,
}

fn widget_items(accounts: &[usage_core::Account], slots: &[WidgetSlot], profiles: &[AccountView]) -> Vec<WidgetItem> {
    slots.iter().filter_map(|slot| {
        let source = accounts.iter().find(|a| a.id == slot.account_id)?;
        let follow = slot.follow_active == Some(true)
            && profiles.iter().any(|p| p.account.id == source.id && !p.has_secret);
        let account = profiles.iter()
            .find(|p| follow && p.account.kind == source.kind && p.profile_active)
            .map_or(source, |p| &p.account);
        Some(WidgetItem {
            account_id: account.id.clone(),
            kind: account.kind,
            label: account.label.clone(),
            meter: slot.meter.clone(),
        })
    }).collect()
}

/// Resolve the active folders on startup and on each successful switch.
pub async fn widget_state(app: AppHandle) -> WidgetView {
    let state = &app.state;
    let (accounts, settings) = {
        let cfg = state.config.lock().unwrap();
        (cfg.accounts.clone(), cfg.settings.widget.clone())
    };
    let followed: Vec<_> = settings.slots.iter()
        .filter(|slot| slot.follow_active == Some(true))
        .filter_map(|slot| accounts.iter().find(|a| a.id == slot.account_id).map(|a| a.kind))
        .collect();
    let profiles: Vec<_> = accounts.iter()
        .filter(|a| followed.contains(&a.kind) && crate::profiles::cli(a.kind).is_some())
        .cloned().map(commands::view).collect();
    let items = widget_items(&accounts, &settings.slots, &profiles);
    let snapshots = {
        let snaps = state.snapshots.lock().unwrap();
        items.iter().filter_map(|i| snaps.get(&i.account_id).cloned()).collect()
    };
    WidgetView {
        items, snapshots, weekly_bar: settings.weekly_bar, hover_card: settings.hover_card,
    }
}

/// Forgets a dragged position and docks the widget next to the clock again.
pub fn reset_position(app: &AppHandle) -> Result<(), String> {
    save_position(app, None)?;
    #[cfg(windows)]
    win::windows_changed();
    app.emit(Event::WidgetDock);
    Ok(())
}

/// Remembers where the user dragged the widget (`None` docks it).
pub fn save_position(app: &AppHandle, pos: Option<(i32, i32)>) -> Result<(), String> {
    let mut cfg = app.state.config.lock().unwrap();
    cfg.widget_position = pos;
    app.state.persist(&cfg)
}

pub fn saved_position(app: &AppHandle) -> Option<(i32, i32)> {
    app.state.config.lock().unwrap().widget_position
}

/// Whether the widget sits on the taskbar, and not where the user dragged it.
#[cfg(windows)]
pub fn docked(app: &AppHandle) -> bool {
    !saved_position(app).is_some_and(|(x, y)| win::on_screen(x, y))
}

/// Where a widget of `size` belongs: where the user left it, or beside the clock.
#[cfg(windows)]
pub fn position(app: &AppHandle, size: (i32, i32)) -> (i32, i32) {
    let docked = || {
        let layout = app.widget.layout.lock().unwrap().clone().or_else(win::basic_layout)?;
        Some(dock_layout(&layout, size))
    };
    saved_position(app)
        .filter(|&(x, y)| win::on_screen(x, y))
        .or_else(docked)
        .or_else(|| win::monitor_at((0, 0)).map(|screen| fallback_position(screen, size)))
        .unwrap_or((100, 100))
}

/// Bottom-right corner of the main screen, above where a taskbar would be.
pub fn fallback_position((_, _, right, bottom): Rect, (w, h): (i32, i32)) -> (i32, i32) {
    (right - w - 24, bottom - h - 64)
}

/// Re-reads where the taskbar buttons are; true if that moved. Slow (UI
/// Automation), so call it on a worker thread.
#[cfg(windows)]
pub fn rescan_layout(app: &AppHandle) -> bool {
    let Some(layout) = win::full_layout() else { return false };
    let mut current = app.widget.layout.lock().unwrap();
    let changed = current.as_ref() != Some(&layout);
    *current = Some(layout);
    changed
}

/// Above the hovered item (or below it when there's no room), kept on screen.
/// All in the same pixels; `item_x` is the item's left edge on screen.
pub fn card_position(widget: Rect, item_x: i32, (w, h): (i32, i32), screen: Option<Rect>) -> (i32, i32) {
    let (_, top, _, bottom) = widget;
    let mut x = item_x;
    let mut y = top - h - GAP;
    if let Some((left, screen_top, right, _)) = screen {
        if y < screen_top {
            y = bottom + GAP;
        }
        x = x.min(right - w - GAP).max(left + GAP);
    }
    (x, y)
}

/// Rect as (left, top, right, bottom).
pub type Rect = (i32, i32, i32, i32);

/// The taskbar, its notification area, and the spans its own buttons cover
/// (Start, search, pinned and running apps) along its length.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskbarLayout {
    pub bar: Rect,
    pub tray: Option<Rect>,
    pub occupied: Vec<(i32, i32)>,
    pub at_top: bool,
}

/// Where the widget goes: in the free taskbar space closest to the clock, so it
/// never covers app buttons. If the taskbar is full, it floats just above (or
/// below, for a top taskbar) the clock instead.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn dock_layout(l: &TaskbarLayout, (w, h): (i32, i32)) -> (i32, i32) {
    let (bl, bt, br, bb) = l.bar;
    let horizontal = (br - bl) >= (bb - bt);
    if !horizontal {
        let anchor = l.tray.map(|tr| tr.1).filter(|y| *y > bt && *y <= bb).unwrap_or(bb - 260);
        return (bl + ((br - bl) - w) / 2, anchor - h - GAP);
    }
    let end = l.tray.map(|tr| tr.0).filter(|x| *x > bl && *x <= br).unwrap_or(br - 260);
    let y = bt + ((bb - bt) - h) / 2;

    // Free intervals between bar start and the tray, after removing button spans.
    let mut spans: Vec<(i32, i32)> =
        l.occupied.iter().map(|&(a, b)| (a.max(bl), b.min(end))).filter(|(a, b)| b > a).collect();
    spans.sort();
    let mut free = Vec::new();
    let mut cursor = bl;
    for (a, b) in spans {
        if a > cursor {
            free.push((cursor, a));
        }
        cursor = cursor.max(b);
    }
    if end > cursor {
        free.push((cursor, end));
    }
    // Prefer the gap nearest the clock.
    if let Some(&(_, right)) = free.iter().rev().find(|(a, b)| b - a >= w + 2 * GAP) {
        return (right - GAP - w, y);
    }
    let y_float = if l.at_top { bb + GAP } else { bt - h - GAP };
    (end - w - GAP, y_float)
}

#[cfg(windows)]
pub use win::light_taskbar;

#[cfg(not(windows))]
pub fn light_taskbar() -> bool {
    false
}

#[cfg(windows)]
pub mod win {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        MONITOR_DEFAULTTOPRIMARY,
    };
    use windows_sys::Win32::System::SystemServices::MK_LBUTTON;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows_sys::Win32::UI::Shell::{
        DefSubclassProc, RemoveWindowSubclass, SHQueryUserNotificationState, SetWindowSubclass, QUNS_BUSY,
        QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EnumWindows, FindWindowExW, FindWindowW, GetAncestor, GetClassNameW, GetCursorPos,
        GetDesktopWindow, GetForegroundWindow, GetWindow,
        GetWindowLongPtrW, GetWindowRect, IsWindow, IsWindowVisible, MsgWaitForMultipleObjects, PeekMessageW,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_HIDE,
        EVENT_OBJECT_REORDER, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, GA_ROOT,
        GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, GW_OWNER, HWND_TOPMOST, MA_NOACTIVATE, MSG, PM_REMOVE,
        QS_ALLINPUT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
        SWP_SHOWWINDOW, SW_HIDE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_RBUTTONUP,
        WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

    use super::Rect;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn rect_of(hwnd: HWND) -> Option<Rect> {
        // SAFETY: `hwnd` is a window handle; GetWindowRect only writes into `r`.
        unsafe {
            let mut r: RECT = zeroed();
            (GetWindowRect(hwnd, &mut r) != 0).then_some((r.left, r.top, r.right, r.bottom))
        }
    }

    pub struct Taskbar {
        pub bar: Rect,
        pub tray: Option<Rect>,
    }

    /// The primary taskbar and its notification area (clock, tray icons).
    pub fn taskbar() -> Option<Taskbar> {
        // SAFETY: plain window lookups with valid, NUL-terminated class names.
        unsafe {
            let bar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
            if bar.is_null() {
                return None;
            }
            let tray = FindWindowExW(bar, null_mut(), wide("TrayNotifyWnd").as_ptr(), null());
            Some(Taskbar { bar: rect_of(bar)?, tray: if tray.is_null() { None } else { rect_of(tray) } })
        }
    }

    fn monitor_rect(monitor: HMONITOR) -> Option<Rect> {
        // SAFETY: read-only monitor query with a correctly sized MONITORINFO.
        unsafe {
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            (GetMonitorInfoW(monitor, &mut mi) != 0)
                .then_some((mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom))
        }
    }

    /// The screen a window is (mostly) on.
    pub fn monitor_of(hwnd: HWND) -> Option<Rect> {
        // SAFETY: read-only query; a stale handle gives the nearest screen.
        monitor_rect(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
    }

    /// The screen at a point, or the main one.
    pub fn monitor_at((x, y): (i32, i32)) -> Option<Rect> {
        // SAFETY: read-only query.
        monitor_rect(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY) })
    }

    /// Whether a widget placed here would be visible.
    pub fn on_screen(x: i32, y: i32) -> bool {
        monitor_at((x, y)).is_some_and(|(l, t, r, b)| x >= l && y >= t && x < r - 8 && y < b - 8)
    }

    fn bar_hwnd() -> Option<HWND> {
        // SAFETY: plain window lookup with a NUL-terminated class name.
        let bar = unsafe { FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()) };
        (!bar.is_null()).then_some(bar)
    }

    /// Taskbar and tray only (cheap; used until the button scan has run).
    pub fn basic_layout() -> Option<super::TaskbarLayout> {
        let tb = taskbar()?;
        let at_top = bar_hwnd().and_then(monitor_of).is_some_and(|m| tb.bar.1 <= m.1 + 2);
        Some(super::TaskbarLayout { bar: tb.bar, tray: tb.tray, occupied: Vec::new(), at_top })
    }

    /// Taskbar plus the spans covered by its buttons, read through UI Automation.
    pub fn full_layout() -> Option<super::TaskbarLayout> {
        let mut layout = basic_layout()?;
        let buttons = uia::buttons(bar_hwnd()?).unwrap_or_default();
        // Without a TrayNotifyWnd (Windows 11), the tray starts at its first button.
        if layout.tray.is_none() {
            layout.tray = buttons
                .iter()
                .filter(|(class, _)| class.starts_with("SystemTray."))
                .map(|(_, r)| *r)
                .min_by_key(|r| r.0);
        }
        let tray_left = layout.tray.map(|t| t.0).unwrap_or(i32::MAX);
        let (bl, bt, br, bb) = layout.bar;
        let horizontal = (br - bl) >= (bb - bt);
        layout.occupied = buttons
            .iter()
            .filter(|(class, r)| !class.starts_with("SystemTray.") && r.2 > r.0 && r.0 < tray_left)
            .map(|(_, r)| if horizontal { (r.0, r.2) } else { (r.1, r.3) })
            .collect();
        layout.occupied.sort();
        layout.occupied.dedup();
        Some(layout)
    }

    mod uia {
        use windows::core::Result;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
        use windows::Win32::System::Variant::{VARIANT, VT_I4};
        use windows::Win32::UI::Accessibility::{
            CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
        };

        use super::super::Rect;

        /// (class name, rect) of every button on the taskbar.
        pub fn buttons(bar: windows_sys::Win32::Foundation::HWND) -> Result<Vec<(String, Rect)>> {
            // SAFETY: standard COM/UI Automation calls on a worker thread; every
            // interface is reference-counted and released when dropped.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                let root = uia.ElementFromHandle(HWND(bar))?;
                // A plain integer VARIANT (no resources to free) holding the Button control type.
                let mut button = VARIANT::default();
                (*button.Anonymous.Anonymous).vt = VT_I4;
                (*button.Anonymous.Anonymous).Anonymous.lVal = UIA_ButtonControlTypeId.0;
                let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &button)?;
                let all = root.FindAll(TreeScope_Descendants, &cond)?;
                let mut out = Vec::new();
                for i in 0..all.Length()? {
                    let Ok(el) = all.GetElement(i) else { continue };
                    let (Ok(r), class) = (el.CurrentBoundingRectangle(), el.CurrentClassName().map(|b| b.to_string()))
                    else {
                        continue;
                    };
                    out.push((class.unwrap_or_default(), (r.left, r.top, r.right, r.bottom)));
                }
                Ok(out)
            }
        }
    }

    /// Turns a new window into a bare strip: no frame, no Alt+Tab entry, and
    /// clicking it doesn't steal focus from what you're doing.
    pub fn make_tool_window(h: HWND) {
        // SAFETY: `h` is our own top-level window, on this thread.
        unsafe {
            let visible = GetWindowLongPtrW(h, GWL_STYLE) & WS_VISIBLE as isize;
            SetWindowLongPtrW(h, GWL_STYLE, WS_POPUP as isize | visible);
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) & !(WS_EX_APPWINDOW as isize);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST) as isize);
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            SetWindowPos(h, null_mut(), 0, 0, 0, 0, keep);
            SetWindowSubclass(h, Some(on_message), 1, 0);
        }
    }

    /// Lets the strip be dragged: press, move a few pixels, release.
    pub fn make_draggable(h: HWND, app: crate::app::AppHandle) {
        STRIP.with(|s| *s.borrow_mut() = Some(Strip { hwnd: h as isize, app, press: None, dragging: false }));
    }

    /// The draggable strip. Only the main thread, which owns the window, touches it.
    struct Strip {
        hwnd: isize,
        app: crate::app::AppHandle,
        /// Where the pointer went down, and the window's corner at that moment.
        press: Option<(POINT, (i32, i32))>,
        dragging: bool,
    }

    thread_local! {
        static STRIP: std::cell::RefCell<Option<Strip>> = const { std::cell::RefCell::new(None) };
    }

    /// What a mouse message means for the strip.
    enum Act {
        Pass,
        Swallow,
        Move(i32, i32),
        Drop,
        Menu(crate::app::AppHandle),
    }

    fn strip_message(h: HWND, message: u32, wparam: WPARAM) -> Act {
        STRIP.with(|s| {
            let Ok(mut slot) = s.try_borrow_mut() else { return Act::Pass };
            let Some(strip) = slot.as_mut().filter(|s| s.hwnd == h as isize) else { return Act::Pass };
            match message {
                WM_LBUTTONDOWN => {
                    strip.dragging = false;
                    strip.press = cursor().zip(rect_of(h)).map(|(at, r)| (at, (r.0, r.1)));
                    Act::Pass
                }
                WM_MOUSEMOVE => {
                    let (Some((from, corner)), Some(at)) = (strip.press, cursor()) else { return Act::Pass };
                    if wparam & MK_LBUTTON as usize == 0 {
                        // The release went to another window.
                        strip.press = None;
                        return if std::mem::take(&mut strip.dragging) { Act::Drop } else { Act::Pass };
                    }
                    let (dx, dy) = (at.x - from.x, at.y - from.y);
                    if !strip.dragging {
                        if dx * dx + dy * dy <= 16 {
                            return Act::Pass;
                        }
                        strip.dragging = true;
                        strip.app.emit(crate::app::Event::WidgetDragged(None));
                    }
                    Act::Move(corner.0 + dx, corner.1 + dy)
                }
                WM_LBUTTONUP => {
                    strip.press = None;
                    if std::mem::take(&mut strip.dragging) { Act::Drop } else { Act::Pass }
                }
                // Another window took the mouse (Alt+Tab, a lock screen).
                WM_CAPTURECHANGED => {
                    strip.press = None;
                    if std::mem::take(&mut strip.dragging) { Act::Drop } else { Act::Pass }
                }
                WM_RBUTTONUP => Act::Menu(strip.app.clone()),
                _ if strip.dragging && message == WM_MOUSELEAVE => Act::Swallow,
                _ => Act::Pass,
            }
        })
    }

    unsafe extern "system" fn on_message(
        h: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE as LRESULT;
        }
        if message == WM_NCDESTROY {
            STRIP.with(|s| {
                if let Ok(mut s) = s.try_borrow_mut() {
                    if s.as_ref().is_some_and(|s| s.hwnd == h as isize) {
                        *s = None;
                    }
                }
            });
            RemoveWindowSubclass(h, Some(on_message), 1);
            return DefSubclassProc(h, message, wparam, lparam);
        }
        match strip_message(h, message, wparam) {
            Act::Pass => DefSubclassProc(h, message, wparam, lparam),
            Act::Swallow => 0,
            Act::Move(x, y) => {
                SetWindowPos(h, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
                0
            }
            Act::Menu(app) => {
                let done = DefSubclassProc(h, message, wparam, lparam);
                app.emit(crate::app::Event::HideCard);
                crate::tray::widget_menu(h as isize);
                done
            }
            // The end of a drag isn't a click, so the interface only hears that the button went up elsewhere.
            Act::Drop => {
                if let Some((x, y, ..)) = rect_of(h) {
                    STRIP.with(|s| {
                        if let Some(s) = s.borrow().as_ref() {
                            s.app.emit(crate::app::Event::WidgetDragged(Some((x, y))));
                        }
                    });
                }
                if message == WM_LBUTTONUP {
                    let outside = (-1i32 as u32 as isize) & 0xffff_ffff;
                    return DefSubclassProc(h, message, wparam, outside);
                }
                DefSubclassProc(h, message, wparam, lparam)
            }
        }
    }

    pub fn cursor() -> Option<POINT> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: writes one POINT.
        (unsafe { GetCursorPos(&mut p) } != 0).then_some(p)
    }

    /// Whether the mouse pointer is over any of these windows right now.
    pub fn pointer_over(windows: &[HWND]) -> bool {
        let Some(p) = cursor() else { return true };
        windows.iter().any(|&h| {
            // A stale handle isn't visible.
            visible(h) && rect_of(h).is_some_and(|(l, t, r, b)| p.x >= l && p.y >= t && p.x < r && p.y < b)
        })
    }

    pub fn visible(h: HWND) -> bool {
        // SAFETY: plain query.
        unsafe { IsWindowVisible(h) != 0 }
    }

    /// Moves and resizes in a single call (separate ones flash on the taskbar),
    /// without changing focus; with `show`, also brings it up in front.
    pub fn set_bounds(h: HWND, (x, y): (i32, i32), (w, ht): (i32, i32), show: bool) {
        let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        if show {
            flags |= SWP_SHOWWINDOW;
        }
        // SAFETY: `h` is our own window.
        unsafe {
            SetWindowPos(h, HWND_TOPMOST, x, y, w, ht, flags);
        }
    }

    pub fn hide(h: HWND) {
        // SAFETY: `h` is our own window.
        unsafe {
            ShowWindow(h, SW_HIDE);
        }
    }

    /// Puts the widget back above the taskbar (which raises itself when clicked).
    pub fn raise(h: HWND) {
        // SAFETY: `h` is our own window; flags keep position, size and focus unchanged.
        unsafe {
            SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        }
    }

    /// How often the stacking order is checked without being told of a change, in ms.
    const GUARD_EVERY: u32 = 500;

    /// Whether the taskbar is currently stacked above `own` (Windows 11 lifts it
    /// to the front when you hover or click it).
    fn taskbar_above(own: HWND) -> bool {
        let Some(bar) = bar_hwnd() else { return false };
        let mut h = own;
        // SAFETY: GetWindow only reads the window list; a stale handle returns null.
        for _ in 0..1024 {
            h = unsafe { GetWindow(h, GW_HWNDPREV) };
            if h.is_null() {
                return false;
            }
            if h == bar {
                return true;
            }
        }
        false
    }

    thread_local! {
        /// The widget this thread guards (the hook callback has no user data).
        static GUARDED: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    }

    fn restore_if_covered(h: HWND) {
        // SAFETY: plain queries on our own window handle.
        if unsafe { IsWindowVisible(h) } != 0 && taskbar_above(h) {
            raise(h);
        }
    }

    /// An app's window came or went, so the taskbar's buttons may have moved.
    static WINDOWS_CHANGED: AtomicBool = AtomicBool::new(true);

    /// For Quota's own windows, which the hooks below leave out.
    pub fn windows_changed() {
        WINDOWS_CHANGED.store(true, Ordering::Relaxed);
    }

    /// Whether any did since the last call.
    pub fn take_windows_changed() -> bool {
        WINDOWS_CHANGED.swap(false, Ordering::Relaxed)
    }

    thread_local! {
        /// The windows with a taskbar button. By the time the hook hears that one
        /// closed, it's too late to ask Windows what kind it was.
        static ON_TASKBAR: std::cell::RefCell<std::collections::HashSet<isize>> = Default::default();
    }

    /// The taskbar's own rule: visible, top-level, and neither owned nor a tool
    /// window, unless it asks for a button.
    fn has_button(h: HWND) -> bool {
        // SAFETY: plain queries; a stale handle answers "no".
        unsafe {
            if IsWindowVisible(h) == 0 || GetAncestor(h, GA_ROOT) != h {
                return false;
            }
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            ex & WS_EX_APPWINDOW != 0
                || (ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0 && GetWindow(h, GW_OWNER).is_null())
        }
    }

    unsafe extern "system" fn note_window(h: HWND, _: LPARAM) -> i32 {
        if has_button(h) {
            ON_TASKBAR.with(|w| w.borrow_mut().insert(h as isize));
        }
        1
    }

    fn track_window(event: u32, h: HWND) {
        let changed = match event {
            EVENT_OBJECT_SHOW => has_button(h) && ON_TASKBAR.with(|w| w.borrow_mut().insert(h as isize)),
            EVENT_OBJECT_HIDE => ON_TASKBAR.with(|w| w.borrow_mut().remove(&(h as isize))),
            // Store apps closing, or another virtual desktop: the window stays "visible".
            EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => has_button(h),
            _ => false,
        };
        if changed {
            windows_changed();
        }
    }

    unsafe extern "system" fn on_shell_event(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        _id_child: i32,
        _thread: u32,
        _time: u32,
    ) {
        // A change of stacking order is reported for the desktop, whatever the object.
        if event == EVENT_OBJECT_REORDER {
            if hwnd != GetDesktopWindow() {
                return;
            }
        } else if id_object == 0 {
            track_window(event, hwnd);
        }
        if id_object == 0 || event == EVENT_OBJECT_REORDER {
            let h = GUARDED.with(|g| g.get()) as HWND;
            if !h.is_null() {
                restore_if_covered(h);
            }
        }
    }

    /// Keeps the widget in front of the taskbar, which Windows 11 lifts to the
    /// front when you hover or click it (or open the tray overflow). It reacts
    /// the moment another window becomes active, shows, hides or is restacked, so
    /// the widget doesn't blink, and also checks now and then for anything those
    /// events miss. It only re-raises when the taskbar is actually above the widget.
    /// The same events tell when the taskbar's buttons need another look.
    pub fn spawn_zorder_guard(own: HWND) {
        let own = own as isize;
        std::thread::spawn(move || {
            GUARDED.with(|g| g.set(own));
            let h = own as HWND;
            // SAFETY: out-of-context WinEvent hooks call back on this thread while it
            // pumps messages below; they're removed before the thread ends.
            unsafe {
                EnumWindows(Some(note_window), 0);
                let hooks = [
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        null_mut(),
                        Some(on_shell_event),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    ),
                    SetWinEventHook(
                        EVENT_OBJECT_SHOW,
                        EVENT_OBJECT_REORDER,
                        null_mut(),
                        Some(on_shell_event),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    ),
                    SetWinEventHook(
                        EVENT_OBJECT_CLOAKED,
                        EVENT_OBJECT_UNCLOAKED,
                        null_mut(),
                        Some(on_shell_event),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    ),
                ];
                let mut msg: MSG = zeroed();
                while IsWindow(h) != 0 {
                    MsgWaitForMultipleObjects(0, null(), 0, GUARD_EVERY, QS_ALLINPUT);
                    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    restore_if_covered(h);
                }
                for hook in hooks.into_iter().filter(|k| !k.is_null()) {
                    UnhookWinEvent(hook);
                }
            }
        });
    }

    /// Whether the shell itself considers a full-screen app to be running: the
    /// same signal that makes the taskbar step aside. Shell flyouts (tray
    /// overflow, Start, Quick Settings) never count, even though some of them
    /// are invisible windows covering the whole screen.
    fn shell_reports_fullscreen() -> bool {
        let mut state = 0;
        // SAFETY: writes one integer into `state`.
        let hr = unsafe { SHQueryUserNotificationState(&mut state) };
        hr >= 0 && matches!(state, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
    }

    /// True when the foreground window fills its whole monitor (games, videos, slides).
    pub fn fullscreen_app_active(own: HWND) -> bool {
        if !shell_reports_fullscreen() {
            return false;
        }
        // SAFETY: read-only queries on the foreground window; buffers are sized correctly.
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() || fg == own {
                return false;
            }
            let mut buf = [0u16; 64];
            let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32);
            let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if matches!(
                class.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "XamlExplorerHostIslandWindow"
                    | "Windows.UI.Core.CoreWindow"
                    | "ControlCenterWindow"
                    | "Shell_InputSwitchTopLevelWindow"
                    | "TaskListThumbnailWnd"
                    | "Xaml_WindowedPopupClass"
            ) {
                return false;
            }
            let Some((l, t, r, b)) = rect_of(fg) else { return false };
            let Some(m) = monitor_of(fg) else { return false };
            l <= m.0 && t <= m.1 && r >= m.2 && b >= m.3
        }
    }

    /// Windows' "system" (taskbar) colour mode, separate from the apps mode.
    pub fn light_taskbar() -> bool {
        let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let name = wide("SystemUsesLightTheme");
        let mut value: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: reads one DWORD into `value`; `size` describes its buffer.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                &mut value as *mut u32 as *mut c_void,
                &mut size,
            )
        };
        status == ERROR_SUCCESS && value == 1
    }
}

#[cfg(test)]
mod tests {
    use super::{card_position, dock_layout, widget_items, AccountView, ScanPacer, TaskbarLayout, WidgetSlot};
    use usage_core::{Account, ProviderKind};

    fn profile(id: &str, kind: ProviderKind, active: bool) -> AccountView {
        AccountView {
            account: Account {
                id: id.into(), kind, label: id.into(), monthly_budget: None, data_path: None,
            },
            has_secret: false,
            profile_active: active,
        }
    }

    fn slot(id: &str, meter: &str, follow: bool) -> WidgetSlot {
        WidgetSlot { account_id: id.into(), meter: Some(meter.into()), follow_active: Some(follow) }
    }

    #[test]
    fn switches_move_only_following_gauges_for_the_same_provider() {
        use ProviderKind::{ClaudePlan, CodexPlan};
        let mut profiles = [
            profile("first", ClaudePlan, true), profile("second", ClaudePlan, false),
            profile("home", CodexPlan, true), profile("work", CodexPlan, false),
            profile("token", ClaudePlan, false),
        ];
        profiles[4].has_secret = true;
        let mut accounts: Vec<_> = profiles.iter().map(|p| p.account.clone()).collect();
        accounts.push(profile("other", ProviderKind::Copilot, false).account);
        let slots = [
            slot("home", "Weekly", true), slot("first", "Session", true),
            slot("first", "Weekly", true), slot("first", "Session", false),
            slot("token", "Session", true), slot("other", "Usage", true),
        ];
        profiles[0].profile_active = false;
        profiles[1].profile_active = true;
        let items = widget_items(&accounts, &slots, &profiles);
        let ids = |items: &[super::WidgetItem]| items.iter().map(|i| i.account_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&items), ["home", "second", "second", "first", "token", "other"]);
        assert_eq!(items[1].label, "second");
        assert!(items.iter().zip(&slots).all(|(item, slot)| item.meter == slot.meter));
        profiles[2].profile_active = false;
        profiles[3].profile_active = true;
        let items = widget_items(&accounts, &slots, &profiles);
        assert_eq!(ids(&items), ["work", "second", "second", "first", "token", "other"]);
        // If the selected folder isn't tracked, use the slot's saved account.
        profiles[1].profile_active = false;
        assert_eq!(ids(&widget_items(&accounts, &slots, &profiles))[1], "first");
    }

    fn layout(occupied: Vec<(i32, i32)>) -> TaskbarLayout {
        TaskbarLayout { bar: (0, 1032, 1920, 1080), tray: Some((1700, 1032, 1920, 1080)), occupied, at_top: false }
    }

    #[test]
    fn taskbar_is_scanned_when_something_changed() {
        let bar = Some((0, 1032, 1920, 1080));
        let scans = |pacer: &mut ScanPacer, checks: usize, changed: bool| {
            (0..checks).filter(|_| pacer.due(bar, changed)).count()
        };
        let mut pacer = ScanPacer::default();
        assert!(pacer.due(bar, true)); // at once at first, and again once it has settled
        assert_eq!(scans(&mut pacer, 4, false), 1);
        // Nothing happens for five minutes: every 30 seconds.
        assert_eq!(scans(&mut pacer, 200, false), 10);
        // A window opens: soon, and once more in case its button came later.
        assert!(pacer.due(bar, true));
        assert_eq!(scans(&mut pacer, 4, false), 1);
        // Windows opening all the time: never more often than every 3 seconds.
        assert_eq!(scans(&mut pacer, 40, true), 20);
        // The taskbar moved: right away.
        scans(&mut pacer, 4, false);
        assert!(pacer.due(Some((0, 0, 1920, 48)), false));
    }

    #[test]
    fn docks_left_of_tray_when_free() {
        assert_eq!(dock_layout(&layout(vec![(800, 1100)]), (150, 32)), (1700 - 150 - 8, 1032 + 8));
    }

    #[test]
    fn moves_past_app_buttons() {
        // Apps run up to x=1650: no room next to the tray, so use the gap before the apps.
        let l = layout(vec![(0, 48), (700, 1650)]);
        assert_eq!(dock_layout(&l, (150, 32)), (700 - 8 - 150, 1040));
    }

    #[test]
    fn floats_above_when_taskbar_is_full() {
        let l = layout(vec![(0, 1690)]);
        assert_eq!(dock_layout(&l, (150, 32)), (1700 - 150 - 8, 1032 - 32 - 8));
        let mut top = l.clone();
        top.bar = (0, 0, 1920, 48);
        top.tray = Some((1700, 0, 1920, 48));
        top.at_top = true;
        assert_eq!(dock_layout(&top, (150, 32)), (1700 - 150 - 8, 48 + 8));
    }

    #[test]
    fn docks_above_tray_on_vertical_taskbar() {
        let l = TaskbarLayout { bar: (0, 0, 64, 1080), tray: Some((0, 900, 64, 1080)), occupied: vec![], at_top: false };
        assert_eq!(dock_layout(&l, (60, 30)), (2, 900 - 30 - 8));
    }

    #[test]
    fn card_sits_above_its_item_and_stays_on_screen() {
        let screen = Some((0, 0, 1920, 1080));
        assert_eq!(card_position((1400, 1040, 1700, 1072), 1410, (360, 300), screen), (1410, 1040 - 300 - 8));
        assert_eq!(card_position((1700, 1040, 1900, 1072), 1800, (360, 300), screen), (1920 - 360 - 8, 732));
        // Taskbar at the top: no room above, so below.
        assert_eq!(card_position((1400, 8, 1700, 40), 1400, (360, 300), screen), (1400, 48));
    }
}
