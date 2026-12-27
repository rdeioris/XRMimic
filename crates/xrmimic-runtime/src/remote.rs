//! The runtime's headset in another process: `xrmimic-server` on this
//! machine (XRMIMIC_SERVER=local; its pipe or socket: XRMIMIC_SERVER_PIPE).
//!
//! Two connections per app process: one for requests and their replies (one
//! at a time), one for the server's pushes (the user, many times a second;
//! the device when it changes), read by a thread into a mirror; and one per
//! session for its waits while the server holds frames back (`pass_gate`), so
//! the app's other calls go on meanwhile. Poses come from the mirror, so the
//! many space and view calls never wait for the server; the frame clock does
//! (`next_wake`). After each frame the shared textures' handle values go to
//! the server, which opens them itself (Windows), or their file descriptors
//! when the server does not have them yet (Linux, crate::pipe::unix).

use crate::headset::{FrameGate, FrameTarget, Headset, HeadsetControl, HeadsetOptions};
use crate::pipe::{connect, recv, send, Hello, Push, Reply, Request, Role, Stream, UserState, PROTOCOL};
use crate::shared::{Image, Mutex};
use crate::xlog;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, OnceLock};
use std::time::Duration;
use xrmimic_core::device::DeviceProfile;
use xrmimic_core::haptics::{HapticState, Vibration};
use xrmimic_core::math::Pose;
use xrmimic_core::sim::{ControllerInput, SessionLimit, SimState};

/// What the server sent last for a session.
type SessionMirror = UserState;

#[derive(Default)]
struct Mirror {
    device: Option<DeviceProfile>,
    sessions: HashMap<u64, SessionMirror>,
}

impl Mirror {
    /// Keep the newer of what is held and `user`.
    fn update(&mut self, session: u64, user: UserState) {
        if self.sessions.get(&session).is_none_or(|m| m.seq < user.seq) {
            self.sessions.insert(session, user);
        }
    }
}

pub struct Connection {
    requests: Mutex<Stream>,
    mirror: Arc<(Mutex<Mirror>, Condvar)>,
    /// This process, on each of its connections.
    client: u64,
}

static CONNECTION: OnceLock<Option<Arc<Connection>>> = OnceLock::new();

/// Set in xrmimic-server itself: it is the headset, whatever its environment says.
pub static IS_SERVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// XRMIMIC_SERVER asks for the server (and this is not the server).
pub fn wanted() -> bool {
    !IS_SERVER.load(Ordering::SeqCst) && std::env::var_os("XRMIMIC_SERVER").is_some()
}

/// The connection to the server, if XRMIMIC_SERVER asks for one (made once
/// per process; None if it is not asked for or cannot be made).
pub fn connection() -> Option<Arc<Connection>> {
    CONNECTION
        .get_or_init(|| {
            if IS_SERVER.load(Ordering::SeqCst) {
                return None;
            }
            let want = std::env::var("XRMIMIC_SERVER").ok()?;
            if want != "local" {
                xlog!("XRMIMIC_SERVER={want:?}: only \"local\" is supported");
                return None;
            }
            match Connection::open() {
                Ok(c) => Some(Arc::new(c)),
                Err(e) => {
                    xlog!("cannot reach xrmimic-server on {}: {e}", crate::pipe::pipe_path());
                    None
                }
            }
        })
        .clone()
}

impl Connection {
    pub(crate) fn open() -> std::io::Result<Connection> {
        let client = (std::process::id() as u64) << 32 | (crate::time::now_ns() as u64 & 0xffff_ffff);
        let requests = Self::attach(Role::Requests, client)?;
        let mut pushes = Self::attach(Role::Pushes, client)?;
        // The thread below outlives the instance: keep this DLL loaded.
        crate::control::pin_module();
        let mirror: Arc<(Mutex<Mirror>, Condvar)> = Arc::default();
        let m = mirror.clone();
        std::thread::Builder::new().name("xrmimic-server-pushes".into()).spawn(move || loop {
            let push: Push = match recv(&mut pushes) {
                Ok(p) => p,
                Err(e) => {
                    xlog!("xrmimic-server connection lost: {e}");
                    return;
                }
            };
            let mut g = m.0.lock().unwrap();
            match push {
                Push::User { session, user } => g.update(session, user),
                Push::Device { device } => g.device = Some(device),
            }
            m.1.notify_all();
        })?;
        let c = Connection { requests: Mutex::new(requests), mirror, client };
        match c.call(&Request::Device)? {
            Reply::Device { device } => c.mirror.0.lock().unwrap().device = Some(device),
            other => return Err(std::io::Error::other(format!("unexpected reply {other:?}"))),
        }
        xlog!("headset: xrmimic-server on {}", crate::pipe::pipe_path());
        Ok(c)
    }

