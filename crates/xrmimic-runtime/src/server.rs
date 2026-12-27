//! `xrmimic-server`: the simulated headset in a process of its own, for apps
//! whose runtime is started with XRMIMIC_SERVER=local (crate::remote).
//!
//! Each app session gets a [`LocalHeadset`] here (the simulated user and its
//! thread, the window, the frame clock), so the window, the Device and Input
//! tabs and the control API (XRMIMIC_CONTROL, set for the server) work as
//! they do in-process. The app's runtime keeps its swapchains and copies each
//! frame into shared textures as before; it sends their handle values, and
//! the server takes the handles out of the app's process (`DuplicateHandle`)
//! and gives them to the window. Frames are never copied. On Linux the app
//! sends the file descriptors of the hub's images instead (crate::pipe::unix);
//! with no display there is no window, and the control API's pictures are
//! read from those images here.

use crate::control::{ControlledSession, SessionInfo};
use crate::headset::{FrameGate, FrameTarget, Headset, HeadsetControl, HeadsetOptions, LastControl, LocalHeadset};
#[cfg(windows)]
use crate::pipe::server::{close, ClientProcess, Listener};
#[cfg(unix)]
use crate::pipe::unix::{FdStore, Listener};
use crate::pipe::{recv, send, Hello, Push, Reply, Request, Role, Stream, UserState, PROTOCOL};
use crate::shared::Mutex;
use crate::xlog;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A session the server runs a headset for.
struct ServerSession {
    id: u64,
    headset: Mutex<LocalHeadset>,
    target: FrameTarget,
    gate: Arc<FrameGate>,
    control: Arc<dyn HeadsetControl>,
    period_ns: i64,
    info: Mutex<SessionInfo>,
    ended: AtomicBool,
    /// Handles taken from the app: (ring generation, its value) -> ours, kept
    /// while the session lives. The generation is part of the key because the
    /// app closes a ring's handles when it remakes the ring, and Windows hands
    /// the same values out again.
    #[cfg(windows)]
    handles: Mutex<HashMap<(u64, usize), usize>>,
    /// Linux: the descriptors the app sent.
    #[cfg(unix)]
    fds: Mutex<FdStore>,
    /// Linux, no window: the frames opened for the control API's pictures.
    #[cfg(target_os = "linux")]
    reader: Mutex<Option<Reader>>,
}

impl ControlledSession for ServerSession {
    fn info(&self) -> Option<SessionInfo> {
        if self.ended.load(Ordering::SeqCst) {
            return None;
        }
        let i = self.info.lock().unwrap();
        Some(SessionInfo {
            handle: i.handle,
            state: i.state.clone(),
            running: i.running,
            frame: i.frame,
            shown: i.shown,
            app: i.app.clone(),
            profile: i.profile.clone(),
            bound: i.bound.clone(),
        })
    }

    fn control(&self) -> Option<Arc<dyn HeadsetControl>> {
        (!self.ended.load(Ordering::SeqCst)).then(|| self.control.clone())
    }

    fn gate(&self) -> Option<Arc<FrameGate>> {
        (!self.ended.load(Ordering::SeqCst)).then(|| self.gate.clone())
    }

    fn clock(&self) -> (bool, i64) {
        (self.control.stepped(), self.period_ns)
    }
}

