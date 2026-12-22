// Changed for Quota: see ../QUOTA.md.
use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gpui::FrameRequestSource;
use gpui_util::ResultExt;
use parking_lot::{Condvar, Mutex};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo},
    System::Performance::QueryPerformanceFrequency,
};

static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0;
    // On systems that run Windows XP or later, the function will always succeed and
    // will thus never return zero.
    unsafe { QueryPerformanceFrequency(&mut frequency).unwrap() };
    frequency as u64
});

const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666); // ~60Hz

/// How long frames keep coming after the last demand for one, so that activity
/// doesn't stop and start the vsync thread over and over.
const LINGER: Duration = Duration::from_millis(250);
/// How often an idle vsync thread still runs once, to notice a lost GPU device
/// or a window on another virtual desktop.
const IDLE_CHECK: Duration = Duration::from_secs(1);

/// Lets the vsync thread sleep while no window needs a frame.
pub(crate) static FRAME_DEMAND: FrameDemand = FrameDemand::new();

pub(crate) struct FrameDemand {
    until: Mutex<Option<Instant>>,
    raised: Condvar,
}

impl FrameDemand {
    const fn new() -> Self {
        Self {
            until: Mutex::new(None),
            raised: Condvar::new(),
        }
    }

    /// A window needs a frame.
    pub(crate) fn wake(&self) {
        self.wake_for(LINGER);
    }

    /// Windows need frames for at least this long.
    pub(crate) fn wake_for(&self, duration: Duration) {
        let end = Instant::now() + duration;
        let mut until = self.until.lock();
        if until.is_none_or(|until| until < end) {
            *until = Some(end);
            self.raised.notify_all();
        }
    }

    /// Returns at once while frames are needed, otherwise when one is or after
    /// `idle_check`.
    fn wait_for(&self, idle_check: Duration) {
        let mut until = self.until.lock();
        if until.is_none_or(|until| until <= Instant::now()) {
            *until = None;
            self.raised
                .wait_while_for(&mut until, |until| until.is_none(), idle_check);
        }
    }

    pub(crate) fn wait(&self) {
        self.wait_for(IDLE_CHECK);
    }
}

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self { interval, f }
    }

    pub(crate) fn wait_for_vsync(&self) -> FrameRequestSource {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that. This could happen during normal
        // operation for the first call after the vsync thread becomes non-idle,
        // but it shouldn't happen often.
        if !wait_succeeded || elapsed < VSYNC_INTERVAL_THRESHOLD {
            log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
            std::thread::sleep(self.interval);
            FrameRequestSource::LocalSchedule
        } else {
            FrameRequestSource::NativeCallback
        }
    }
}

fn get_dwm_interval() -> Result<Duration> {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }?;
    let interval = retrieve_duration(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND);
    // Check for interval values that are impossibly low. A 29 microsecond
    // interval was seen (from a qpcRefreshPeriod of 60).
    if interval < VSYNC_INTERVAL_THRESHOLD {
        Ok(retrieve_duration(
            timing_info.rateRefresh.uiDenominator as u64,
            timing_info.rateRefresh.uiNumerator as u64,
        ))
    } else {
        Ok(interval)
    }
}

#[inline]
fn retrieve_duration(counts: u64, ticks_per_second: u64) -> Duration {
    let ticks_per_microsecond = ticks_per_second / 1_000_000;
    Duration::from_micros(counts / ticks_per_microsecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_stop_when_idle_and_resume_on_demand() {
        let demand = std::sync::Arc::new(FrameDemand::new());
        let long = Duration::from_secs(30);

        // Idle: sleeps for the whole check interval.
        let start = Instant::now();
        demand.wait_for(Duration::from_millis(50));
        assert!(start.elapsed() >= Duration::from_millis(45));

        // Demand from another thread ends the sleep.
        let waker = demand.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            waker.wake_for(Duration::from_millis(200));
        });
        let start = Instant::now();
        demand.wait_for(long);
        assert!(start.elapsed() < Duration::from_secs(10));
        thread.join().unwrap();

        // Demand raised while the thread was busy isn't lost, and a shorter one doesn't cut it.
        demand.wake_for(Duration::from_secs(20));
        demand.wake_for(Duration::ZERO);
        let start = Instant::now();
        demand.wait_for(long);
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn successful_compositor_wait_reports_native_callback() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                true
            }),
        };

        assert_eq!(
            provider.wait_for_vsync(),
            FrameRequestSource::NativeCallback
        );
    }

    #[test]
    fn failed_compositor_wait_reports_local_schedule_even_after_threshold() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                false
            }),
        };

        assert_eq!(provider.wait_for_vsync(), FrameRequestSource::LocalSchedule);
    }
}
