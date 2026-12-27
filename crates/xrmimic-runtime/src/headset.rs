//! The boundary between the OpenXR side of the runtime (instances, sessions,
//! spaces, actions, swapchains: api.rs, input.rs, handtrack.rs) and the
//! "headset" it simulates: the device, the simulated user, the frame clock,
//! the window. The OpenXR side asks only through this module.
//!
//! The headset runs in the app's process ([`LocalHeadset`]: the simulated
//! user's thread, the window or the headless thread, the state they share);
//! another implementation could run it in another process or on another
//! machine behind the same interface.
//!
//! Frames are not part of [`Headset`]: the session's graphics (`gfx`) own the
//! swapchains on the app's GPU and copy each frame into textures the window
//! reads ([`FrameTarget`]), which is the in-process frame transport.
//!
//! The clock: by default frames follow real time at the device's refresh
//! rate. With XRMIMIC_CLOCK=step (the frame-stepped clock) xrWaitFrame does
//! not wait, display times advance exactly one period per frame and the
//! simulated user moves exactly one period per frame, so a run is the same
//! every time and as fast as the app renders. The control API can hold
//! frames back and hand them out one by one ([`FrameGate`]).

use crate::shared::{HapticEvent, Image, Mutex, Picture, Shared, WindowRequest, WindowState};
use crate::xlog;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar};
use std::time::Duration;
use xrmimic_core::device::DeviceProfile;
use xrmimic_core::haptics::Vibration;
use xrmimic_core::math::Pose;
use xrmimic_core::sim::{ControllerInput, SessionLimit, SimState};
use xrmimic_core::timing::FrameClock;

/// The device the runtime pretends to be (the Device tab's settings; the
/// server's, when the headset runs in xrmimic-server).
pub fn device() -> DeviceProfile {
    if let Some(d) = crate::remote::connection().and_then(|c| c.device()) {
        return d;
    }
    crate::devstore::current()
}

/// Where the session's graphics put each frame for the headset to show: made
/// before the graphics, handed to them, then to [`LocalHeadset::start`].
/// Opaque to the OpenXR side.
pub type FrameTarget = Arc<Shared>;

/// How a session's headset starts.
pub struct HeadsetOptions {
    /// Shown in the window's title.
    pub app_name: String,
    /// Start with tracked hands instead of controllers (XRMIMIC_HANDS=1).
    pub hands: bool,
    /// Read the app's depth upside down at first, and whether the window may
    /// turn it over from what it sees (crate::depthwatch).
    pub depth_flip: bool,
    pub depth_flip_auto: bool,
}