/// An app process: its connections share these sessions.
struct Client {
    #[cfg(windows)]
    process: ClientProcess,
    sessions: Mutex<HashMap<u64, Arc<ServerSession>>>,
    /// Its newest session's control: the next one keeps its user.
    last: LastControl,
    gone: AtomicBool,
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

/// The session's user and headset state now (numbered while the headset is held).
fn user_state(s: &ServerSession) -> UserState {
    let h = s.headset.lock().unwrap();
    UserState {
        seq: NEXT_SEQ.fetch_add(1, Ordering::SeqCst),
        user: h.user(),
        hands: h.hands(),
        close_requested: h.close_requested(),
        depth_flip: s.target.depth_flip.load(Ordering::Relaxed),
        stepped: h.stepped(),
    }
}

/// Serve until the process is stopped. Returns a process exit code.
pub fn run() -> i32 {
    crate::log::panics();
    crate::remote::IS_SERVER.store(true, Ordering::SeqCst);
    let path = crate::pipe::pipe_path();
    xlog!("xrmimic-server on {path}");
    let listener = match Listener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            xlog!("server: cannot open {path}: {e}");
            eprintln!("xrmimic-server: cannot open {path}: {e}");
            return 1;
        }
    };
    // (Once the pipe is ours: a second server must not write over the first one's XRMIMIC_CONTROL_FILE.)
    crate::control::start_once();
    let e = listen(listener);
    xlog!("server: cannot open {path}: {e}");
    1
}

/// Serve each client on a thread of its own; returns why no more can come.
fn listen(listener: Listener) -> std::io::Error {
    let clients: Arc<Mutex<HashMap<u64, Arc<Client>>>> = Arc::new(Mutex::new(HashMap::new()));
    loop {
        let (conn, pid) = match listener.accept() {
            Ok(c) => c,
            Err(e) => return e,
        };
        let clients = clients.clone();
        let _ = std::thread::Builder::new().name("xrmimic-server-client".into()).spawn(move || {
            if let Err(e) = serve(conn, pid, &clients) {
                xlog!("server: client {pid}: {e}");
            }
        });
    }
}

fn serve(mut conn: Stream, pid: u32, clients: &Mutex<HashMap<u64, Arc<Client>>>) -> std::io::Result<()> {
    let hello: Hello = recv(&mut conn)?;
    if hello.protocol != PROTOCOL {
        return Err(std::io::Error::other(format!("protocol {} (this server speaks {PROTOCOL})", hello.protocol)));
    }
    let client = {
        let mut c = clients.lock().unwrap();
        match c.get(&hello.client) {
            Some(c) => c.clone(),
            // (The app is gone already: nothing would ever forget it again.)
            None if hello.role == Role::Gate => return Err(std::io::Error::other("waits of an app that is not connected")),
            None => {
                let new = Arc::new(Client {
                    #[cfg(windows)]
                    process: ClientProcess::open(pid)?,
                    sessions: Mutex::new(HashMap::new()),
                    last: Mutex::new(None),
                    gone: AtomicBool::new(false),
                });
                c.insert(hello.client, new.clone());
                new
            }
        }
    };
    match hello.role {
        Role::Requests => {
            xlog!("server: app process {pid} connected");
            // Whatever goes wrong in a request, its sessions end below.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| requests(&mut conn, &client, hello.role)))
                .unwrap_or_else(|_| Err(std::io::Error::other("a request panicked")));
            disconnected(&client);
            clients.lock().unwrap().remove(&hello.client);
            xlog!("server: app process {pid} disconnected");
            r
        }
        Role::Pushes => pushes(&mut conn, &client),
        Role::Gate => requests(&mut conn, &client, hello.role),
    }
}

/// The app is gone (or broke the protocol): end its sessions, forget its user.
fn disconnected(client: &Client) {
    client.gone.store(true, Ordering::SeqCst);
    let sessions: Vec<_> = client.sessions.lock().unwrap().drain().map(|(_, s)| s).collect();
    for s in sessions {
        end_session(&s);
    }
    crate::headset::forget_app(&client.last);
}

fn requests(conn: &mut Stream, client: &Client, role: Role) -> std::io::Result<()> {
    loop {
        let req: Request = match recv(conn) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof || e.raw_os_error() == Some(109) => return Ok(()),
            #[cfg(unix)]
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => return Ok(()),
            Err(e) => return Err(e),
        };
        // Linux: the descriptors that came with it (a frame's).
        #[cfg(unix)]
        let fds = conn.take_fds();
        #[cfg(windows)]
        let fds = ();
        let reply = match req {
            // (Sessions end with the Requests connection: only it makes them.)
            req if role == Role::Gate && !matches!(req, Request::PassGate { .. }) => {
                Reply::Error { message: "only waits for frames here".into() }
            }
            req => handle(req, client, fds),
        };
        send(conn, &reply)?;
    }
}

