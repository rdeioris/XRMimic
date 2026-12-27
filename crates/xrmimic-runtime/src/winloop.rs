//! The headset window in a compushady window (winit, `utils::window`), on
//! Windows and Linux: the glass interface around the app's picture
//! (crate::canvas), the scene's keyboard and mouse (crate::sceneinput), the
//! control API's pictures. What compushady's window does not do (placing it
//! on a monitor, its smallest size, maximizing, hiding it) is in `os`, from
//! the window's native handle.
//!
//! winit allows one event loop per process, and it cannot move between
//! threads: one thread ("xrmimic-window") keeps the App for the life of the
//! process and opens a window for each session. On Windows the loop is
//! `App::run`, which keeps drawing while the window is dragged or resized
//! (Windows holds the thread in its own move and size loop then); `run`
//! ends once no window is left, so a session's window stays, hidden, until
//! the next session's replaces it. On Linux nothing holds the loop: it polls,
//! and closes each session's window when the session stops.

use crate::canvas::{self, Canvas};
use crate::gfx::Slot;
use crate::glass::{self, host};
use crate::passthrough::Passthrough;
use crate::sceneinput::{self, Action, Scene};
use crate::shared::{Mutex, Picture, Shared, WindowState, NO_PROJECTION};
use crate::xlog;
use compushady::utils::window::{App, Event, EventKind, Key as K, MouseButton, Theme, WindowDesc, WindowId};
use compushady::Device;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use xrmimic_core::sim::{SimState, LEFT, RIGHT};

// What compushady's window lacks, per platform.
#[cfg(windows)]
#[path = "winloop/win32.rs"]
pub mod os;
#[cfg(not(windows))]
#[path = "winloop/unix.rs"]
pub mod os;

/// A session's window, as the headset starts and stops it.
pub struct Window {
    shared: Arc<Shared>,
    /// Hung up by the window thread once the session's window is closed.
    closed: Option<mpsc::Receiver<()>>,
}

/// A session for the window thread.
struct Session {
    /// The app's graphics adapter (Windows: its LUID, low and high part).
    #[cfg_attr(not(windows), allow(dead_code))]
    luid: (u32, i32),
    sim: Arc<Mutex<SimState>>,
    shared: Arc<Shared>,
    /// Dropped when the window is closed.
    _closed: mpsc::Sender<()>,
}

impl Session {
    fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::SeqCst)
    }
}

impl Drop for Session {
    /// Its window is done with, or never came.
    fn drop(&mut self) {
        self.shared.window_coming.store(false, Ordering::SeqCst);
        if !self.stopped() {
            no_window(&self.shared, "it is gone (xrmimic.log says why)");
        }
    }
}

/// There is no window for this session (any more): the control API says why.
/// On Linux the graphics backend answers its pictures from here on; on
/// Windows nothing else can, so the ones waiting hear it now.
pub fn no_window(shared: &Shared, why: &str) {
    let error = format!("no headset window: {why}");
    shared.window_up.store(false, Ordering::SeqCst);
    shared.window_sees.store(false, Ordering::SeqCst);
    let no_depth = cfg!(windows) || crate::remote::IS_SERVER.load(Ordering::SeqCst);
    // The state first: a capture is queued, then looks at it (crate::headset).
    *shared.window_state.lock().unwrap() = Some(WindowState { hidden: true, no_depth, error: Some(error.clone()), ..Default::default() });
    if cfg!(windows) {
        shared.window_requests.answer(i64::MAX, &Err(error));
    }
}

/// How long a session's end waits for its window to close.
const STOP: Duration = Duration::from_secs(2);

/// The window thread's inbox (it starts with the first session).
static INBOX: Mutex<Option<mpsc::Sender<Session>>> = Mutex::new(None);

impl Window {
    /// Open the session's window on the window thread. `luid`: the app's
    /// graphics adapter (Windows), where the window opens the frames.
    pub fn spawn(luid: (u32, i32), sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> Window {
        let (tx, rx) = mpsc::channel();
        let session = Session { luid, sim, shared: shared.clone(), _closed: tx };
        shared.window_coming.store(true, Ordering::SeqCst);
        let mut inbox = INBOX.lock().unwrap();
        if inbox.is_none() {
            let (itx, irx) = mpsc::channel();
            match std::thread::Builder::new().name("xrmimic-window".into()).spawn(move || serve(irx)) {
                Ok(_) => *inbox = Some(itx),
                Err(e) => xlog!("window thread: {e}"),
            }
        }
        let started = inbox.is_some();
        let sent = inbox.as_ref().is_some_and(|i| i.send(session).is_ok());
        if started && !sent {
            // Not started again: winit allows one event loop per process.
            xlog!("no headset window: the window thread ended earlier in this process");
        }
        Window { shared, closed: sent.then_some(rx) }
    }

    /// The session stopped: close its window.
    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(rx) = self.closed.take() {
            if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(STOP) {
                xlog!("the headset window did not close within {STOP:?}");
            }
        }
    }
}

/// The window thread: the App, and a window for each session in turn.
fn serve(inbox: mpsc::Receiver<Session>) {
    os::pin();
    os::dpi_aware();
    match App::new() {
        Ok(app) => drive(app, inbox),
        Err(e) => {
            xlog!("no headset window (headless): {e}");
            // Each session goes at once: its window will not come.
            for s in inbox {
                let shared = s.shared.clone();
                drop(s);
                no_window(&shared, &e.to_string());
            }
        }
    }
}