/// What the OpenXR side needs from the headset, for one session.
pub trait Headset: Send {
    /// The simulated user as of now: head, controllers (poses and inputs),
    /// hands, a controller put down. A copy: the user keeps moving.
    fn user(&self) -> SimState;
    /// The user put the controllers down and uses tracked hands.
    fn hands(&self) -> bool;
    /// The interaction profile the session reports and the app's bindings in
    /// it ((binding path, action name)), for the window's Input tab.
    fn report_profile(&self, profile: &str, bound: Vec<(String, String)>);
    /// A vibration on a hand, or None to stop it. Returns whether that
    /// stopped one still playing.
    fn haptic(&self, hand: usize, vibration: Option<Vibration>) -> bool;
    /// The session's time (ns): the start of the last frame on the
    /// frame-stepped clock, else now as XrTime ([`crate::time::to_xr`]).
    fn now(&self) -> i64;
    /// Where the control API holds frames back (a headset in this process).
    fn frame_gate(&self) -> Arc<FrameGate>;
    /// Frames may be held back: xrWaitFrame runs what this returns, outside
    /// the runtime lock, before [`Headset::next_wake`].
    fn pass_gate(&self) -> Box<dyn FnOnce() + Send> {
        let gate = self.frame_gate();
        Box::new(move || gate.pass())
    }
    /// When the next frame should start (ns), after the last one at
    /// `last_wake`, all in the session's time; `on_grid` keeps to the
    /// display's fixed grid. On the frame-stepped clock this also moves the
    /// simulated user one period on, and nobody waits until then.
    fn next_wake(&mut self, last_wake: i64, now: i64, on_grid: bool) -> i64;
    /// The display's frame period (ns).
    fn period_ns(&self) -> i64;
    /// The frame-stepped clock is on (XRMIMIC_CLOCK=step, or a script).
    fn stepped(&self) -> bool;
    /// The user closed the headset: the session should stop.
    fn close_requested(&self) -> bool;
    /// Behave as if the user closed the headset (tests).
    fn request_close(&self);
    /// What the control API may do with this headset (crate::control).
    fn control(&self) -> Arc<dyn HeadsetControl>;
    /// The session's graphics copied a frame into the frame target (the
    /// app's `frame`-th, `shown` of them with a projection layer).
    fn frame_submitted(&self, _frame: u64, _shown: u64) {}
    /// The session's state changed (for the control API).
    fn report_state(&self, _state: &str, _running: bool) {}
    /// XR_EXT_dpad_binding: the dpads the app read at its last sync (hand,
    /// input, up/down/left/right/center active), for the Input tab.
    fn report_dpad(&self, _dpad: Vec<(usize, &'static str, [bool; 5])>) {}
    /// Stop the headset; returns the rest of the work (joining its threads)
    /// to do outside the runtime lock. Later calls return None.
    fn shutdown(&mut self) -> Option<Box<dyn FnOnce() + Send>>;
}

/// Frames held back or handed out: paused, xrWaitFrame waits until a frame
/// is allowed (`step`), so a test decides exactly when each frame happens.
#[derive(Default)]
pub struct FrameGate {
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Default)]
struct GateState {
    paused: bool,
    /// Frames still allowed while paused.
    allowed: u64,
    /// Open for good: shut down.
    open: bool,
    /// Frames that went through, ever.
    passed: u64,
    /// Threads waiting at the gate (an app in xrWaitFrame).
    waiting: u64,
}

impl FrameGate {
    /// Wait until a frame may start; while paused that takes one allowed frame.
    pub fn pass(&self) {
        let mut s = self.state.lock().unwrap();
        if s.paused && s.allowed == 0 && !s.open {
            s.waiting += 1;
            self.changed.notify_all();
            while s.paused && s.allowed == 0 && !s.open {
                s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            s.waiting -= 1;
        }
        if s.paused && s.allowed > 0 {
            s.allowed -= 1;
        }
        s.passed += 1;
        self.changed.notify_all();
    }

    pub fn set_paused(&self, paused: bool) {
        let mut s = self.state.lock().unwrap();
        s.paused = paused;
        if !paused {
            s.allowed = 0;
        }
        self.changed.notify_all();
    }

    /// Allow `frames` more frames while paused; how many will have passed
    /// ([`FrameGate::passed`]) once every allowed one has.
    pub fn step(&self, frames: u64) -> u64 {
        let mut s = self.state.lock().unwrap();
        // Not paused, they would come through the next pause.
        if s.paused {
            s.allowed = s.allowed.saturating_add(frames);
        }
        self.changed.notify_all();
        s.passed.saturating_add(s.allowed)
    }

    /// Allow no more frames for now; paused stays paused.
    pub fn take_back(&self) {
        self.state.lock().unwrap().allowed = 0;
    }

    /// Never wait again (the session is ending).
    pub fn open(&self) {
        self.state.lock().unwrap().open = true;
        self.changed.notify_all();
    }

    /// (paused, frames still allowed).
    pub fn status(&self) -> (bool, u64) {
        let s = self.state.lock().unwrap();
        (s.paused, s.allowed)
    }

    /// Frames are held back: none may start, so the last one ended stays
    /// the newest (once those under way have ended).
    pub fn held(&self) -> bool {
        self.status() == (true, 0)
    }

    /// The app waits at the gate for a frame (so everything it did before
    /// asking for that frame, its session's state among it, is known).
    pub fn waiting(&self) -> bool {
        self.state.lock().unwrap().waiting > 0
    }

    /// How many frames went through the gate (xrWaitFrame calls let on).
    pub fn passed(&self) -> u64 {
        self.state.lock().unwrap().passed
    }
}

/// What the control API can read and do on a headset.
pub trait HeadsetControl: Send + Sync {
    /// The simulated user as of now.
    fn user(&self) -> SimState;
    /// What the Input tab and the control API hold on each hand.
    fn held_inputs(&self) -> [ControllerInput; 2];
    /// Move and turn the head (STAGE: position in metres, yaw and pitch in radians).
    fn set_head(&self, position: Option<[f32; 3]>, yaw: Option<f32>, pitch: Option<f32>);
    /// Where the eyes look, relative to the head (radians; None: leave).
    fn set_gaze(&self, yaw: Option<f32>, pitch: Option<f32>);
    /// Lose the gaze, or find it again.
    fn set_gaze_tracked(&self, on: bool);
    /// Put the headset on or take it off (XR_EXT_user_presence).
    fn set_present(&self, on: bool);
    /// The furthest the session may go (standby, a headset menu, a loss).
    fn limit_session(&self, limit: SessionLimit);
    /// Recenter LOCAL and LOCAL_FLOOR (with `stage`, STAGE too) under the head.
    fn recenter(&self, stage: bool);
    /// What the control API holds on a hand.
    fn held_by_control(&self, hand: usize) -> ControllerInput;
    /// Replace what the control API holds on a hand.
    fn hold_input(&self, hand: usize, input: ControllerInput);
    /// Put a controller down at an aim pose (STAGE), or give it back to the head (None).
    fn place_controller(&self, hand: usize, aim: Option<Pose>);
    /// Put the controllers down (tracked hands) or pick them up.
    fn set_hands(&self, on: bool);
    fn hands(&self) -> bool;
    /// The time the haptics are stamped with ([`Shared::now`]): the start of
    /// the last frame on the frame-stepped clock, else the system clock, which
    /// [`Headset::now`] may be ahead of.
    fn now(&self) -> i64;
    /// Each hand's haptics: what plays, the last vibration, how many.
    fn haptics(&self) -> [xrmimic_core::haptics::HapticState; 2];
    /// Each hand's haptics as they came, newest last.
    fn haptic_log(&self) -> [Vec<HapticEvent>; 2];
    /// The dpads the app read at its last sync: (hand, input, up/down/left/right/center).
    fn dpad(&self) -> Vec<(usize, &'static str, [bool; 5])>;
    /// The session's states so far, in order (kept after it ends).
    fn states(&self) -> Vec<String>;
    /// Ask the window for views and interface (what is None is left).
    fn request_window(&self, ask: WindowRequest);
    /// What the window shows (None: no window has drawn yet).
    fn window_state(&self) -> Option<WindowState>;
    /// The scene's keyboard and mouse as the control API drives them: `f`
    /// presses, moves and lets go; the presses that act once come back.
    fn scene(&self, f: &mut dyn FnMut(&mut crate::sceneinput::Scene) -> Vec<crate::sceneinput::Action>) -> Vec<crate::sceneinput::Action>;
    /// The hand the keyboard drives.
    fn set_active_hand(&self, hand: usize);
    /// The eyes side by side, as the app drew them: of a frame that starts
    /// after this call, or of the last one ended while frames are held.
    fn capture_eyes(&self, timeout: Duration) -> Result<Image, String>;
    /// The headset window, drawn after this call.
    fn capture_window(&self, timeout: Duration) -> Result<Image, String>;
    /// The app's depth is read upside down, and the window may turn it over.
    fn depth_flip(&self) -> (bool, bool);
    /// Switch the frame-stepped clock on or off while the session runs.
    fn set_stepped(&self, on: bool);
    fn stepped(&self) -> bool;
    /// Behave as if the user closed the headset: the app is asked to quit.
    fn request_close(&self);
}

/// The headset in the app's process: the simulated user and its thread, the
/// window (a headless thread on Linux), sharing [`Shared`] with the session's
/// graphics, and the frame clock.
pub struct LocalHeadset {
    shared: Arc<Shared>,
    sim: Arc<Mutex<SimState>>,
    driver: Arc<crate::simthread::Driver>,
    window: Option<crate::ui::Window>,
    user_thread: Option<std::thread::JoinHandle<()>>,
    clock: FrameClock,
    control: Arc<LocalControl>,
}

/// The newest headset's control, kept when its session ends: the user stays,
/// may be changed between sessions, and is there when the app starts VR again.
static LAST: LastControl = Mutex::new(None);

/// The control of an app's newest session: its next one starts with that
/// user. (xrmimic-server serves several apps and keeps one for each.)
pub type LastControl = Mutex<Option<Arc<LocalControl>>>;

/// The app whose process this is.
pub static OWN_APP: LastControl = Mutex::new(None);

/// The user of the newest session, also once it has ended.
pub fn last_control() -> Option<Arc<dyn HeadsetControl>> {
    LAST.lock().unwrap().clone().map(|c| c as _)
}

/// The newest session's frame gate: paused, the next session's frames wait.
pub fn last_gate() -> Option<Arc<FrameGate>> {
    LAST.lock().unwrap().as_ref().map(|c| c.shared.gate.clone())
}

/// The app is gone: no session of it will start with this user any more.
pub fn forget_app(app: &LastControl) {
    let mut last = LAST.lock().unwrap();
    let app = app.lock().unwrap().take();
    if last.as_ref().zip(app.as_ref()).is_some_and(|(l, a)| Arc::ptr_eq(l, a)) {
        *last = None;
    }
}

/// Tests: the next session starts with a user of its own.
#[cfg(all(test, target_os = "linux"))]
pub fn forget_user() {
    *LAST.lock().unwrap() = None;
    *OWN_APP.lock().unwrap() = None;
}

impl LocalHeadset {
    /// The frame target for the session's graphics.
    pub fn frame_target() -> FrameTarget {
        Arc::new(Shared::default())
    }