fn session(client: &Client, id: u64) -> Option<Arc<ServerSession>> {
    client.sessions.lock().unwrap().get(&id).cloned()
}

/// Retired rings' descriptors stay this many frames (the window may be
/// opening them), as the app's hub keeps the rings.
#[cfg(unix)]
const FD_LINGER: u64 = 30;

#[cfg(windows)]
type Received = ();
#[cfg(unix)]
type Received = Vec<std::os::fd::OwnedFd>;

/// A test hook an app may set here: not the ones that name a file to write
/// or a runtime to make the system's (the app may be sandboxed; those work
/// from the server's own environment).
fn hook_allowed(name: &str, value: &str) -> bool {
    name.starts_with("XRMIMIC_TEST_")
        && !matches!(name, "XRMIMIC_TEST_SNAPSHOT" | "XRMIMIC_TEST_SWITCH_TO")
        // Upper case only: Windows takes any spelling for the same variable.
        && name.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b'_'))
        && !value.contains('\0')
}

/// Every ring the slot names has textures (the window indexes them).
fn whole(slot: &crate::gfx::Slot) -> bool {
    (slot.generation == 0 || !slot.handles.is_empty())
        && slot.quads.iter().all(|q| !q.handles.is_empty())
        && slot.depth.iter().all(|d| !d.handles.is_empty())
        && slot.focus.iter().all(|f| !f.handles.is_empty())
}

