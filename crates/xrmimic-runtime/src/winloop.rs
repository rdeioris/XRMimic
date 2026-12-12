//! The headset window in a compushady window (winit, `utils::window`): the
//! glass interface around the app's picture (crate::canvas), the scene's
//! keyboard and mouse (crate::sceneinput), the control API's pictures. One
//! loop meant for every platform; Linux runs it today (Windows still has
//! crate::window).
//!
//! winit allows one event loop per process, and it cannot move between
//! threads: one thread ("xrmimic-window") keeps the App for the life of the
//! process and opens a window for each session, closing it when the session
//! stops.

use crate::canvas::{self, Canvas};
use crate::glass::{self, linux as host};
use crate::passthrough::Passthrough;
use crate::sceneinput::{self, Action, Scene};
use crate::shared::Shared;
use crate::xlog;
use compushady::utils::window::{App, CursorIcon, Event, EventKind, Key as K, MouseButton, Theme, WindowDesc, WindowId};
use compushady::Device;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use xrmimic_core::sim::{SimState, LEFT, RIGHT};

/// A session's window, as the headset starts and stops it.
pub struct Window {
    shared: Arc<Shared>,
    /// Hung up by the window thread once the session's window is closed.
    closed: Option<mpsc::Receiver<()>>,
}

/// A session for the window thread.
struct Session {
    sim: Arc<Mutex<SimState>>,
    shared: Arc<Shared>,
    /// Dropped when the window is closed.
    _closed: mpsc::Sender<()>,
}

/// The window thread's inbox (it starts with the first session).
static INBOX: Mutex<Option<mpsc::Sender<Session>>> = Mutex::new(None);

impl Window {
    /// Open the session's window on the window thread.
    pub fn spawn(sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> Window {
        let (tx, rx) = mpsc::channel();
        let session = Session { sim, shared: shared.clone(), _closed: tx };
        let mut inbox = INBOX.lock().unwrap();
        if inbox.is_none() {
            let (itx, irx) = mpsc::channel();
            match std::thread::Builder::new().name("xrmimic-window".into()).spawn(move || serve(irx)) {
                Ok(_) => *inbox = Some(itx),
                Err(e) => xlog!("window thread: {e}"),
            }
        }
        let sent = inbox.as_ref().is_some_and(|i| i.send(session).is_ok());
        Window { shared, closed: sent.then_some(rx) }
    }

    /// The session stopped: close its window.
    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(rx) = self.closed.take() {
            if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_secs(10)) {
                xlog!("the headset window did not close within 10 s");
            }
        }
    }
}

/// The window thread: the App, and a window for each session in turn.
fn serve(inbox: mpsc::Receiver<Session>) {
    pin();
    let mut app = match App::new() {
        Ok(a) => Some(a),
        Err(e) => {
            xlog!("no headset window (headless): {e}");
            None
        }
    };
    for s in inbox {
        if s.shared.stop.load(Ordering::SeqCst) {
            continue;
        }
        let Some(app) = app.as_mut() else { continue };
        if let Err(e) = run(app, &s.sim, &s.shared) {
            xlog!("window thread failed: {e}");
        }
        s.shared.window_up.store(false, Ordering::SeqCst);
    }
}

/// The thread runs this library's code until the process ends: the library
/// must stay loaded (the OpenXR loader unloads runtimes it no longer uses).
#[cfg(unix)]
fn pin() {
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(pin as *const libc::c_void, &mut info) == 0 || info.dli_fname.is_null() {
            return;
        }
        // Built into a program (tests, examples): nothing unloads it.
        let path = std::path::PathBuf::from(std::ffi::OsStr::from_encoded_bytes_unchecked(std::ffi::CStr::from_ptr(info.dli_fname).to_bytes()));
        if std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()) == path.canonicalize().ok() {
            return;
        }
        if libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_NOLOAD | libc::RTLD_NODELETE).is_null() {
            xlog!("the runtime could not keep itself loaded: its window thread may outlive it");
        }
    }
}

#[cfg(not(unix))]
fn pin() {}