    /// Start the headset: the simulated user at the device's eye height, or as
    /// the app's last session left them (`app`), its thread, the window on the
    /// graphics' adapter, and the frame clock at the device's refresh rate
    /// (XRMIMIC_REFRESH overrides it; XRMIMIC_CLOCK=step steps it per frame).
    /// `luid`: the graphics adapter the app renders on (low, high part).
    pub fn start(target: FrameTarget, luid: (u32, i32), options: HeadsetOptions, app: &LastControl, now: i64) -> LocalHeadset {
        let shared = target;
        // Held until the new control is in it: a request between sessions
        // reaches this one or is copied from the last.
        let mut last = LAST.lock().unwrap();
        let mut app = app.lock().unwrap();
        let before = app.clone();
        shared.hands.store(before.as_ref().map_or(options.hands, |b| b.hands()), Ordering::SeqCst);
        shared.depth_flip.store(options.depth_flip, Ordering::Relaxed);
        shared.depth_flip_auto.store(options.depth_flip_auto, Ordering::Relaxed);
        *shared.app_name.lock().unwrap() = options.app_name;
        let stepped = std::env::var("XRMIMIC_CLOCK").is_ok_and(|v| v == "step");
        // A script (XRMIMIC_SCRIPT) holds the first session's frames from its
        // very first one, so a replay starts on the same frame every time.
        let scripted = crate::script::claim_first_session();
        let stepped = stepped || scripted || before.as_ref().is_some_and(|b| b.stepped());
        shared.wake.store(now, Ordering::Relaxed);
        shared.stepped.store(stepped, Ordering::Relaxed);
        if scripted || before.as_ref().is_some_and(|b| b.shared.gate.status().0) {
            shared.gate.set_paused(true);
        }
        if stepped {
            xlog!("frame-stepped clock: frames do not wait, the user moves one period per frame");
        }
        let device = device();
        let mut user = SimState::new(&device);
        if let Some(b) = &before {
            // What the control API holds: inputs, and the keys and mouse.
            *shared.control_input.lock().unwrap() = *b.shared.control_input.lock().unwrap();
            // (A session still running keeps its own keys and mouse.)
            if b.shared.stop.load(Ordering::SeqCst) {
                *shared.control_scene.lock().unwrap() = std::mem::take(&mut *b.shared.control_scene.lock().unwrap());
            }
            let eye_height_m = user.eye_height_m;
            user = b.user();
            // The device may be another one since.
            user.head_position.y += eye_height_m - user.eye_height_m;
            user.eye_height_m = eye_height_m;
            if user.session_limit == SessionLimit::LossPending {
                user.session_limit = SessionLimit::Focused; // that was the last session's end
            }
        }
        let sim = Arc::new(Mutex::new(user));
        let driver = Arc::new(crate::simthread::Driver::new(&sim));
        let control = Arc::new(LocalControl { sim: sim.clone(), driver: driver.clone(), shared: shared.clone() });
        *app = Some(control.clone());
        *last = Some(control.clone());
        drop((app, last));
        let user_thread = crate::simthread::spawn(sim.clone(), shared.clone(), driver.clone());
        let window = crate::ui::Window::spawn(luid, sim.clone(), shared.clone());
        let hz = std::env::var("XRMIMIC_REFRESH").ok().and_then(|s| s.parse().ok()).unwrap_or(device.default_refresh);
        LocalHeadset {
            shared,
            sim,
            driver,
            window: Some(window),
            user_thread,
            clock: FrameClock::new(hz, now),
            control,
        }
    }
}

impl Headset for LocalHeadset {
    fn user(&self) -> SimState {
        self.control.user()
    }