#[cfg_attr(windows, allow(unused_variables))]
fn handle(req: Request, client: &Client, fds: Received) -> Reply {
    match req {
        Request::Device => Reply::Device { device: crate::headset::device() },
        Request::StartSession { app_name, hands, depth_flip, depth_flip_auto, luid, test_env, #[cfg(unix)] uuid } => {
            // The window reads its test hooks from this process's environment.
            for (k, v) in test_env {
                if !hook_allowed(&k, &v) {
                    xlog!("server: {k:?} is not taken from an app: set it for xrmimic-server");
                    continue;
                }
                xlog!("server: test hook {k}={v}");
                std::env::set_var(k, v);
            }
            let id = NEXT_SESSION.fetch_add(1, Ordering::SeqCst);
            let target = LocalHeadset::frame_target();
            // Linux: the window opens its device on the app's GPU.
            #[cfg(unix)]
            {
                target.slot.lock().unwrap().uuid = uuid;
            }
            let options = HeadsetOptions {
                app_name: app_name.clone(),
                hands,
                depth_flip,
                depth_flip_auto,
            };
            let headset = LocalHeadset::start(target.clone(), luid, options, &client.last, crate::time::now_ns());
            let period_ns = headset.period_ns();
            let s = Arc::new(ServerSession {
                id,
                gate: headset.frame_gate(),
                control: headset.control(),
                headset: Mutex::new(headset),
                target,
                period_ns,
                info: Mutex::new(SessionInfo {
                    handle: id,
                    state: "IDLE".into(),
                    running: false,
                    frame: 0,
                    shown: 0,
                    app: app_name.clone(),
                    profile: None,
                    bound: Vec::new(),
                }),
                ended: AtomicBool::new(false),
                #[cfg(windows)]
                handles: Mutex::new(HashMap::new()),
                #[cfg(unix)]
                fds: Mutex::new(FdStore::new(FD_LINGER)),
                #[cfg(target_os = "linux")]
                reader: Mutex::new(None),
            });
            client.sessions.lock().unwrap().insert(id, s.clone());
            crate::control::register(id, s);
            xlog!("server: session {id} for {app_name:?}");
            Reply::Started { session: id, period_ns }
        }
        Request::PassGate { session: id } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            s.gate.pass();
            Reply::Ok
        }
        Request::WaitFrame { session: id, last_wake, now, on_grid } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            let wake = s.headset.lock().unwrap().next_wake(last_wake, now, on_grid);
            Reply::Wake { wake, user: user_state(&s) }
        }
        Request::Frame { session: id, mut slot, frame, shown } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            #[cfg(windows)]
            let taken = take_handles(&s, client, &mut slot).map_err(|e| format!("frame handles: {e}"));
            #[cfg(unix)]
            let taken = s.fds.lock().unwrap().take(&mut slot, fds);
            let taken = taken.and_then(|()| if whole(&slot) { Ok(()) } else { Err("a frame without its textures".into()) });
            if let Err(message) = taken {
                // Not shown: captures say so, instead of the frame before.
                s.target.slot.lock().unwrap().blank(slot.started, &message);
                #[cfg(target_os = "linux")]
                answer_pictures(&s);
                return Reply::Error { message };
            }
            *s.target.slot.lock().unwrap() = slot;
            #[cfg(target_os = "linux")]
            answer_pictures(&s);
            // Recordings (crate::record) take the user as each frame ends.
            s.headset.lock().unwrap().frame_submitted(frame, shown);
            let mut i = s.info.lock().unwrap();
            i.frame = frame;
            i.shown = shown;
            Reply::Ok
        }
        Request::State { session: id, state, running } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            s.headset.lock().unwrap().report_state(&state, running);
            let mut i = s.info.lock().unwrap();
            i.state = state;
            i.running = running;
            Reply::Ok
        }
        Request::Dpad { session: id, dpads } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            let named = dpads.into_iter().map(|(hand, pad, active)| (hand, if pad { "trackpad" } else { "thumbstick" }, active)).collect();
            s.headset.lock().unwrap().report_dpad(named);
            Reply::Ok
        }
        Request::Profile { session: id, profile, bound } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            s.headset.lock().unwrap().report_profile(&profile, bound.clone());
            let mut i = s.info.lock().unwrap();
            i.profile = (!profile.is_empty()).then_some(profile);
            i.bound = bound;
            Reply::Ok
        }
        Request::Haptic { session: id, hand, vibration } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            if hand > 1 {
                return Reply::Error { message: format!("no hand {hand}") };
            }
            let stopped = s.headset.lock().unwrap().haptic(hand, vibration);
            Reply::Haptic { stopped }
        }
        Request::RequestClose { session: id } => {
            let Some(s) = session(client, id) else { return no_session(id) };
            s.headset.lock().unwrap().request_close();
            Reply::Ok
        }
        Request::EndSession { session: id } => {
            let s = client.sessions.lock().unwrap().remove(&id);
            if let Some(s) = s {
                end_session(&s);
            }
            Reply::Ok
        }
    }
}

fn no_session(id: u64) -> Reply {
    Reply::Error { message: format!("no session {id}") }
}

fn end_session(s: &ServerSession) {
    s.ended.store(true, Ordering::SeqCst);
    crate::control::unregister(s.id, s.control.states());
    let stop = s.headset.lock().unwrap().shutdown();
    if let Some(stop) = stop {
        stop();
    }
    #[cfg(windows)]
    for (_, ours) in s.handles.lock().unwrap().drain() {
        close(ours);
    }
    // The pictures' device lets the images go, then the descriptors close.
    #[cfg(target_os = "linux")]
    s.reader.lock().unwrap().take();
    #[cfg(unix)]
    {
        *s.fds.lock().unwrap() = FdStore::new(FD_LINGER);
    }
    xlog!("server: session {} ended", s.id);
}

