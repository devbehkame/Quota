//! The running app: a cheap handle the backend shares, the events it sends to
//! the interface, and start-up.

use std::collections::HashMap;
use std::future::Future;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{unbounded, UnboundedSender};
use usage_core::Snapshot;

use crate::commands::AppState;
use crate::config::Settings;
use crate::updater::{UpdateStatus, UpdaterState};
use crate::{config, history, instance, refresh, rename, startup, tray, ui, updater, weekly};

/// Names the config folder and saved keys. Never change it: existing installs rely on it.
pub const ID: &str = "com.usagecheck.app";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Passed by the startup entry (and by updates that restart into the tray):
/// run in the background with just the tray icon and the widget, no window.
pub const MINIMIZED_ARG: &str = "--minimized";

/// What the backend tells the interface. Handled in order on the main thread.
pub enum Event {
    Snapshot(Snapshot),
    /// An account started (true) or finished (false) refreshing.
    Busy(String, bool),
    Update(UpdateStatus),
    Settings(Settings),
    /// Open or close the widget to match Settings, or redraw it.
    WidgetSync,
    /// The widget's accounts or slots changed.
    WidgetReload,
    /// The free taskbar space changed, or the saved position was cleared.
    WidgetDock,
    /// The widget started (None) or finished being dragged.
    WidgetDragged(Option<(i32, i32)>),
    HideCard,
    Tooltip(String),
    ShowMain,
    ToggleMain,
    Quit,
}

pub struct Inner {
    runtime: tokio::runtime::Handle,
    events: UnboundedSender<Event>,
    pub state: AppState,
    pub weeks: weekly::Weeks,
    pub history: history::History,
    pub updater: UpdaterState,
    #[cfg(windows)]
    pub widget: crate::widget::WidgetState,
    /// The main window is open, and is the one being used.
    pub main_open: AtomicBool,
    pub main_focused: AtomicBool,
}

#[derive(Clone)]
pub struct AppHandle(Arc<Inner>);

impl Deref for AppHandle {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppHandle {
    pub fn emit(&self, event: Event) {
        let _ = self.events.unbounded_send(event);
    }

    /// Runs backend work off the main thread. The result can be awaited from the interface.
    pub fn spawn<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> tokio::task::JoinHandle<T> {
        self.runtime.spawn(work)
    }

    /// Keep synchronous disk, process and credential-store access off the two async workers.
    pub fn spawn_blocking<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> tokio::task::JoinHandle<T> {
        self.runtime.spawn_blocking(work)
    }

    /// Like `spawn`, for a command that reports failure as a message.
    pub async fn call<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
    ) -> Result<T, String> {
        self.spawn(work).await.unwrap_or_else(|_| Err("Something went wrong.".into()))
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join(ID)
}

#[cfg(windows)]
pub fn local_data_dir() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join(ID))
}

pub fn run() {
    #[cfg(debug_assertions)]
    let demo = std::env::var_os("QUOTA_DEMO").is_some();
    #[cfg(not(debug_assertions))]
    let demo = false;

    let minimized = std::env::args().any(|a| a == MINIMIZED_ARG);
    // A second launch just shows the running window, unless it's the startup
    // entry finding Quota already running.
    let Some(only) = instance::claim(demo, !minimized) else { return };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("start the background runtime");

    let dir = if demo { std::env::temp_dir().join("quota-demo") } else { config_dir() };
    let config_path = dir.join("config.json");
    let (events, inbox) = unbounded();
    let app = AppHandle(Arc::new(Inner {
        runtime: runtime.handle().clone(),
        events,
        weeks: weekly::Weeks::load(dir.join("weekly.json")),
        history: history::History::load(dir.join("history.json")),
        state: AppState {
            client: usage_core::http_client(),
            config: Mutex::new(config::load(&config_path)),
            config_path,
            snapshots: Mutex::new(HashMap::new()),
            locks: Default::default(),
            pace: Default::default(),
            schedule_changed: Default::default(),
            profile: Default::default(),
        },
        updater: UpdaterState::default(),
        #[cfg(windows)]
        widget: Default::default(),
        main_open: AtomicBool::new(false),
        main_focused: AtomicBool::new(false),
    }));
    only.listen(app.clone());

    if demo {
        #[cfg(debug_assertions)]
        crate::demo::fill(&app);
    } else {
        refresh::spawn_scheduler(app.clone());
        updater::spawn(app.clone());
        rename::spawn(app.clone());
        startup::sync(&app);
    }
    tray::update_tooltip(&app);

    gpui_platform::application()
        .with_assets(ui::assets::Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx| ui::shell::start(app, inbox, !minimized, cx));
    runtime.shutdown_background();
}