    /// A connection to the server for `role`.
    fn attach(role: Role, client: u64) -> std::io::Result<Stream> {
        let mut conn = connect(Duration::from_secs(2))?;
        send(&mut conn, &Hello { protocol: PROTOCOL, pid: std::process::id(), role, client })?;
        Ok(conn)
    }

    pub(crate) fn call(&self, req: &Request) -> std::io::Result<Reply> {
        Self::call_on(&self.requests, req)
    }

    fn call_on(conn: &Mutex<Stream>, req: &Request) -> std::io::Result<Reply> {
        let mut conn = conn.lock().unwrap();
        send(&mut *conn, req)?;
        Self::reply(&mut conn)
    }

    /// A request with file descriptors (Linux).
    #[cfg(unix)]
    fn call_fds(&self, req: &Request, fds: &[std::os::fd::RawFd]) -> std::io::Result<Reply> {
        let mut conn = self.requests.lock().unwrap();
        crate::pipe::unix::send_fds(&mut conn, req, fds)?;
        Self::reply(&mut conn)
    }

    fn reply(conn: &mut Stream) -> std::io::Result<Reply> {
        match recv(conn)? {
            Reply::Error { message } => Err(std::io::Error::other(message)),
            r => Ok(r),
        }
    }

    /// The server's device.
    pub fn device(&self) -> Option<DeviceProfile> {
        self.mirror.0.lock().unwrap().device.clone()
    }

    /// A session's mirror, waiting up to a second for the first push.
    fn session(&self, id: u64) -> Option<SessionMirror> {
        let (lock, cond) = &*self.mirror;
        let g = lock.lock().unwrap();
        let (g, _) = cond
            .wait_timeout_while(g, Duration::from_secs(1), |m| !m.sessions.contains_key(&id))
            .unwrap_or_else(|e| e.into_inner());
        g.sessions.get(&id).cloned()
    }
}

/// A session's headset on the server.
pub struct RemoteHeadset {
    conn: Arc<Connection>,
    session: u64,
    target: FrameTarget,
    period_ns: i64,
    /// When the last frame started.
    wake: i64,
    gate: Arc<FrameGate>,
    /// For [`Headset::pass_gate`] alone.
    waits: Arc<Mutex<Stream>>,
    ended: bool,
    /// The dpads last told to the server (the app reports them every sync).
    dpad: Mutex<Vec<(usize, bool, [bool; 5])>>,
    /// Linux: which of the frames' descriptors the server holds.
    #[cfg(unix)]
    fds: Mutex<crate::pipe::unix::FdSender>,
}

impl RemoteHeadset {
    pub fn start(conn: Arc<Connection>, target: FrameTarget, luid: (u32, i32), options: HeadsetOptions) -> std::io::Result<RemoteHeadset> {
        target.depth_flip.store(options.depth_flip, Ordering::Relaxed);
        let waits = Arc::new(Mutex::new(Connection::attach(Role::Gate, conn.client)?));
        let req = Request::StartSession {
            app_name: options.app_name,
            hands: options.hands,
            depth_flip: options.depth_flip,
            depth_flip_auto: options.depth_flip_auto,
            luid,
            // The hub knows its GPU before the first frame.
            #[cfg(unix)]
            uuid: target.slot.lock().unwrap().uuid,
            test_env: std::env::vars().filter(|(k, _)| k.starts_with("XRMIMIC_TEST_")).collect(),
        };
        match conn.call(&req)? {
            Reply::Started { session, period_ns } => Ok(RemoteHeadset {
                conn,
                session,
                target,
                period_ns,
                wake: crate::time::to_xr(crate::time::now_ns()),
                gate: Arc::new(FrameGate::default()),
                waits,
                ended: false,
                dpad: Mutex::default(),
                #[cfg(unix)]
                fds: Mutex::default(),
            }),
            other => Err(std::io::Error::other(format!("unexpected reply {other:?}"))),
        }
    }

