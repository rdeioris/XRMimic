//! The "headset" on Linux: the headset window when there is a display
//! (crate::winloop), else none. Without a window the simulated user's thread
//! (started by crate::headset) still moves the head and controllers; the test
//! hooks (`XRMIMIC_TEST_*`) and the control API drive it.

use crate::shared::Shared;
use crate::xlog;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use xrmimic_core::sim::SimState;

pub struct Window {
    shared: Arc<Shared>,
    shown: Option<crate::winloop::Window>,
}

impl Window {
    /// The window, where a display is there and the headset is not hidden
    /// (when the frame hub runs: crate::vk::hub::wanted).
    pub fn spawn(_luid: (u32, i32), sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> Window {
        let shown = if crate::vk::hub::wanted() {
            Some(crate::winloop::Window::spawn(sim, shared.clone()))
        } else {
            xlog!("headless headset (no display, or XRMIMIC_HIDDEN)");
            None
        };
        Window { shared, shown }
    }

    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.shown {
            w.stop();
        }
    }
}