    fn hands(&self) -> bool {
        self.shared.hands.load(Ordering::SeqCst)
    }

    fn report_profile(&self, profile: &str, bound: Vec<(String, String)>) {
        *self.shared.profile.lock().unwrap() = profile.to_string();
        *self.shared.bound.lock().unwrap() = bound;
        self.shared.attached.store(true, Ordering::SeqCst);
    }

    fn haptic(&self, hand: usize, vibration: Option<Vibration>) -> bool {
        let mut state = self.shared.haptics.lock().unwrap();
        let at = self.shared.now(); // under the lock: see `set_stepped`
        // Off, though the app may not know yet. (Looked at under the lock:
        // `hold_input` sets it first, then ends what plays.)
        if self.shared.control_input.lock().unwrap()[hand].disconnected {
            return false;
        }
        let state = &mut state[hand];
        let stopped = match vibration {
            Some(v) => {
                state.apply(v, at);
                false
            }
            None => state.stop(at),
        };
        let log = &mut self.shared.haptic_log.lock().unwrap()[hand];
        if log.len() >= crate::shared::HAPTIC_LOG {
            log.pop_front();
        }
        log.push_back(HapticEvent { seq: state.count + state.stops, at, vibration });
        stopped
    }

    fn now(&self) -> i64 {
        let now = self.shared.now();
        // (Stepped, the last frame's start is XrTime already.)
        if self.stepped() { now } else { crate::time::to_xr(now) }
    }

