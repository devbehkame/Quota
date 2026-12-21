//! One running copy per user. A second launch asks the first to show its window.

use crate::app::AppHandle;

#[cfg(windows)]
pub use win::claim;

#[cfg(windows)]
mod win {
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    use super::AppHandle;
    use crate::app::{Event, ID};

    /// Held by the running copy; `show` is signalled by later launches.
    pub struct Only {
        show: isize,
    }

    /// `None` when Quota is already running (it's asked to show its window if `show`).
    pub fn claim(demo: bool, show: bool) -> Option<Only> {
        let name = |what: &str| -> Vec<u16> {
            let suffix = if demo { "-demo" } else { "" };
            format!("Local\\{ID}-{what}{suffix}").encode_utf16().chain(Some(0)).collect()
        };
        // SAFETY: both names are NUL-terminated. The handles live as long as the process.
        unsafe {
            let event = CreateEventW(null(), 0, 0, name("show").as_ptr());
            let mutex = CreateMutexW(null(), 0, name("running").as_ptr());
            if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                if show && !event.is_null() {
                    // This process was just launched by the user, so it may hand over the foreground.
                    AllowSetForegroundWindow(ASFW_ANY);
                    SetEvent(event);
                }
                CloseHandle(event);
                CloseHandle(mutex);
                return None;
            }
            Some(Only { show: event as isize })
        }
    }

    impl Only {
        pub fn listen(self, app: AppHandle) {
            if self.show == 0 {
                return;
            }
            std::thread::spawn(move || {
                // SAFETY: the event handle stays open for the life of the process.
                while unsafe { WaitForSingleObject(self.show as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                    app.emit(Event::ShowMain);
                }
            });
        }
    }
}

#[cfg(not(windows))]
pub use unix::claim;

#[cfg(not(windows))]
mod unix {
    use std::os::unix::net::{UnixListener, UnixStream};

    use super::AppHandle;
    use crate::app::{Event, ID};

    pub struct Only(Option<UnixListener>);

    pub fn claim(demo: bool, show: bool) -> Option<Only> {
        use std::io::Write;
        let dir = dirs::runtime_dir().unwrap_or_else(crate::app::config_dir);
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{ID}{}.sock", if demo { "-demo" } else { "" }));
        if let Ok(mut running) = UnixStream::connect(&path) {
            if show {
                let _ = running.write_all(b"s");
            }
            return None;
        }
        // Nobody answered, so a socket file here was left by a crash.
        let _ = std::fs::remove_file(&path);
        Some(Only(UnixListener::bind(&path).ok()))
    }

    impl Only {
        pub fn listen(self, app: AppHandle) {
            use std::io::Read;
            let Some(listener) = self.0 else { return };
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    if matches!(stream.read(&mut [0; 1]), Ok(1)) {
                        app.emit(Event::ShowMain);
                    }
                }
            });
        }
    }
}
