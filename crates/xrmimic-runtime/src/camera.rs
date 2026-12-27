//! A webcam as the passthrough backdrop: Media Foundation's source reader on
//! a thread of its own, keeping the newest frame (BGRA, rows top down) for
//! the headset window to upload.
//!
//! XRMIMIC_PASSTHROUGH_CAMERA picks the camera: unset = the first one (none
//! in automation, see `settings::automated`), a number = that index, `off` =
//! none (the simulated room only), any other text = the first camera whose name
//! contains it (ignoring case).
//! XRMIMIC_PASSTHROUGH_VIDEO=<file> plays a video file instead, in a loop at
//! its own speed (any format Media Foundation reads: MP4, MOV, WMV, ...).

use crate::shared::Mutex;
use crate::xlog;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// Where pictures come from: Media Foundation on Windows; Linux has no
// camera yet (the simulated room only).
#[cfg(windows)]
mod mf;
#[cfg(windows)]
use mf as platform;
#[cfg(not(windows))]
mod platform {
    use super::{Choice, State};
    use crate::shared::Mutex;
    use std::sync::atomic::AtomicBool;

    pub fn run(_choice: &Choice, _stop: &AtomicBool, _state: &Mutex<State>) -> Result<(), String> {
        Err("passthrough cameras are not supported on this platform".into())
    }
}

/// Which camera XRMIMIC_PASSTHROUGH_CAMERA asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Off,
    /// A video file, played in a loop.
    Video(std::path::PathBuf),
    First,
    Index(usize),
    Name(String),
}

pub fn choice() -> Choice {
    if let Some(v) = std::env::var_os("XRMIMIC_PASSTHROUGH_VIDEO").filter(|v| !v.is_empty()) {
        return Choice::Video(v.into());
    }
    camera(&std::env::var("XRMIMIC_PASSTHROUGH_CAMERA").unwrap_or_default(), crate::settings::automated())
}

fn camera(v: &str, automated: bool) -> Choice {
    let v = v.trim();
    if v.is_empty() {
        // A test's pictures must not depend on what is in front of this PC.
        if automated {
            Choice::Off
        } else {
            Choice::First
        }
    } else if v.eq_ignore_ascii_case("off") {
        Choice::Off
    } else if let Ok(i) = v.parse() {
        Choice::Index(i)
    } else {
        Choice::Name(v.to_string())
    }
}

/// One camera picture: rows top down, B, G, R, 255.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) name: Option<String>,
    pub(crate) failed: Option<String>,
    pub(crate) frame: Option<Frame>,
    pub(crate) seq: u64,
}

/// An open (or opening) camera. Dropping it closes the camera: its thread
/// stops after the frame it is waiting for.
pub struct Camera {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Camera {
    pub fn open(choice: Choice) -> Camera {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(State::default()));
        let (s, st) = (stop.clone(), state.clone());
        let spawned = std::thread::Builder::new().name("xrmimic-camera".into()).spawn(move || {
            let r = platform::run(&choice, &s, &st);
            let name = st.lock().unwrap().name.clone();
            match (r, name) {
                (Err(e), None) => {
                    xlog!("passthrough camera not opened, using the simulated room: {e}");
                    st.lock().unwrap().failed = Some(e);
                }
                (Err(e), Some(n)) => {
                    xlog!("passthrough camera \"{n}\" failed, using the simulated room: {e}");
                    let mut g = st.lock().unwrap();
                    g.failed = Some(e);
                    g.name = None;
                }
                (Ok(()), Some(n)) => xlog!("passthrough camera \"{n}\" closed"),
                (Ok(()), None) => {}
            }
        });
        let thread = match spawned {
            Ok(t) => Some(t),
            Err(e) => {
                state.lock().unwrap().failed = Some(format!("no camera thread: {e}"));
                None
            }
        };
        Camera { stop, state, thread }
    }

    /// The camera's name once it delivers pictures.
    pub fn name(&self) -> Option<String> {
        let s = self.state.lock().unwrap();
        if s.seq > 0 {
            s.name.clone()
        } else {
            None
        }
    }

    pub fn failed(&self) -> bool {
        self.state.lock().unwrap().failed.is_some()
    }

    /// The newest picture, if there is one the caller has not had (`seen`).
    pub fn take_frame(&self, seen: &mut u64) -> Option<Frame> {
        let mut s = self.state.lock().unwrap();
        if s.seq == *seen {
            return None;
        }
        *seen = s.seq;
        s.frame.take()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Let the thread let go of the camera (it ends after the frame it
        // waits for), but do not hang the window on a stuck one.
        let Some(t) = self.thread.take() else { return };
        let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while !t.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if t.is_finished() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_opens_only_a_camera_it_names() {
        assert_eq!(camera("", false), Choice::First);
        assert_eq!(camera("", true), Choice::Off);
        assert_eq!(camera("0", true), Choice::Index(0));
        assert_eq!(camera("OFF", false), Choice::Off);
        assert_eq!(camera("Brio", true), Choice::Name("Brio".into()));
    }
}