    fn frame_gate(&self) -> Arc<FrameGate> {
        self.shared.gate.clone()
    }

    fn next_wake(&mut self, last_wake: i64, now: i64, on_grid: bool) -> i64 {
        let wake = if self.stepped() {
            // One period of the user's time per frame, whatever the wall clock says.
            self.driver.step(&self.sim, &self.shared, self.clock.period_ns as f32 / 1e9);
            last_wake + self.clock.period_ns
        } else if on_grid {
            self.clock.wake_after(last_wake, now)
        } else {
            self.clock.wake_free(last_wake, now)
        };
        self.shared.wake.store(wake, Ordering::Relaxed);
        wake
    }

    fn period_ns(&self) -> i64 {
        self.clock.period_ns
    }

    fn stepped(&self) -> bool {
        self.shared.stepped.load(Ordering::Relaxed)
    }

    fn close_requested(&self) -> bool {
        self.shared.close_requested.load(Ordering::SeqCst)
    }

    fn request_close(&self) {
        self.shared.close_requested.store(true, Ordering::SeqCst);
    }

    fn control(&self) -> Arc<dyn HeadsetControl> {
        self.control.clone()
    }

    fn frame_submitted(&self, frame: u64, _shown: u64) {
        if crate::record::on() {
            let user = self.sim.lock().unwrap().clone();
            crate::record::frame(frame, &user, self.shared.hands.load(Ordering::SeqCst));
        }
    }

    fn report_state(&self, state: &str, _running: bool) {
        *self.shared.session_state.lock().unwrap() = state.to_string();
        let mut states = self.shared.states.lock().unwrap();
        if states.last().is_none_or(|s| s != state) {
            states.push(state.to_string());
        }
    }

    fn report_dpad(&self, dpad: Vec<(usize, &'static str, [bool; 5])>) {
        let mut d = self.shared.dpad.lock().unwrap();
        if *d != dpad {
            *d = dpad;
        }
    }

    fn shutdown(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        let window = self.window.take()?;
        let user = self.user_thread.take();
        // A paused app must not stay stuck in xrWaitFrame.
        self.shared.gate.open();
        self.shared.stop.store(true, Ordering::SeqCst);
        xlog!("headset stopping");
        // A recording still running is kept, not lost with the session.
        if crate::record::on() {
            if let Err(e) = crate::record::stop() {
                xlog!("record: {e}");
            }
        }
        Some(Box::new(move || {
            window.stop();
            if let Some(t) = user {
                let _ = t.join();
            }
        }))
    }
}

/// The control API's view of a [`LocalHeadset`].
pub struct LocalControl {
    sim: Arc<Mutex<SimState>>,
    driver: Arc<crate::simthread::Driver>,
    shared: Arc<Shared>,
}

impl LocalControl {
    /// A headset's control without its threads and window.
    #[cfg(test)]
    fn over(shared: Arc<Shared>) -> LocalControl {
        let sim = Arc::new(Mutex::new(SimState::new(&DeviceProfile::quest2())));
        LocalControl { driver: Arc::new(crate::simthread::Driver::new(&sim)), sim, shared }
    }