    fn mirror(&self) -> Option<SessionMirror> {
        self.conn.session(self.session)
    }

    fn tell(&self, req: Request) {
        if let Err(e) = self.conn.call(&req) {
            xlog!("xrmimic-server: {e}");
        }
    }
}

impl Headset for RemoteHeadset {
    fn user(&self) -> SimState {
        self.mirror().map(|m| m.user).unwrap_or_else(|| SimState::new(&crate::headset::device()))
    }

    fn hands(&self) -> bool {
        self.mirror().is_some_and(|m| m.hands)
    }

    fn report_profile(&self, profile: &str, bound: Vec<(String, String)>) {
        self.tell(Request::Profile { session: self.session, profile: profile.to_string(), bound });
    }

    fn haptic(&self, hand: usize, vibration: Option<Vibration>) -> bool {
        match self.conn.call(&Request::Haptic { session: self.session, hand, vibration }) {
            Ok(Reply::Haptic { stopped }) => stopped,
            _ => false,
        }
    }

    fn now(&self) -> i64 {
        if self.stepped() {
            self.wake
        } else {
            crate::time::to_xr(crate::time::now_ns())
        }
    }

    fn frame_gate(&self) -> Arc<FrameGate> {
        // The server holds frames back (`pass_gate`); nothing waits here.
        self.gate.clone()
    }

    fn pass_gate(&self) -> Box<dyn FnOnce() + Send> {
        let (waits, session) = (self.waits.clone(), self.session);
        Box::new(move || {
            // (A lost server is logged by the pushes' thread.)
            let _ = Connection::call_on(&waits, &Request::PassGate { session });
        })
    }

    fn next_wake(&mut self, last_wake: i64, now: i64, on_grid: bool) -> i64 {
        self.wake = match self.conn.call(&Request::WaitFrame { session: self.session, last_wake, now, on_grid }) {
            Ok(Reply::Wake { wake, user }) => {
                let (lock, cond) = &*self.conn.mirror;
                lock.lock().unwrap().update(self.session, user);
                cond.notify_all();
                wake
            }
            _ => (last_wake + self.period_ns).max(now),
        };
        self.wake
    }

    fn period_ns(&self) -> i64 {
        self.period_ns
    }

    fn stepped(&self) -> bool {
        self.mirror().is_some_and(|m| m.stepped)
    }

    fn close_requested(&self) -> bool {
        self.mirror().is_some_and(|m| m.close_requested)
    }

    fn request_close(&self) {
        self.tell(Request::RequestClose { session: self.session });
    }

    fn control(&self) -> Arc<dyn HeadsetControl> {
        Arc::new(NoControl(self.user()))
    }

    fn frame_submitted(&self, frame: u64, shown: u64) {
        // The window's depth check may have turned the depth over.
        if let Some(m) = self.mirror() {
            self.target.depth_flip.store(m.depth_flip, Ordering::Relaxed);
        }
        let slot = self.target.slot.lock().unwrap().clone();
        #[cfg(windows)]
        self.tell(Request::Frame { session: self.session, slot, frame, shown });
        #[cfg(unix)]
        {
            let mut sender = self.fds.lock().unwrap();
            let (fds, held) = sender.outgoing(&slot);
            match self.conn.call_fds(&Request::Frame { session: self.session, slot, frame, shown }, &fds) {
                Ok(_) => sender.done(Some(held)),
                Err(e) => {
                    xlog!("xrmimic-server: {e}");
                    sender.done(None);
                }
            }
        }
    }

