//! The "headset": the headset window (crate::winloop), as each session
//! starts and stops it.
//!
//! Windows: the window is always there (hidden with XRMIMIC_HIDDEN=1, its
//! frames still drawn for the control API's pictures); XRMIMIC_WINDOW=d3d11
//! is the old Direct3D 11 window (crate::window).
//!
//! Linux: the window when there is a display, else none. Without a window
//! the simulated user's thread (started by crate::headset) still moves the
//! head and controllers; the test hooks (`XRMIMIC_TEST_*`) and the control
//! API drive it.

use crate::shared::Shared;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use xrmimic_core::sim::SimState;

enum Shown {
    Loop(crate::winloop::Window),
    #[cfg(windows)]
    D3d11(crate::window::Window),
    #[cfg(not(windows))]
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
        let shown = if crate::window::d3d11() {
            Shown::D3d11(crate::window::Window::spawn(luid, sim, shared.clone()))
        } else {
            Shown::Loop(crate::winloop::Window::spawn(luid, sim, shared.clone()))
        };
        // With the frame hub only: crate::vk::hub::wanted.
        #[cfg(not(windows))]
        let shown = if crate::vk::hub::wanted() {
            Shown::Loop(crate::winloop::Window::spawn(luid, sim, shared.clone()))
        } else {
            crate::xlog!("headless headset (no display, or XRMIMIC_HIDDEN)");
            Shown::None
        };
        Window { shared, shown }
    }

    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        match self.shown {
            Shown::Loop(w) => w.stop(),
            #[cfg(windows)]
            Shown::D3d11(w) => w.stop(),
            #[cfg(not(windows))]
            Shown::None => {}
        }
    }
}