    /// The headset window is up, or still opening.
    fn window(&self) -> bool {
        self.shared.window_up.load(Ordering::SeqCst) || self.shared.window_coming.load(Ordering::SeqCst)
    }

    /// The frames are held and no window reads them: the last frame's
    /// pictures (the graphics backend keeps them).
    fn held_pictures(&self) -> Option<(Picture, Picture)> {
        if self.shared.window_sees.load(Ordering::SeqCst) || !self.shared.gate.held() {
            return None;
        }
        self.shared.last_pictures.lock().unwrap().clone()
    }
}

/// Wait for a picture someone else makes, up to `timeout`.
fn wait_picture(asked: Receiver<Picture>, timeout: Duration, what: &str) -> Picture {
    asked.recv_timeout(timeout).map_err(|_| format!("no {what} within {} ms", timeout.as_millis()))?
}

impl HeadsetControl for LocalControl {
    fn user(&self) -> SimState {
        // The eyes as the device has them now.
        let device = device();
        let mut sim = self.sim.lock().unwrap();
        (sim.ipd, sim.eye_yaw) = (device.ipd, device.eye_yaw);
        sim.clone()
    }

    fn held_inputs(&self) -> [ControllerInput; 2] {
        let tab = *self.shared.tab_input.lock().unwrap();
        let control = *self.shared.control_input.lock().unwrap();
        [tab[0].merge(control[0]), tab[1].merge(control[1])]
    }

    fn set_head(&self, position: Option<[f32; 3]>, yaw: Option<f32>, pitch: Option<f32>) {
        let mut s = self.sim.lock().unwrap();
        if let Some([x, y, z]) = position {
            s.head_position = xrmimic_core::math::Vec3::new(x, y, z);
        }
        if let Some(y) = yaw {
            s.yaw = y;
        }
        if let Some(p) = pitch {
            let limit = 89f32.to_radians();
            s.pitch = p.clamp(-limit, limit);
        }
    }

    fn set_gaze(&self, yaw: Option<f32>, pitch: Option<f32>) {
        self.sim.lock().unwrap().set_gaze(yaw, pitch);
    }

    fn set_gaze_tracked(&self, on: bool) {
        self.sim.lock().unwrap().gaze_tracked = on;
    }

    fn set_present(&self, on: bool) {
        self.sim.lock().unwrap().user_present = on;
    }

    fn limit_session(&self, limit: SessionLimit) {
        self.sim.lock().unwrap().session_limit = limit;
    }

    fn recenter(&self, stage: bool) {
        self.sim.lock().unwrap().recenter(stage);
    }

    fn held_by_control(&self, hand: usize) -> ControllerInput {
        self.shared.control_input.lock().unwrap()[hand]
    }

    fn hold_input(&self, hand: usize, input: ControllerInput) {
        self.shared.control_input.lock().unwrap()[hand] = input;
        if input.disconnected {
            let mut haptics = self.shared.haptics.lock().unwrap();
            haptics[hand].end(self.shared.now());
        }
        // Values show at once, not at the user's next step: his thread's in
        // real time (so take one, of no time), the next frame's when stepped.
        if !self.shared.stepped.load(Ordering::Relaxed) {
            self.driver.step(&self.sim, &self.shared, 0.0);
            return;
        }
        let mut s = self.sim.lock().unwrap();
        let tab = self.shared.tab_input.lock().unwrap()[hand];
        s.controllers[hand] = tab.merge(input);
    }

    fn place_controller(&self, hand: usize, aim: Option<Pose>) {
        self.sim.lock().unwrap().placed[hand] = aim;
    }

    fn set_hands(&self, on: bool) {
        self.shared.hands.store(on, Ordering::SeqCst);
    }

    fn hands(&self) -> bool {
        self.shared.hands.load(Ordering::SeqCst)
    }

    fn now(&self) -> i64 {
        self.shared.now()
    }

    fn haptics(&self) -> [xrmimic_core::haptics::HapticState; 2] {
        *self.shared.haptics.lock().unwrap()
    }

