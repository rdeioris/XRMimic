//! The "headset": the headset window (crate::winloop), as each session
//! starts and stops it.
//!
//! Windows: the window is always there (hidden with XRMIMIC_HIDDEN=1, its
//! frames still drawn for the control API's pictures) unless
//! XRMIMIC_WINDOW=off.
//!
//! Linux: the window when there is a display, else none. Without a window
//! the simulated user's thread (started by crate::headset) still moves the
//! head and controllers; the test hooks (`XRMIMIC_TEST_*`) and the control
//! API drive it.

use crate::shared::{Mutex, Shared};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use xrmimic_core::sim::SimState;

enum Shown {
    Loop(crate::winloop::Window),
    None,
}

pub struct Window {
    shared: Arc<Shared>,
    shown: Shown,
}

impl Window {
    /// `luid`: the app's graphics adapter (low, high part, Windows): the
    /// window opens the frames on the same one.
    pub fn spawn(luid: (u32, i32), sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> Window {
        #[cfg(windows)]
        let wanted = {
            removed_window();
            !off()
        };
        // With the frame hub only: crate::vk::hub::wanted.
        #[cfg(not(windows))]
        let wanted = crate::vk::hub::wanted();
        let shown = if wanted {
            Shown::Loop(crate::winloop::Window::spawn(luid, sim, shared.clone()))
        } else {
            crate::xlog!("headless headset (XRMIMIC_WINDOW=off; on Linux also no display, or XRMIMIC_HIDDEN)");
            #[cfg(windows)]
            crate::winloop::no_window(&shared, "XRMIMIC_WINDOW=off");
            Shown::None
        };
        Window { shared, shown }
    }

    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        match self.shown {
            Shown::Loop(w) => w.stop(),
            Shown::None => {}
        }
    }
}

/// XRMIMIC_WINDOW=off: no window at all, nothing drawn. Not for xrmimic-server
/// on Windows: its window reads the frames for the captures.
pub fn off() -> bool {
    std::env::var("XRMIMIC_WINDOW").is_ok_and(|v| v.eq_ignore_ascii_case("off"))
        && !(cfg!(windows) && crate::remote::IS_SERVER.load(Ordering::SeqCst))
}

/// XRMIMIC_WINDOW=d3d11 asked for the Direct3D 11 window, which is gone:
/// said once, and the window is the usual one.
#[cfg(windows)]
fn removed_window() {
    static SAID: std::sync::Once = std::sync::Once::new();
    if std::env::var("XRMIMIC_WINDOW").is_ok_and(|v| v.eq_ignore_ascii_case("d3d11")) {
        SAID.call_once(|| crate::xlog!("XRMIMIC_WINDOW=d3d11: the Direct3D 11 window was removed; opening the usual window"));
    }
}