/// Replace the app's handle values in a frame's slot with handles of this
/// process (taken once per handle and kept while the session lives).
#[cfg(windows)]
fn take_handles(s: &ServerSession, client: &Client, slot: &mut crate::gfx::Slot) -> std::io::Result<()> {
    let mut map = s.handles.lock().unwrap();
    let mut take = |generation: u64, h: &mut usize| -> std::io::Result<()> {
        if *h == 0 {
            return Ok(());
        }
        let ours = match map.get(&(generation, *h)) {
            Some(o) => *o,
            None => {
                let o = client.process.take(*h)?;
                map.insert((generation, *h), o);
                o
            }
        };
        *h = ours;
        Ok(())
    };
    for h in slot.handles.iter_mut() {
        take(slot.generation, h)?;
    }
    take(slot.generation, &mut slot.fence)?;
    for q in slot.quads.iter_mut() {
        for h in q.handles.iter_mut() {
            take(q.generation, h)?;
        }
    }
    for d in slot.depth.iter_mut() {
        for h in d.handles.iter_mut() {
            take(d.generation, h)?;
        }
    }
    if let Some(f) = slot.focus.as_mut() {
        for h in f.handles.iter_mut() {
            take(f.generation, h)?;
        }
    }
    Ok(())
}

/// The user and the headset's state for each of the app's sessions, every
/// few milliseconds, and the device when it changes.
fn pushes(conn: &mut Stream, client: &Client) -> std::io::Result<()> {
    let mut device = crate::headset::device();
    while !client.gone.load(Ordering::SeqCst) {
        let now = crate::headset::device();
        if now != device {
            device = now;
            send(conn, &Push::Device { device: device.clone() })?;
        }
        let sessions: Vec<_> = client.sessions.lock().unwrap().values().cloned().collect();
        for s in sessions {
            send(conn, &Push::User { session: s.id, user: user_state(&s) })?;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}

/// Linux: the session's frames opened on a device of this process, for the
/// control API's pictures when there is no window to answer them.
#[cfg(target_os = "linux")]
struct Reader {
    canvas: crate::canvas::Canvas,
    _device: compushady::Device,
}

/// No window (no display): answer the control API's eye and window
/// pictures from the frame just sent (the window picture is the eyes).
#[cfg(target_os = "linux")]
fn answer_pictures(s: &ServerSession) {
    let shared = &s.target;
    // The window answers them (or will, once it is up).
    if shared.window_up.load(Ordering::SeqCst) || shared.window_coming.load(Ordering::SeqCst) {
        return;
    }
    // No views at all here: the frames come as eyes only.
    *shared.window_request.lock().unwrap() = Default::default();
    {
        let mut state = shared.window_state.lock().unwrap();
        // Why there is none stays said.
        let error = state.take().and_then(|s| s.error);
        *state = Some(crate::shared::WindowState { window: false, hidden: true, no_depth: true, error, ..Default::default() });
    }
    // Captures while frames are held come between frames: keep this frame's
    // pictures (crate::headset answers from them).
    let keep = shared.may_hold();
    let slot = shared.slot.lock().unwrap().clone();
    let until = shared.answers_until(slot.started);
    let due = shared.eye_requests.any(until) || shared.window_requests.any(until);
    if !due && !keep {
        shared.frame_ended(slot.started, None, true, true);
        return;
    }
    let picture = (|| -> crate::shared::Picture {
        if let Some(why) = &slot.no_picture {
            return Err(why.clone());
        }
        if slot.generation == 0 {
            return Err("the app sends no frames to the server (no frame hub)".into());
        }
        let mut reader = s.reader.lock().unwrap();
        if reader.is_none() {
            let device = crate::canvas::vulkan::device_on(slot.uuid).map_err(|e| format!("a device on the app's GPU: {e}"))?;
            let canvas = crate::canvas::Canvas::new(&device).map_err(|e| e.to_string())?;
            *reader = Some(Reader { canvas, _device: device });
        }
        let r = reader.as_mut().unwrap();
        unsafe { r.canvas.open(&slot) };
        // (The app waits for this frame's reply: it overwrites nothing.)
        r.canvas.read_eyes(&slot, shared)?.ok_or_else(|| "the frame was overwritten".to_string())
    })();
    shared.frame_ended(slot.started, Some((picture.clone(), picture)), true, true);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::remote::{Connection, RemoteHeadset};
    use serde_json::json;
    use std::sync::mpsc;

    /// A session would open the headset window here: the test is skipped.
    fn display() -> bool {
        let found = ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()));
        if found {
            eprintln!("a display: skipped (it would open the headset window)");
        }
        found
    }

    fn client() -> Client {
        Client { sessions: Default::default(), last: Mutex::new(None), gone: AtomicBool::new(false) }
    }

    fn start(client: &Client) -> u64 {
        let start = Request::StartSession {
            app_name: "test".into(),
            hands: false,
            depth_flip: false,
            depth_flip_auto: false,
            luid: (0, 0),
            uuid: [0; 16],
            test_env: Vec::new(),
        };
        let Reply::Started { session, .. } = handle(start, client, Vec::new()) else { panic!("not started") };
        session
    }

    fn end(client: &Client, session: u64) {
        handle(Request::EndSession { session }, client, Vec::new());
    }

    /// Two apps on one server: each one's next session has its own user.
    #[test]
    fn an_app_starts_again_with_its_own_user() {
        let _one = crate::session_tests::one();
        if display() {
            return;
        }
        let api = |op: &str, body| crate::control::call(op, &body).unwrap_or_else(|e| panic!("{op}: {}", e.message()));
        let now = || {
            let s = api("state", json!({}))["session"].take();
            (s["user"]["head"]["position"][0].as_f64().unwrap(), s["presence"] == true, s["clock"]["paused"] == true)
        };
        let (a, b) = (client(), client());
        let id = start(&a);
        api("head", json!({ "position": [1.0, 1.6, 0.0] }));
        end(&a, id);
        let id_b = start(&b);
        assert_eq!(now(), (0.0, true, false), "another app's first session");
        api("head", json!({ "position": [5.0, 1.6, 0.0] }));
        api("presence", json!({ "present": false }));
        api("clock", json!({ "paused": true }));
        api("keys", json!({ "down": "w" }));
        let id = start(&a);
        assert_eq!(now(), (1.0, true, false), "as this app left them");
        assert_eq!(api("keys", json!({}))["held"], json!([]));
        end(&a, id);
        assert_eq!(api("keys", json!({}))["held"], json!(["w"]), "the running session keeps its keys");
        end(&b, id_b);
        let id_b = start(&b);
        assert_eq!(now(), (5.0, false, true));
        assert_eq!(api("keys", json!({}))["held"], json!(["w"]));
        end(&b, id_b);
    }

    /// Requests between sessions change the user the app's next one starts
    /// with: with the app gone there is none, and they say so.
    #[test]
    fn an_app_gone_leaves_no_user_to_change() {
        let _one = crate::session_tests::one();
        if display() {
            return;
        }
        let presence = || crate::control::call("presence", &json!({ "present": false })).map_err(|e| e.status);
        let clock = || crate::control::call("clock", &json!({ "paused": true })).map_err(|e| e.status);
        let (a, b) = (client(), client());
        let id = start(&a);
        end(&a, id);
        let id = start(&b);
        end(&b, id);
        disconnected(&a);
        assert!(presence().is_ok() && clock().is_ok(), "the app with the newest session is still there");
        disconnected(&b);
        assert_eq!((presence().err(), clock().err()), (Some(409), Some(409)));
    }

    /// A frame whose descriptors do not come: a held capture gives the
    /// reason, not the frame before.
    #[test]
    fn a_frame_not_taken_is_not_the_one_before() {
        let _one = crate::session_tests::one();
        if display() {
            return;
        }
        let client = client();
        let id = start(&client);
        let s = session(&client, id).unwrap();
        for _ in 0..5000 {
            if !s.target.window_coming.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let before = Ok(crate::shared::Image { width: 1, height: 1, bgra: vec![0; 4] });
        s.target.frame_ended(1, Some((before.clone(), before)), true, true);
        s.gate.set_paused(true);
        let slot = crate::gfx::Slot { generation: 1, started: 2, handles: vec![crate::vk::Handle { fd: 9, ..Default::default() }], ..Default::default() };
        let reply = handle(Request::Frame { session: id, slot, frame: 1, shown: 1 }, &client, Vec::new());
        assert!(matches!(reply, Reply::Error { .. }));
        let eyes = s.control.capture_eyes(Duration::from_millis(1));
        end(&client, id);
        assert!(eyes.as_ref().is_err_and(|e| e.contains("missing")), "{:?}", eyes.err());
    }

    /// A server on a socket of its own, and a session of this process on it.
    /// (One test: the socket's name belongs to the whole process.)
    #[test]
    fn an_app_and_its_server() {
        let _one = crate::session_tests::one();
        std::env::set_var("XRMIMIC_SERVER_PIPE", format!("test-{}", std::process::id()));
        // No window, whatever display this machine has.
        std::env::set_var("XRMIMIC_HIDDEN", "1");
        let listener = Listener::bind(&crate::pipe::pipe_path()).unwrap();
        std::thread::spawn(move || listen(listener));
        let conn = Arc::new(Connection::open().unwrap());
        let options = HeadsetOptions { app_name: "app".into(), hands: false, depth_flip: false, depth_flip_auto: false };
        let mut headset = RemoteHeadset::start(conn.clone(), LocalHeadset::frame_target(), (0, 0), options).unwrap();
        let session = crate::control::current().unwrap();
        let gate = session.gate().unwrap();
        let id = session.info().unwrap().handle;

        // A held frame waits, and the app's other calls do not.
        gate.set_paused(true);
        let wait = |headset: &RemoteHeadset| {
            let (tx, rx) = mpsc::channel();
            let pass = headset.pass_gate();
            std::thread::spawn(move || {
                pass();
                let _ = tx.send(());
            });
            rx
        };
        let waiting = wait(&headset);
        assert!(waiting.recv_timeout(Duration::from_millis(200)).is_err(), "the frame is held");
        assert!(gate.waiting());
        headset.report_state("FOCUSED", true);
        assert_eq!(session.info().unwrap().state, "FOCUSED");
        gate.step(1);
        waiting.recv_timeout(Duration::from_secs(5)).expect("a step lets it through");
        headset.next_wake(0, 0, false);
        assert_eq!(gate.passed(), 1, "one frame, counted once");

        // What a client may not do.
        assert!(!hook_allowed("XRMIMIC_SCRIPT", "a.rhai"));
        assert!(!hook_allowed("XRMIMIC_TEST_SNAPSHOT", "a.bmp"));
        assert!(!hook_allowed("XRMIMIC_TEST_snapshot", "a.bmp"), "the same variable on Windows");
        assert!(!hook_allowed("XRMIMIC_TEST_A=B", "1"));
        assert!(hook_allowed("XRMIMIC_TEST_MOVE", "1"));
        assert!(conn.call(&Request::Haptic { session: id, hand: 2, vibration: None }).is_err());
        let slot = crate::gfx::Slot { generation: 1, started: 1, ..Default::default() };
        assert!(conn.call(&Request::Frame { session: id, slot, frame: 1, shown: 1 }).is_err(), "a ring of no textures");
        assert!(conn.call(&Request::Haptic { session: id, hand: 1, vibration: None }).is_ok(), "and the session goes on");

        // The session's end lets a held frame go.
        let waiting = wait(&headset);
        assert!(waiting.recv_timeout(Duration::from_millis(200)).is_err());
        headset.shutdown().unwrap()();
        waiting.recv_timeout(Duration::from_secs(5)).expect("the end of the session lets it go");
        assert!(session.info().is_none());
        std::fs::remove_file(crate::pipe::pipe_path()).unwrap();
    }
}