    fn haptic_log(&self) -> [Vec<HapticEvent>; 2] {
        let log = self.shared.haptic_log.lock().unwrap();
        [log[0].iter().copied().collect(), log[1].iter().copied().collect()]
    }

    fn dpad(&self) -> Vec<(usize, &'static str, [bool; 5])> {
        self.shared.dpad.lock().unwrap().clone()
    }

    fn states(&self) -> Vec<String> {
        self.shared.states.lock().unwrap().clone()
    }

    fn request_window(&self, ask: WindowRequest) {
        let mut guard = self.shared.window_request.lock().unwrap();
        let r = &mut *guard;
        let fields = [
            (&mut r.depth, ask.depth),
            (&mut r.centre, ask.centre),
            (&mut r.reproject, ask.reproject),
            (&mut r.mask, ask.mask),
            (&mut r.panel, ask.panel),
            (&mut r.help, ask.help),
        ];
        for (at, want) in fields {
            if want.is_some() {
                *at = want;
            }
        }
        if ask.tab.is_some() {
            r.tab = ask.tab;
        }
    }

    fn window_state(&self) -> Option<WindowState> {
        self.shared.window_state.lock().unwrap().clone()
    }

    fn scene(&self, f: &mut dyn FnMut(&mut crate::sceneinput::Scene) -> Vec<crate::sceneinput::Action>) -> Vec<crate::sceneinput::Action> {
        f(&mut self.shared.control_scene.lock().unwrap())
    }

    fn set_active_hand(&self, hand: usize) {
        self.sim.lock().unwrap().active_controller = hand;
    }

    fn capture_eyes(&self, timeout: Duration) -> Result<Image, String> {
        // (Queued before looking: see Shared::frame_ended.)
        let asked = self.shared.eye_requests.ask();
        if let Some((eyes, _)) = self.held_pictures() {
            return eyes;
        }
        wait_picture(asked, timeout, "frame")
    }

    // On Linux there is no window: the Vulkan side answers with the eyes, or
    // their depth while the Depth view is on. On Windows only a window can.
    fn capture_window(&self, timeout: Duration) -> Result<Image, String> {
        let window = self.window();
        let asked = self.shared.window_requests.ask();
        #[cfg(windows)]
        if let Some(why) = self.window_state().filter(|s| !s.window).and_then(|s| s.error) {
            return Err(why);
        }
        if let Some((eyes, picture)) = self.held_pictures().filter(|_| !window) {
            return picture.or(eyes); // a Depth view without depth: the eyes
        }
        wait_picture(asked, timeout, "window picture")
    }

    fn depth_flip(&self) -> (bool, bool) {
        // (The check is the window's: without one nothing turns it over.)
        let checked = self.shared.depth_flip_auto.load(Ordering::Relaxed) && self.window();
        (self.shared.depth_flip.load(Ordering::Relaxed), checked)
    }

    fn set_stepped(&self, on: bool) {
        let mut haptics = self.shared.haptics.lock().unwrap();
        let mut log = self.shared.haptic_log.lock().unwrap();
        let before = self.shared.now();
        if self.shared.stepped.swap(on, Ordering::Relaxed) == on {
            return;
        }
        // The two clocks can be far apart: what plays goes on from where it
        // is, and the log stays in step with it.
        let by = self.shared.now() - before;
        let playing = haptics.iter_mut().flat_map(|h| [&mut h.playing, &mut h.last]).flatten().map(|(_, at)| at);
        playing.chain(log.iter_mut().flatten().map(|e| &mut e.at)).for_each(|at| *at += by);
    }

    fn stepped(&self) -> bool {
        self.shared.stepped.load(Ordering::Relaxed)
    }