/// Linux: poll the loop while a session's window is open.
#[cfg(not(windows))]
fn drive(mut app: App, inbox: mpsc::Receiver<Session>) {
    for s in inbox {
        if s.stopped() {
            continue;
        }
        let shared = s.shared.clone();
        let mut open = match Open::new(&mut app, s) {
            Ok(o) => o,
            Err(e) => {
                xlog!("window thread failed: {e}");
                no_window(&shared, &e);
                continue;
            }
        };
        while !open.session.stopped() {
            if let Err(e) = app.poll() {
                xlog!("window thread failed: {e}");
                break;
            }
            if !open.frame(&mut app) {
                break;
            }
        }
        let id = open.close();
        if let Some(w) = app.window_mut(id) {
            w.close();
        }
        // The window goes at the next poll.
        let _ = app.poll();
        xlog!("window closed");
    }
}

/// Windows: `App::run`, frames even in Windows' move and size loop. A
/// stopped session's window is hidden and kept (the loop ends with its last
/// window) until the next session's window is made.
#[cfg(windows)]
fn drive(app: App, inbox: mpsc::Receiver<Session>) {
    let mut open: Option<Open> = None;
    let mut parked: Option<WindowId> = None;
    let ran = app.run(move |app| {
        if let Some(o) = &mut open {
            if !o.session.stopped() && o.frame(app) {
                return Ok(());
            }
            let id = open.take().map(|o| o.close());
            if let Some(w) = id.and_then(|id| app.window(id)) {
                os::hide(os::hwnd(w));
            }
            if let Some(old) = std::mem::replace(&mut parked, id) {
                if let Some(w) = app.window_mut(old) {
                    w.close();
                }
            }
            xlog!("window closed");
            return Ok(());
        }
        match inbox.recv_timeout(Duration::from_millis(50)) {
            Ok(s) if !s.stopped() => {
                let shared = s.shared.clone();
                match Open::new(app, s) {
                    Ok(o) => {
                        // The new window is there: the old one can go.
                        if let Some(w) = parked.take().and_then(|id| app.window_mut(id)) {
                            w.close();
                        }
                        open = Some(o);
                    }
                    Err(e) => {
                        xlog!("window thread failed: {e}");
                        no_window(&shared, &e);
                    }
                }
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => app.exit(),
        }
        Ok(())
    });
    if let Err(e) = ran {
        xlog!("the window loop ended: {e}");
    }
}

/// The window's device: on the app's GPU, where the hub's frames open; any
/// GPU when there is no hub (the interface only).
#[cfg(windows)]
fn device(s: &Session) -> Result<Device, String> {
    if s.luid != (0, 0) {
        let luid = windows::Win32::Foundation::LUID { LowPart: s.luid.0, HighPart: s.luid.1 };
        return canvas::device_on(luid).map_err(|e| format!("the window's device on the app's GPU: {e}"));
    }
    Device::best(compushady::BackendKind::D3D12).map_err(|e| format!("the window's device: {e}"))
}

/// The window's device: on the app's GPU, where the hub's frames open; any
/// GPU when there is no hub (the interface only).
#[cfg(not(windows))]
fn device(s: &Session) -> Result<Device, String> {
    let uuid = s.shared.slot.lock().unwrap().uuid;
    if uuid != [0; 16] {
        return canvas::device_on(uuid).map_err(|e| format!("the window's device on the app's GPU: {e}"));
    }
    Device::best(compushady::BackendKind::Vulkan).map_err(|e| format!("the window's device: {e}"))
}

/// Pictures for tests: XRMIMIC_TEST_SNAPSHOT.
fn snapshot_path() -> Option<std::path::PathBuf> {
    std::env::var_os("XRMIMIC_TEST_SNAPSHOT").map(std::path::PathBuf::from)
}

/// The scene's name for a key of compushady's.
fn scene_key(k: K) -> Option<sceneinput::Key> {
    use sceneinput::Key as S;
    Some(match k {
        K::W => S::W,
        K::A => S::A,
        K::S => S::S,
        K::D => S::D,
        K::Q => S::Q,
        K::E => S::E,
        K::I => S::I,
        K::J => S::J,
        K::K => S::K,
        K::L => S::L,
        K::F => S::F,
        K::G => S::G,
        K::M => S::M,
        K::H => S::H,
        K::P => S::P,
        K::R => S::R,
        K::DIGIT1 => S::One,
        K::DIGIT2 => S::Two,
        K::DIGIT3 => S::Three,
        K::SHIFT_LEFT | K::SHIFT_RIGHT => S::Shift,
        K::CONTROL_LEFT | K::CONTROL_RIGHT => S::Ctrl,
        K::LEFT => S::Left,
        K::RIGHT => S::Right,
        K::TAB => S::Tab,
        K::F9 => S::F9,
        _ => return None,
    })
}

/// The views without the interface, as the tests set them (the mask off
/// for snapshots unless XRMIMIC_TEST_MASK=1, as their pictures assume).
pub(crate) fn plain_views() -> glass::Views {
    let on = |name: &str| std::env::var_os(name).is_some_and(|v| v != "0");
    glass::Views {
        depth: on("XRMIMIC_TEST_DEPTH_VIEW"),
        centre: on("XRMIMIC_TEST_CENTRE_VIEW"),
        reproject: on("XRMIMIC_TEST_REPROJECT"),
        mask: std::env::var("XRMIMIC_TEST_MASK").map(|v| v != "0").unwrap_or(snapshot_path().is_none()),
    }
}

/// After this many failed frames in a row (a quarter of a second or more) the
/// session has no window to speak of. Fewer heal by themselves: a resize, say.
const BROKEN: u32 = 5;

/// What the loop keeps from frame to frame besides the drawing.
struct Round {
    /// The window's native handle (Windows; 0 elsewhere).
    hwnd: isize,
    scene: Scene,
    /// Take the headset off or put it back on.
    presence: bool,
    switch_result: Arc<Mutex<Option<Result<(), String>>>>,
    switching: bool,
    /// Tests only: ask for a runtime switch once frames arrive, as a pick would.
    test_switch: Option<String>,
    title_at: Instant,
    frames_at_title: u64,
    snapshot_at: Option<Instant>,
    /// The views without the interface (it keeps its own).
    views: glass::Views,
    cursor: Option<xrmimic_ui::ui::Cursor>,
    /// The session was ended from the window.
    ended: bool,
    /// The window is never shown (XRMIMIC_HIDDEN).
    hidden: bool,
    /// Where the picture was drawn last (x, y, w, h), and its blend mode.
    picture: [f32; 4],
    blend: String,
    /// Window frames drawn.
    passes: u64,
    /// Why the last frame failed (None: it did not), how many have in a row,
    /// and how many ever (the first few are logged).
    error: Option<String>,
    in_a_row: u32,
    failures: u32,
}

impl Round {
    fn new(hwnd: isize, hidden: bool) -> Round {
        Round {
            hidden,
            picture: [0.0; 4],
            blend: String::new(),
            passes: 0,
            error: None,
            in_a_row: 0,
            failures: 0,
            hwnd,
            scene: Scene::default(),
            presence: false,
            switch_result: Arc::default(),
            switching: false,
            test_switch: std::env::var("XRMIMIC_TEST_SWITCH_TO").ok(),
            title_at: Instant::now(),
            frames_at_title: 0,
            snapshot_at: None,
            views: plain_views(),
            cursor: None,
            ended: false,
        }
    }

    /// Closing the headset ends the session; the window hides (where it
    /// can), and the runtime closes it once the app has ended the session.
    fn end_session(&mut self, shared: &Shared) {
        if !std::mem::replace(&mut self.ended, true) {
            xlog!("headset window closed: ending the session");
        }
        shared.close_requested.store(true, Ordering::SeqCst);
        os::hide(self.hwnd);
        self.scene.lose();
    }

    /// So many frames failed that the session counts as having no window.
    fn broken(&self) -> bool {
        self.in_a_row >= BROKEN
    }

    /// The frame could not be drawn: the control API's state says why. The
    /// pictures it was asked for wait on for a good frame, until the window is
    /// broken: then it is as if there were none (`no_window`).
    fn failed(&mut self, shared: &Shared, why: String) {
        self.failures += 1;
        self.in_a_row += 1;
        if self.failures <= 5 {
            xlog!("{why}");
        }
        // (Once: from then on the graphics backend writes the state on Linux.)
        if self.in_a_row == BROKEN {
            no_window(shared, &format!("its frames fail ({why})"));
        } else if !self.broken() {
            let mut state = shared.window_state.lock().unwrap();
            state.get_or_insert_with(|| WindowState { window: true, ..Default::default() }).error = Some(why.clone());
        }
        // The app waits for its next frame: no backend comes to answer.
        if self.broken() && shared.gate.waiting() {
            shared.window_requests.answer(i64::MAX, &Err(why.clone()));
        }
        self.error = Some(why);
    }

    /// The frame was drawn: a broken window is one again.
    fn drew(&mut self, shared: &Shared) {
        self.error = None;
        if std::mem::take(&mut self.in_a_row) >= BROKEN {
            shared.window_up.store(true, Ordering::SeqCst);
        }
    }

    /// The window's events of this frame: the scene's share (what is not on
    /// the interface), the keys that act at once, closing.
    /// `mouse`: where the cursor is now.
    fn events<'a>(&mut self, events: impl Iterator<Item = &'a Event>, mouse: Option<(f32, f32)>, glass_on: bool, shared: &Shared) {
        let mut close = false;
        for e in events {
            match e.kind {
                EventKind::CLOSE_REQUESTED => close = true,
                EventKind::FOCUSED if !e.pressed() => self.scene.lose(),
                EventKind::KEY => {
                    let Some(key) = e.key() else { continue };
                    if key == K::F1 && e.pressed() && !e.repeat() && glass_on {
                        host::help();
                    }
                    let Some(k) = scene_key(key) else { continue };
                    if !e.pressed() {
                        self.scene.key(k, false, false);
                        continue;
                    }
                    // The interface has the keys (a text field, a sheet, F6);
                    // recording works whatever has them.
                    if host::has_keys() && k != sceneinput::Key::F9 {
                        continue;
                    }
                    match self.scene.key(k, true, e.repeat()) {
                        // Put the controllers down / pick them up.
                        Some(Action::ToggleHands) => {
                            shared.hands.fetch_xor(true, Ordering::SeqCst);
                        }
                        Some(Action::Presence) => self.presence = true,
                        Some(Action::Record) => crate::record::toggle(),
                        None => {}
                    }
                }
                EventKind::MOUSE_BUTTON => {
                    let left = match e.button() {
                        Some(MouseButton::LEFT) => true,
                        Some(MouseButton::RIGHT) => false,
                        _ => continue,
                    };
                    if !e.pressed() {
                        self.scene.release(left);
                    } else if !host::over(e.position()) {
                        self.scene.press(left, e.position());
                    }
                }
                EventKind::MOUSE_MOVE => self.scene.moved(e.position()),
                // A notch is a line, 20 pixels here; over the interface it
                // scrolls the interface.
                EventKind::WHEEL if !mouse.is_some_and(host::over) => self.scene.wheel(e.position().1 / 20.0),
                _ => {}
            }
        }
        // The interface may ask first ("Ask before closing").
        if close && (!glass_on || !host::closing()) {
            self.end_session(shared);
        }
    }

    /// Runtime switches, the headset taken off, what the interface asked,
    /// the user's input; (the active hand, the headset on).
    fn input(&mut self, glass: &mut Option<glass::Glass>, focused: bool, sim: &Arc<Mutex<SimState>>, shared: &Shared) -> (usize, bool) {
        // A runtime picked to be the system's: switched off the thread.
        let mut pick = glass.as_mut().and_then(|g| g.take_switch()).filter(|_| !self.switching);
        if !self.switching && self.test_switch.is_some() && shared.slot.lock().unwrap().frames > 0 {
            pick = pick.or_else(|| self.test_switch.take());
        }
        if let Some(manifest) = pick {
            self.switching = true;
            xlog!("switching the system runtime to {manifest}");
            let result = self.switch_result.clone();
            std::thread::spawn(move || {
                let r = crate::runtimes::set_active(&manifest);
                *result.lock().unwrap() = Some(r);
            });
        }
        if self.switching {
            let result = self.switch_result.lock().unwrap().take();
            if let Some(r) = result {
                self.switching = false;
                match &r {
                    Ok(()) => xlog!("runtime switch: ok"),
                    Err(e) => xlog!("runtime switch failed, unchanged: {e}"),
                }
                if let Some(g) = glass {
                    g.switched(Some(r));
                }
            }
        }
        let asks = host::take_asks();
        if asks.end_session {
            self.end_session(shared);
        }
        // Take off / put on: the session follows at the app's next xrPollEvent.
        if std::mem::take(&mut self.presence) || asks.presence {
            let mut s = sim.lock().unwrap();
            s.user_present = !s.user_present;
            xlog!("headset {} (window)", if s.user_present { "put on" } else { "taken off" });
        }
        // Input -> simulated user.
        let (frame, toggle) = self.scene.frame(focused);
        shared.input.lock().unwrap().update(&frame, toggle || asks.switch_hand);
        let s = sim.lock().unwrap();
        (s.active_controller, s.user_present)
    }

    /// The views and interface the control API asked for, in the frame about
    /// to be drawn.
    fn asked(&mut self, glass: &mut Option<glass::Glass>, shared: &Shared) {
        // (Not a window's any more: the graphics backend takes them.)
        if self.broken() {
            return;
        }
        let ask = std::mem::take(&mut *shared.window_request.lock().unwrap());
        if let Some(g) = glass {
            return g.request(ask);
        }
        let v = &mut self.views;
        for (at, want) in [(&mut v.depth, ask.depth), (&mut v.centre, ask.centre), (&mut v.reproject, ask.reproject), (&mut v.mask, ask.mask)] {
            if let Some(on) = want {
                *at = on;
            }
        }
    }

    /// After the frame is shown: the window's state and pictures for the
    /// control API (`image`: the window's picture as it is now, for those
    /// asked for by `began`, when this frame did), the tests' snapshot, the
    /// title.
    #[allow(clippy::too_many_arguments)]
    fn after(
        &mut self,
        app: &App,
        id: WindowId,
        glass: &mut Option<glass::Glass>,
        shared: &Shared,
        snapshot: &Option<std::path::PathBuf>,
        frames: u64,
        active: usize,
        began: i64,
        image: impl Fn() -> Picture,
    ) {
        self.passes += 1;
        let passes = self.passes;
        let state = match glass.as_mut() {
            Some(g) => WindowState { picture: self.picture, blend: self.blend.clone(), passes, error: self.error.clone(), ..g.state(self.hidden) },
            None => {
                let v = &self.views;
                WindowState {
                    window: true,
                    hidden: self.hidden,
                    depth: v.depth,
                    centre: v.centre,
                    reproject: v.reproject,
                    mask: v.mask,
                    picture: self.picture,
                    blend: self.blend.clone(),
                    passes,
                    error: self.error.clone(),
                    ..Default::default()
                }
            }
        };
        if !self.broken() {
            *shared.window_state.lock().unwrap() = Some(state);
        }
        // After a failed frame the canvas holds an older picture, or none: no
        // answer to anyone.
        let drawn = self.error.is_none();
        if drawn && shared.window_requests.any(began) {
            shared.window_requests.answer(began, &image());
        }
        if let Some(path) = snapshot.as_ref().filter(|_| drawn) {
            // Shortly after the first frame arrives, once.
            if frames > 0 && self.snapshot_at.is_none() {
                self.snapshot_at = Some(Instant::now());
            }
            // XRMIMIC_TEST_SNAPSHOT_DELAY: seconds after the first frame (0.8).
            let delay = std::env::var("XRMIMIC_TEST_SNAPSHOT_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(0.8f32);
            if self.snapshot_at.is_some_and(|t| t.elapsed().as_secs_f32() > delay) {
                let written = image().and_then(|i| crate::log::write_bmp(path, i.width, i.height, &i.bgra).map_err(|e| e.to_string()));
                match written {
                    Ok(()) => xlog!("window snapshot written to {}", path.display()),
                    Err(e) => xlog!("window snapshot failed: {e}"),
                }
                self.snapshot_at = Some(Instant::now() + Duration::from_secs(1 << 30));
            }
        }
        if self.title_at.elapsed().as_secs_f32() >= 0.5 {
            let secs = self.title_at.elapsed().as_secs_f32();
            let fps = frames.saturating_sub(self.frames_at_title) as f32 / secs;
            self.frames_at_title = frames;
            self.title_at = Instant::now();
            let app_name = shared.app_name.lock().unwrap().clone();
            let hand = if active == LEFT { "LEFT" } else { "RIGHT" };
            let title = if self.switching {
                if cfg!(windows) {
                    "XRMimic - switching the system OpenXR runtime (answer the Windows prompt)".to_string()
                } else {
                    "XRMimic - switching the system OpenXR runtime".to_string()
                }
            } else if glass.is_some() {
                // The interface shows the rest (fps included).
                if app_name.is_empty() { "XRMimic".to_string() } else { format!("XRMimic - {app_name}") }
            } else {
                format!(
                    "XRMimic - {app_name} - {fps:.0} fps - left-drag look, right-drag pan, wheel zoom, WASD/QE move - {hand} controller (Tab; F/G trigger/grip; Ctrl+drag/wheel moves it, R returns it)"
                )
            };
            if let Some(w) = app.window(id) {
                w.set_title(&title);
            }
        }
    }
}

/// A session's window, open, and what draws it.
struct Open {
    session: Session,
    id: WindowId,
    canvas: Canvas,
    glass: Option<glass::Glass>,
    round: Round,
    passthrough: Passthrough,
    snapshot: Option<std::path::PathBuf>,
    /// XRMIMIC_HIDDEN (Windows): never shown, frames still drawn.
    hidden: bool,
}

impl Open {
    /// Open the session's window.
    fn new(app: &mut App, session: Session) -> Result<Open, String> {
        let e = |e: compushady::Error| e.to_string();
        let started = Instant::now();
        let device = device(&session)?;
        let device_ms = started.elapsed().as_secs_f32() * 1e3;
        let snapshot = snapshot_path();
        let hidden = os::hidden();
        let (sim, shared) = (&session.sim, &session.shared);
        // Glass is the whole interface; without it (tests photographing the
        // picture alone) the picture fills the window.
        let mut glass = None;
        if glass::wanted(snapshot.is_some()) {
            let made = xrmimic_ui::gpu::Renderer::new(&device)
                .map_err(e)
                .and_then(|r| {
                    if !r.text.usable() {
                        xlog!("no font found for the interface: it has no text");
                    }
                    glass::Glass::new(r, shared.clone(), sim.clone())
                });
            match made {
                Ok(g) => glass = Some(g),
                Err(err) => xlog!("glass interface failed, showing the picture alone: {err}"),
            }
        }
        // What was asked of a window before this one is not this one's.
        let _ = host::take_asks();
        let _ = host::take_copy();
        // The size it had, in logical pixels (the scale is the window's, known
        // once it is made).
        let logical = glass.as_ref().map(|g| g.wanted_size()).unwrap_or((1464.0, 768.0));
        let desc = WindowDesc {
            title: "XRMimic".into(),
            width: logical.0.round() as u32,
            height: logical.1.round() as u32,
            format: canvas::FORMAT,
            num_buffers: 3,
            close_on_request: false,
            theme: Some(Theme::Dark),
            // Windows: shown once placed, without taking the focus.
            visible: !cfg!(windows),
            ..Default::default()
        };
        // Before the window: nothing after it fails and leaves it behind.
        let canvas = Canvas::new(&device).map_err(e)?;
        let id = app.create_window(&device, &desc).map_err(e)?;
        let w = app.window(id).ok_or("the window went at once")?;
        let hwnd = os::hwnd(w);
        if let Some((px, iw, ih)) = crate::icon::rgba(64) {
            if let Err(err) = w.set_icon(Some((&px, iw, ih))) {
                xlog!("the window's icon: {err}");
            }
        }
        let posed = glass::posed();
        os::open(
            w,
            os::Opening {
                logical,
                smallest: glass.as_ref().map(|_| glass::Glass::smallest()),
                seen: !posed && !hidden,
                posed,
                hidden,
                maximized: glass.as_ref().is_some_and(|g| g.maximized()),
                dark: glass.is_some(),
            },
        );
        shared.window_up.store(true, Ordering::SeqCst);
        shared.window_coming.store(false, Ordering::SeqCst);
        xlog!(
            "window up (hidden: {hidden}, compushady on {}, {}; device in {device_ms:.0} ms, all in {:.0} ms)",
            device.info().name,
            os::system(),
            started.elapsed().as_secs_f32() * 1e3
        );
        Ok(Open {
            session,
            id,
            canvas,
            glass,
            round: Round::new(hwnd, hidden),
            passthrough: Passthrough::new(),
            snapshot,
            hidden,
        })
    }

    /// The session's window is done: what draws it goes (before the window,
    /// which the caller closes or keeps), the session is let go.
    fn close(self) -> WindowId {
        let Open { session, id, canvas, glass, .. } = self;
        drop(canvas);
        drop(glass);
        session.shared.window_up.store(false, Ordering::SeqCst);
        session.shared.window_sees.store(false, Ordering::SeqCst);
        *session.shared.window_state.lock().unwrap() = None;
        drop(session);
        id
    }

    /// One frame of the window, its events already gathered by the App.
    /// False: the window is gone.
    fn frame(&mut self, app: &mut App) -> bool {
        let Open { session, id, canvas, glass, round, passthrough, snapshot, hidden } = self;
        let id = *id;
        let (sim, shared) = (&session.sim, &session.shared);
        let Some(w) = app.window(id) else { return false };
        let focused = w.input().focused();
        let scale = w.scale_factor() as f32;
        let mouse = w.input().mouse_position();
        round.events(app.events().iter().filter(|e| e.window == id), mouse, glass.is_some(), shared);
        let (active, present) = round.input(glass, focused, sim, shared);
        let Some(w) = app.window(id) else { return false };
        // Captures asked for by now are answered from what comes next; the
        // eyes' need a frame that started after they were asked for, unless
        // frames are held: then the last one.
        let began = crate::time::now_ns();
        let held = shared.gate.held();
        round.asked(glass, shared);
        // Opened under the slot's lock: the app closes a ring's handles only
        // once the slot no longer names them. (A panic here does not poison
        // the lock: crate::shared::Mutex.)
        let slot = {
            let slot = shared.slot.lock().unwrap();
            unsafe { canvas.open(&slot) };
            slot.clone()
        };
        shared.window_sees.store(canvas.sees(&slot) && !round.broken(), Ordering::SeqCst);
        // While its frames fail, what it cannot read is left to its next good
        // frame or, once it is broken, to the graphics backend. Not when that
        // does not come: the app waits, or is in another process (Windows).
        let alone = round.broken() && (shared.gate.waiting() || cfg!(windows) && crate::remote::IS_SERVER.load(Ordering::SeqCst));
        answer_eyes(canvas, shared, &slot, if held { began } else { slot.started }, round.error.is_some() && !alone);
        let (ww, wh) = w.size();
        let swapchain = w.swapchain().filter(|_| ww > 0 && wh > 0);
        let Some(sc) = swapchain else {
            // Minimized: nothing to draw, so nothing fails either.
            if !round.broken() {
                round.error = None;
            }
            std::thread::sleep(Duration::from_millis(16));
            round.after(app, id, glass, shared, snapshot, slot.frames, active, began, || Err("the window is minimized: it draws nothing".into()));
            return true;
        };
        // The swapchain follows the window's size when an image is taken:
        // take it now (it keeps its size while held), and draw at its size.
        let image = match sc.acquire() {
            Ok(i) => i,
            Err(err) => {
                round.failed(shared, format!("the window's swapchain: {err}"));
                std::thread::sleep(Duration::from_millis(50));
                return true;
            }
        };
        let size = (sc.width(), sc.height());
        match canvas.ensure(size) {
            Ok(true) => {
                if let Some(g) = glass.as_mut() {
                    g.release();
                }
            }
            Ok(false) => {}
            Err(err) => {
                round.failed(shared, format!("the window's canvas failed: {err}"));
                std::thread::sleep(Duration::from_millis(100));
                return true;
            }
        }
        if glass.is_some() {
            let (maximized, minimized) = os::state(round.hwnd);
            host::tell(host::Shown { size, scale, maximized, minimized });
            // A drag on the scene does not touch the interface it crosses.
            if !round.scene.dragging() {
                host::feed(w.input());
            }
        }
        // (Any frame keeps the camera: slot.frames counts only those with eyes.)
        passthrough.tick(slot.blend, slot.started as u64);
        let shown = glass.as_ref().map_or(round.views, |g| g.views());
        let views = &slot.views;
        // Where: the place the interface leaves, or the whole window.
        let stage = match glass.as_mut() {
            Some(g) => {
                let eyes = canvas.eyes_aspect().filter(|_| slot.latest_value > 0);
                let r = g.frame(glass::Now {
                    aspect: if shown.centre && views.len() == 2 { eyes.map(|_| canvas::centre_aspect(views)) } else { eyes },
                    blend: passthrough.label(),
                    frames: slot.frames,
                    active,
                    present,
                    focused,
                    switching: round.switching,
                });
                canvas::Stage { x: r.x, y: r.y, w: r.w, h: r.h }
            }
            None => canvas::Stage { x: 0.0, y: 0.0, w: size.0 as f32, h: size.1 as f32 },
        };
        round.picture = [stage.x, stage.y, stage.w, stage.h];
        round.blend = passthrough.label().to_string();
        let drawn = (|| -> compushady::Result<bool> {
            let mut list = canvas.begin()?;
            let target = canvas.target().cloned().ok_or_else(|| compushady::Error::Value("no canvas".into()))?;
            match glass.as_mut() {
                Some(g) => g.under_gpu(&mut list, &target)?,
                None => canvas.clear(&mut list, [0.06, 0.07, 0.09, 1.0])?,
            }
            canvas.mark(&mut list, 1)?;
            let (head, now) = {
                let s = sim.lock().unwrap();
                (s.head_pose().position, [s.eye_pose(0), s.eye_pose(1)])
            };
            let amps = {
                let now = shared.now();
                let h = shared.haptics.lock().unwrap();
                [h[LEFT].shown(now), h[RIGHT].shown(now)]
            };
            let picture = passthrough.take_picture();
            let scene = canvas::Scene {
                stage,
                shown,
                slot: &slot,
                play_area: crate::devstore::current().play_area,
                head,
                now,
                amps,
                passthrough: &*passthrough,
                picture,
                depth_check: shared.depth_flip_auto.load(Ordering::Relaxed),
            };
            canvas.compose(&mut list, scene)?;
            canvas.mark(&mut list, 2)?;
            if let Some(g) = glass.as_mut() {
                g.over_gpu(&mut list)?;
            }
            canvas.mark(&mut list, 3)?;
            let t0 = Instant::now();
            let turn = canvas.submit_to(list, Some(sc))?;
            let t1 = Instant::now();
            canvas.present_to(Some(sc))?;
            let (sub, pre) = ((t1 - t0).as_secs_f32() * 1e3, t1.elapsed().as_secs_f32() * 1e3);
            if sub + pre > 100.0 {
                xlog!("slow window frame: submit {sub:.1} ms, present {pre:.1} ms");
            }
            Ok(turn)
        })();
        drop(image);
        match drawn {
            // Is the app's depth upside down against its colour? Turn it
            // over (unless XRMIMIC_DEPTH_FLIP fixed it).
            Ok(turn) => {
                round.drew(shared);
                if turn {
                    shared.depth_flip.fetch_xor(true, Ordering::Relaxed);
                }
            }
            Err(err) => {
                round.failed(shared, format!("the window's frame failed: {err}"));
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // The pointer the interface wants.
        if glass.is_some() {
            let c = host::cursor();
            if round.cursor != Some(c) {
                round.cursor = Some(c);
                w.set_cursor(xrmimic_ui::app::cursor(c));
            }
        }
        // A hidden window's frames are not paced by the screen.
        if *hidden {
            std::thread::sleep(Duration::from_millis(8));
        }
        round.after(app, id, glass, shared, snapshot, slot.frames, active, began, || canvas.read_canvas());
        // The clipboard: text the interface copied, text it asked for.
        if let Some(text) = host::take_copy() {
            if let Err(err) = app.set_clipboard_text(&text) {
                xlog!("copy: {err}");
            }
        }
        if glass.as_ref().is_some_and(|g| g.wants_paste()) {
            host::paste_text(app.clipboard_text().ok().flatten());
        }
        true
    }
}

/// The window tells a capture why the newest frame has no picture (`why`).
/// Not when only the hub's copy of it failed, on Linux in the app's process
/// without the eyes open here (`sees`): the graphics backend answers those,
/// from the app's own images. (On Windows it would give the same reason.)
fn tells(why: &str, sees: bool, server: bool) -> bool {
    cfg!(windows) || sees || server || why == NO_PROJECTION
}

/// The eye captures asked for by `time`, from the newest frame as the window
/// has it (`slot`). `failing`: its frames fail, and an answer other than a
/// picture may come from elsewhere.
fn answer_eyes(canvas: &mut Canvas, shared: &Shared, slot: &Slot, time: i64, failing: bool) {
    if !shared.eye_requests.any(time) {
        return;
    }
    let sees = canvas.sees(slot);
    let server = crate::remote::IS_SERVER.load(Ordering::SeqCst);
    let picture = match &slot.no_picture {
        Some(why) if tells(why, sees, server) => Err(why.clone()),
        Some(_) => return,
        None if slot.latest_value == 0 || !sees => {
            // Not open here: the app's graphics backend answers, unless it
            // is in another process.
            if slot.started == 0 || !server {
                return;
            }
            Err("the window could not open the app's frame textures".into())
        }
        None => canvas.read_eyes(slot, shared),
    };
    match picture {
        Ok(Some(image)) => shared.eye_requests.answer(time, &Ok(image)),
        Err(why) if failing && why != NO_PROJECTION => {}
        Err(why) => shared.eye_requests.answer(time, &Err(why)),
        // The next pass tries again, up to 3 s after the request.
        Ok(None) => {
            let late = crate::time::now_ns() - 3_000_000_000;
            let why = "the app's frames come too fast to read one back: pause them (POST /v1/clock) to capture";
            shared.eye_requests.answer(time.min(late), &Err(why.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, flags: u32, code: u32, at: (f32, f32)) -> Event {
        Event { kind, flags, window: WindowId(1), code, extra: 0, x: at.0, y: at.1 }
    }

    /// The app waits for a stuck window at the end of its session, not for long.
    #[test]
    fn a_stuck_window_holds_the_session_up_for_two_seconds() {
        let (_stuck, rx) = mpsc::channel();
        let started = Instant::now();
        Window { shared: Arc::default(), closed: Some(rx) }.stop();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(4), "{took:?}");
    }

    /// A session whose window never comes: the control API says so at once.
    #[test]
    fn a_dead_window_thread_is_reported() {
        let before = INBOX.lock().unwrap().replace(mpsc::channel().0);
        let shared = Arc::new(Shared::default());
        let sim = Arc::new(Mutex::new(SimState::new(&crate::headset::device())));
        let window = Window::spawn((0, 0), sim, shared.clone());
        *INBOX.lock().unwrap() = before;
        let state = shared.window_state.lock().unwrap().clone().expect("a state");
        assert!(!state.window && state.error.is_some(), "{state:?}");
        assert!(!shared.window_coming.load(Ordering::SeqCst));
        let started = Instant::now();
        window.stop();
        assert!(started.elapsed() < STOP, "nothing to wait for");
    }

    /// A frame that fails now and then keeps the captures waiting for the next
    /// good one; a window whose frames all fail is as good as none.
    #[test]
    fn a_window_whose_frames_fail_is_no_window() {
        let shared = Shared::default();
        shared.window_up.store(true, Ordering::SeqCst);
        shared.window_sees.store(true, Ordering::SeqCst);
        let state = || shared.window_state.lock().unwrap().clone().expect("a state");
        let asked = shared.window_requests.ask();
        let mut round = Round::new(0, false);
        for _ in 0..3 {
            for _ in 1..BROKEN {
                round.failed(&shared, "device lost".into());
            }
            assert!(state().window && state().error.as_deref() == Some("device lost"), "{:?}", state());
            round.drew(&shared);
        }
        assert!(asked.try_recv().is_err() && shared.window_requests.any(i64::MAX), "it still waits");
        assert!(shared.window_up.load(Ordering::SeqCst));

        for _ in 0..BROKEN {
            round.failed(&shared, "device lost".into());
        }
        assert!(!state().window && state().error.unwrap().contains("device lost"));
        assert!(!shared.window_up.load(Ordering::SeqCst) && !shared.window_sees.load(Ordering::SeqCst), "others answer the pictures");
        // Linux: the graphics backend, with the eyes. Windows: nobody can.
        assert_eq!(asked.try_recv().is_ok_and(|r| r.is_err()), cfg!(windows));
        // The views asked for are the backend's too.
        let ask = crate::shared::WindowRequest { depth: Some(true), ..Default::default() };
        *shared.window_request.lock().unwrap() = ask;
        round.asked(&mut None, &shared);
        assert_eq!(*shared.window_request.lock().unwrap(), ask);

        // It heals.
        round.drew(&shared);
        assert!(shared.window_up.load(Ordering::SeqCst));
        round.asked(&mut None, &shared);
        assert!(round.views.depth);
    }

    /// Frames held at the gate: no backend comes to answer for a broken window.
    #[test]
    fn a_broken_window_answers_while_the_app_waits() {
        let shared = Arc::new(Shared::default());
        shared.gate.set_paused(true);
        let gate = shared.gate.clone();
        let app = std::thread::spawn(move || gate.pass());
        while !shared.gate.waiting() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut round = Round::new(0, false);
        (0..BROKEN).for_each(|_| round.failed(&shared, "device lost".into()));
        let asked = shared.window_requests.ask();
        round.failed(&shared, "device lost".into());
        shared.gate.open();
        app.join().unwrap();
        assert!(asked.try_recv().expect("an answer").is_err());
    }

    /// A failed hub copy is no answer while the app's backend can read the
    /// frame itself.
    #[test]
    #[cfg(not(windows))]
    fn a_failed_copy_leaves_the_eyes_to_the_backend() {
        assert!(!tells("quad layer 0 ring: no memory", false, false));
        assert!(tells("quad layer 0 ring: no memory", true, false), "the window has the eyes: nobody else answers");
        assert!(tells("quad layer 0 ring: no memory", false, true), "the app is in another process");
        assert!(tells(crate::shared::NO_PROJECTION, false, false));
    }

    /// The window's events reach the simulated user: drags, the wheel, held
    /// keys, the keys that act at once, closing (no interface here: all of
    /// it is the scene's).
    #[test]
    fn window_events_drive_the_user() {
        let shared = Arc::new(Shared::default());
        let sim = Arc::new(Mutex::new(SimState::new(&crate::headset::device())));
        let mut round = Round::new(0, false);
        let key = |k: K, down: bool| event(EventKind::KEY, down as u32, k.0, (0.0, 0.0));
        let events = [
            key(K::W, true),
            // A repeat (flags 2) changes nothing.
            event(EventKind::KEY, 3, K::W.0, (0.0, 0.0)),
            event(EventKind::MOUSE_BUTTON, 1, MouseButton::LEFT.0, (100.0, 100.0)),
            event(EventKind::MOUSE_MOVE, 0, 0, (130.0, 110.0)),
            event(EventKind::MOUSE_BUTTON, 0, MouseButton::LEFT.0, (130.0, 110.0)),
            event(EventKind::MOUSE_MOVE, 0, 0, (200.0, 200.0)),
            event(EventKind::WHEEL, 0, 0, (0.0, 40.0)),
            key(K::H, true),
            key(K::H, false),
            key(K::P, true),
            key(K::TAB, true),
        ];
        round.events(events.iter(), Some((200.0, 200.0)), false, &shared);
        let (_, present) = round.input(&mut None, true, &sim, &shared);
        {
            let input = shared.input.lock().unwrap();
            let f = input.frame;
            assert_eq!((f.mouse_dx, f.mouse_dy, f.zoom, f.move_forward), (30.0, 10.0, 2.0, 1.0));
            assert!(input.toggle, "Tab: the other hand");
        }
        assert!(shared.hands.load(Ordering::SeqCst), "H: the controllers put down");
        assert!(!present, "P: the headset taken off");
        assert!(!shared.close_requested.load(Ordering::SeqCst));

        // Focus goes: nothing stays held. Closing ends the session.
        let events = [key(K::D, true), event(EventKind::FOCUSED, 0, 0, (0.0, 0.0)), event(EventKind::CLOSE_REQUESTED, 0, 0, (0.0, 0.0))];
        round.events(events.iter(), None, false, &shared);
        round.input(&mut None, true, &sim, &shared);
        let f = shared.input.lock().unwrap().frame;
        assert_eq!((f.move_forward, f.move_right), (0.0, 0.0));
        assert!(shared.close_requested.load(Ordering::SeqCst));
    }
}