/// The window's device: on the app's GPU, where the hub's frames open; any
/// GPU when there is no hub (the interface only).
fn device(shared: &Shared) -> Result<Device, String> {
    let uuid = shared.slot.lock().unwrap().uuid;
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

fn cursor_icon(c: xrmimic_ui::ui::Cursor) -> CursorIcon {
    match c {
        xrmimic_ui::ui::Cursor::Arrow => CursorIcon::Default,
        xrmimic_ui::ui::Cursor::Hand => CursorIcon::Pointer,
        xrmimic_ui::ui::Cursor::Text => CursorIcon::Text,
    }
}

/// The views without the interface, as the tests set them (the mask off
/// for snapshots unless XRMIMIC_TEST_MASK=1, as their pictures assume).
fn plain_views() -> glass::Views {
    let on = |name: &str| std::env::var_os(name).is_some_and(|v| v != "0");
    glass::Views {
        depth: on("XRMIMIC_TEST_DEPTH_VIEW"),
        centre: on("XRMIMIC_TEST_CENTRE_VIEW"),
        reproject: on("XRMIMIC_TEST_REPROJECT"),
        mask: std::env::var("XRMIMIC_TEST_MASK").map(|v| v != "0").unwrap_or(snapshot_path().is_none()),
    }
}

/// What the loop keeps from frame to frame besides the drawing.
struct Round {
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
}

impl Round {
    fn new() -> Round {
        Round {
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

    /// Closing the headset ends the session; the runtime closes the window
    /// once the app has ended it.
    fn end_session(&mut self, shared: &Shared) {
        if !std::mem::replace(&mut self.ended, true) {
            xlog!("headset window closed: ending the session");
        }
        shared.close_requested.store(true, Ordering::SeqCst);
        self.scene.lose();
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

    /// After the frame is shown: the control API's view switches and window
    /// pictures (`image`: the window's picture as it is now), the tests'
    /// snapshot, the title.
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
        image: impl Fn() -> Result<crate::shared::Image, String>,
    ) {
        let views = std::mem::take(&mut *shared.view_request.lock().unwrap());
        match glass.as_mut() {
            Some(g) => g.request(views),
            None => {
                let v = &mut self.views;
                for (at, want) in [&mut v.depth, &mut v.centre, &mut v.reproject].into_iter().zip(views) {
                    if let Some(on) = want {
                        *at = on;
                    }
                }
            }
        }
        let waiting = std::mem::take(&mut *shared.window_requests.lock().unwrap());
        if !waiting.is_empty() {
            let image = image();
            for tx in waiting {
                let _ = tx.send(image.clone());
            }
        }
        if let Some(path) = snapshot {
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
                "XRMimic - switching the system OpenXR runtime".to_string()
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

/// One session's window: open it, draw it until the session stops, close it.
fn run(app: &mut App, sim: &Arc<Mutex<SimState>>, shared: &Arc<Shared>) -> Result<(), String> {
    let e = |e: compushady::Error| e.to_string();
    let started = Instant::now();
    let device = device(shared)?;
    let device_ms = started.elapsed().as_secs_f32() * 1e3;
    let snapshot = snapshot_path();
    // Glass is the whole interface; without it (tests photographing the
    // picture alone) the picture fills the window.
    let mut glass = None;
    if glass::wanted(snapshot.is_some()) {
        let made = xrmimic_ui::gpu::Renderer::new(&device)
            .map_err(e)
            .and_then(|r| unsafe { glass::Glass::new(host::Handle(0), glass::Paint::Gpu(r), shared.clone(), sim.clone()) });
        match made {
            Ok(g) => glass = Some(g),
            Err(err) => xlog!("glass interface failed, showing the picture alone: {err}"),
        }
    }
    // What was asked of a window before this one is not this one's.
    let _ = host::take_asks();
    let _ = host::take_copy();
    // The size it had, in logical pixels (the scale is the window's, known
    // once it is made). Placement, the smallest size and maximizing are not
    // compushady's to give: the window system places it.
    let (lw, lh) = glass.as_ref().map(|g| g.wanted_size()).unwrap_or((1464.0, 768.0));
    let desc = WindowDesc {
        title: "XRMimic".into(),
        width: lw.round() as u32,
        height: lh.round() as u32,
        format: canvas::FORMAT,
        num_buffers: 3,
        close_on_request: false,
        theme: Some(Theme::Dark),
        ..Default::default()
    };
    let id = app.create_window(&device, &desc).map_err(e)?;
    let scale = app.window(id).map_or(1.0, |w| w.scale_factor() as f32);
    if (scale - 1.0).abs() > 0.01 {
        if let Some(w) = app.window(id) {
            w.set_size((lw * scale).round() as u32, (lh * scale).round() as u32);
        }
    }
    let r = draw(app, id, &device, glass, sim, shared, &snapshot, started, device_ms);
    shared.window_up.store(false, Ordering::SeqCst);
    if let Some(w) = app.window_mut(id) {
        w.close();
    }
    // The window goes at the next poll.
    let _ = app.poll();
    xlog!("window closed");
    r
}

/// The window's frames until the session stops.
#[allow(clippy::too_many_arguments)]
fn draw(
    app: &mut App,
    id: WindowId,
    device: &Device,
    mut glass: Option<glass::Glass>,
    sim: &Arc<Mutex<SimState>>,
    shared: &Arc<Shared>,
    snapshot: &Option<std::path::PathBuf>,
    started: Instant,
    device_ms: f32,
) -> Result<(), String> {
    let mut canvas = Canvas::new(device).map_err(|e| e.to_string())?;
    let mut round = Round::new();
    let mut passthrough = Passthrough::new();
    // A frame that fails says so, the first few times.
    let mut failures = 0u32;
    shared.window_up.store(true, Ordering::SeqCst);
    xlog!(
        "window up (compushady on {}, {}; device in {device_ms:.0} ms, all in {:.0} ms)",
        device.info().name,
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) { "Wayland" } else { "X11" },
        started.elapsed().as_secs_f32() * 1e3
    );
    while !shared.stop.load(Ordering::SeqCst) {
        app.poll().map_err(|e| e.to_string())?;
        let Some(w) = app.window(id) else { break };
        let focused = w.input().focused();
        let scale = w.scale_factor() as f32;
        let mouse = w.input().mouse_position();
        round.events(app.events().iter().filter(|e| e.window == id), mouse, glass.is_some(), shared);
        let (active, present) = round.input(&mut glass, focused, sim, shared);
        let Some(w) = app.window(id) else { break };
        let slot = shared.slot.lock().unwrap().clone();
        let (ww, wh) = w.size();
        let swapchain = w.swapchain().filter(|_| ww > 0 && wh > 0);
        let Some(sc) = swapchain else {
            // Minimized: nothing to draw.
            std::thread::sleep(Duration::from_millis(16));
            round.after(app, id, &mut glass, shared, snapshot, slot.frames, active, || canvas.read_canvas());
            continue;
        };
        // The swapchain follows the window's size at its next image: take it
        // now, and draw at its size.
        let size = match sc.acquire() {
            Ok(_) => (sc.width(), sc.height()),
            Err(err) => {
                failures += 1;
                if failures <= 5 {
                    xlog!("the window's swapchain: {err}");
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        match canvas.ensure(size) {
            Ok(true) => {
                if let Some(g) = &mut glass {
                    g.release();
                }
            }
            Ok(false) => {}
            Err(err) => {
                xlog!("the window's canvas failed: {err}");
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        }
        if glass.is_some() {
            host::tell(host::Shown { size, scale, maximized: false, minimized: false });
            // A drag on the scene does not touch the interface it crosses.
            if !round.scene.dragging() {
                host::feed(w.input());
            }
        }
        unsafe { canvas.open(&slot) };
        passthrough.tick(slot.blend, slot.frames);
        let shown = glass.as_ref().map_or(round.views, |g| g.views());
        let views = &slot.views;
        // Where: the place the interface leaves, or the whole window.
        let stage = match &mut glass {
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
        let drawn = (|| -> compushady::Result<bool> {
            let mut list = canvas.begin()?;
            let target = canvas.target().cloned().ok_or_else(|| compushady::Error::Value("no canvas".into()))?;
            match &mut glass {
                Some(g) => g.under_gpu(&mut list, &target)?,
                None => canvas.clear(&mut list, [0.06, 0.07, 0.09, 1.0])?,
            }
            canvas.mark(&mut list, 1)?;
            let (head, now) = {
                let s = sim.lock().unwrap();
                (s.head_pose().position, [s.eye_pose(0), s.eye_pose(1)])
            };
            let amps = {
                let now = crate::time::now_ns();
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
                passthrough: &passthrough,
                picture,
                depth_check: shared.depth_flip_auto.load(Ordering::Relaxed),
            };
            canvas.compose(&mut list, scene)?;
            canvas.mark(&mut list, 2)?;
            if let Some(g) = &mut glass {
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
        match drawn {
            // Is the app's depth upside down against its colour? Turn it
            // over (unless XRMIMIC_DEPTH_FLIP fixed it).
            Ok(turn) => {
                if turn {
                    shared.depth_flip.fetch_xor(true, Ordering::Relaxed);
                }
            }
            Err(err) => {
                failures += 1;
                if failures <= 5 {
                    xlog!("window frame failed: {err}");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // The pointer the interface wants.
        if glass.is_some() {
            let c = host::cursor();
            if round.cursor != Some(c) {
                round.cursor = Some(c);
                w.set_cursor(cursor_icon(c));
            }
        }
        round.after(app, id, &mut glass, shared, snapshot, slot.frames, active, || canvas.read_canvas());
        // Eye captures, from the frame as the window has it.
        if slot.latest_value > 0 {
            let waiting = std::mem::take(&mut *shared.eye_requests.lock().unwrap());
            if !waiting.is_empty() {
                let image = canvas.read_eyes(slot.latest);
                for tx in waiting {
                    let _ = tx.send(image.clone());
                }
            }
        }
        // The clipboard: text the interface copied, text it asked for.
        if let Some(text) = host::take_copy() {
            if let Err(err) = app.set_clipboard_text(&text) {
                xlog!("copy: {err}");
            }
        }
        if glass.as_ref().is_some_and(|g| g.wants_paste()) {
            host::paste_text(app.clipboard_text().ok().flatten());
        }
    }
    // The canvas and the interface go before the window.
    drop(canvas);
    drop(glass);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, flags: u32, code: u32, at: (f32, f32)) -> Event {
        Event { kind, flags, window: WindowId(1), code, extra: 0, x: at.0, y: at.1 }
    }

    /// The window's events reach the simulated user as the Win32 window's
    /// messages do: drags, the wheel, held keys, the keys that act at once,
    /// closing (no interface here: all of it is the scene's).
    #[test]
    fn window_events_drive_the_user() {
        let shared = Arc::new(Shared::default());
        let sim = Arc::new(Mutex::new(SimState::new(&crate::headset::device())));
        let mut round = Round::new();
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