    fn request_close(&self) {
        self.shared.close_requested.store(true, Ordering::SeqCst);
    }
}

/// A headset's control without its threads and window (tests).
#[cfg(test)]
pub(crate) fn test_control(shared: Arc<Shared>) -> Arc<dyn HeadsetControl> {
    Arc::new(LocalControl::over(shared))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_input_shows_at_once_beside_the_other_sources() {
        let c = test_control(Arc::default());
        c.scene(&mut |s| s.key(crate::sceneinput::Key::F, true, false).into_iter().collect());
        c.hold_input(1, ControllerInput { squeeze: 1.0, ..Default::default() });
        let right = c.user().controllers[1];
        assert_eq!((right.squeeze, right.trigger), (1.0, 1.0), "the control API's grip, the key F's trigger");
    }

    #[test]
    fn captures_of_held_frames_are_of_the_last_one() {
        let shared = Arc::new(Shared::default());
        let control = LocalControl::over(shared.clone());
        let now = Duration::from_millis(1);
        // The last frame had no projection layer: said so, no older picture.
        let none: Picture = Err(crate::shared::NO_PROJECTION.into());
        *shared.last_pictures.lock().unwrap() = Some((none.clone(), none.clone()));
        shared.gate.set_paused(true);
        assert_eq!(control.capture_eyes(now), none);
        assert_eq!(control.capture_window(now), none);
        // A window up draws its own picture; one that has the eyes open answers for them too.
        shared.window_up.store(true, Ordering::SeqCst);
        assert_eq!(control.capture_eyes(now), none);
        assert!(control.capture_window(now).unwrap_err().starts_with("no window picture"));
        shared.window_sees.store(true, Ordering::SeqCst);
        assert!(control.capture_eyes(now).unwrap_err().starts_with("no frame"));
        // Frames run: a capture is of a frame to come.
        shared.window_sees.store(false, Ordering::SeqCst);
        shared.gate.set_paused(false);
        assert!(control.capture_eyes(now).unwrap_err().starts_with("no frame"));
    }

    /// Paused while a frame is under way: a capture that comes at any moment
    /// of its end (its pictures are being read back, kept, given out) gets it.
    #[test]
    fn captures_while_the_last_frame_ends_get_it() {
        let shared = Arc::new(Shared::default());
        let image = |n: u32| Picture::Ok(Image { width: n, height: 1, bgra: vec![0; 1 << 20] });
        for n in 0..200u32 {
            let started = crate::time::now_ns();
            shared.gate.set_paused(true);
            shared.frame_ended(0, None, true, true); // the frame before was not read back
            let control = LocalControl::over(shared.clone());
            let captures = std::thread::spawn(move || {
                let wait = Duration::from_millis(500);
                (control.capture_eyes(wait), control.capture_window(wait))
            });
            std::thread::sleep(Duration::from_micros((n % 50) as u64 * 10));
            shared.frame_ended(started, Some((image(n), image(n + 1))), true, true);
            let (eyes, window) = captures.join().unwrap();
            assert!(eyes == image(n) && window == image(n + 1), "capture {n}: {:?} {:?}", eyes.err(), window.err());
            shared.gate.set_paused(false);
        }
    }

    #[test]
    fn the_depth_flag_and_whether_the_window_may_change_it() {
        let shared = Arc::new(Shared::default());
        let control = LocalControl::over(shared.clone());
        shared.window_up.store(true, Ordering::SeqCst);
        shared.depth_flip.store(true, Ordering::Relaxed);
        shared.depth_flip_auto.store(false, Ordering::Relaxed);
        assert_eq!(control.depth_flip(), (true, false));
        shared.depth_flip.store(false, Ordering::Relaxed);
        shared.depth_flip_auto.store(true, Ordering::Relaxed);
        assert_eq!(control.depth_flip(), (false, true));
        // No window, nothing to check it; one still opening will.
        shared.window_up.store(false, Ordering::SeqCst);
        assert_eq!(control.depth_flip(), (false, false));
        shared.window_coming.store(true, Ordering::SeqCst);
        assert_eq!(control.depth_flip(), (false, true));
    }

    #[test]
    fn a_paused_gate_lets_through_only_the_frames_allowed() {
        let gate = Arc::new(FrameGate::default());
        gate.pass(); // not paused: no wait
        gate.set_paused(true);
        gate.step(2);
        let g = gate.clone();
        let t = std::thread::spawn(move || {
            g.pass();
            g.pass();
            g.pass(); // the third waits
        });
        while gate.passed() < 3 || !gate.waiting() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!t.is_finished(), "the third frame waits");
        assert_eq!(gate.step(1), 4);
        t.join().unwrap();
        assert_eq!(gate.status(), (true, 0));
        // Resuming or shutting down lets everything through.
        let g = gate.clone();
        let t = std::thread::spawn(move || g.pass());
        gate.open();
        t.join().unwrap();
        // Not paused, a step is not kept for the next pause.
        gate.set_paused(false);
        gate.step(5);
        gate.set_paused(true);
        assert_eq!(gate.status(), (true, 0));
    }
}