    fn report_dpad(&self, dpad: Vec<(usize, &'static str, [bool; 5])>) {
        let dpads: Vec<_> = dpad.into_iter().map(|(hand, on, active)| (hand, on == "trackpad", active)).collect();
        let mut last = self.dpad.lock().unwrap();
        if *last != dpads {
            *last = dpads.clone();
            self.tell(Request::Dpad { session: self.session, dpads });
        }
    }

    fn report_state(&self, state: &str, running: bool) {
        self.tell(Request::State { session: self.session, state: state.to_string(), running });
    }

    fn shutdown(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        if self.ended {
            return None;
        }
        self.ended = true;
        let (conn, session) = (self.conn.clone(), self.session);
        Some(Box::new(move || {
            let _ = conn.call(&Request::EndSession { session });
        }))
    }
}

/// The control API is the server's when the headset runs there.
struct NoControl(SimState);

impl HeadsetControl for NoControl {
    fn user(&self) -> SimState {
        self.0.clone()
    }
    fn held_inputs(&self) -> [ControllerInput; 2] {
        [ControllerInput::default(); 2]
    }
    fn set_head(&self, _: Option<[f32; 3]>, _: Option<f32>, _: Option<f32>) {}
    fn set_gaze(&self, _: Option<f32>, _: Option<f32>) {}
    fn set_gaze_tracked(&self, _: bool) {}
    fn set_present(&self, _: bool) {}
    fn limit_session(&self, _: SessionLimit) {}
    fn recenter(&self, _: bool) {}
    fn held_by_control(&self, _: usize) -> ControllerInput {
        ControllerInput::default()
    }
    fn hold_input(&self, _: usize, _: ControllerInput) {}
    fn place_controller(&self, _: usize, _: Option<Pose>) {}
    fn set_hands(&self, _: bool) {}
    fn hands(&self) -> bool {
        false
    }
    fn now(&self) -> i64 {
        crate::time::now_ns()
    }
    fn haptics(&self) -> [HapticState; 2] {
        [HapticState::default(); 2]
    }
    fn haptic_log(&self) -> [Vec<crate::shared::HapticEvent>; 2] {
        [Vec::new(), Vec::new()]
    }
    fn dpad(&self) -> Vec<(usize, &'static str, [bool; 5])> {
        Vec::new()
    }
    fn states(&self) -> Vec<String> {
        Vec::new()
    }
    fn request_window(&self, _: crate::shared::WindowRequest) {}
    fn window_state(&self) -> Option<crate::shared::WindowState> {
        None
    }
    fn scene(
        &self,
        _: &mut dyn FnMut(&mut crate::sceneinput::Scene) -> Vec<crate::sceneinput::Action>,
    ) -> Vec<crate::sceneinput::Action> {
        Vec::new()
    }
    fn set_active_hand(&self, _: usize) {}
    fn capture_eyes(&self, _: Duration) -> Result<Image, String> {
        Err("the headset runs in xrmimic-server: use its control API".into())
    }
    fn capture_window(&self, _: Duration) -> Result<Image, String> {
        Err("the headset runs in xrmimic-server: use its control API".into())
    }
    fn depth_flip(&self) -> (bool, bool) {
        (false, false)
    }
    fn set_stepped(&self, _: bool) {}
    fn stepped(&self) -> bool {
        false
    }
    fn request_close(&self) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A script may turn the stepped clock on and off in a running session.
    #[test]
    fn the_time_follows_the_servers_clock() {
        let (sock, waits) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Arc::new(Connection { requests: Mutex::new(Stream::new(sock)), mirror: Arc::default(), client: 0 });
        let headset = RemoteHeadset {
            conn: conn.clone(),
            session: 1,
            target: crate::headset::LocalHeadset::frame_target(),
            period_ns: 10,
            wake: 5,
            gate: Arc::default(),
            waits: Arc::new(Mutex::new(Stream::new(waits))),
            ended: false,
            dpad: Mutex::default(),
            fds: Mutex::default(),
        };
        for (seq, stepped) in [(1, false), (2, true), (3, false)] {
            let user = SimState::new(&DeviceProfile::quest2());
            let state = UserState { seq, user, hands: false, close_requested: false, depth_flip: false, stepped };
            conn.mirror.0.lock().unwrap().update(1, state);
            assert_eq!(headset.now() == 5, stepped);
        }
    }
}
