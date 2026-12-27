//! The control API: a small HTTP + JSON server for tests and tools, to drive
//! the simulated user and read what the app does while it runs.
//!
//! Off unless XRMIMIC_CONTROL is set to an address (`127.0.0.1:0` picks a
//! free port; the address taken is logged and, with XRMIMIC_CONTROL_FILE,
//! written to that file). XRMIMIC_CONTROL_TOKEN makes every request carry
//! `Authorization: Bearer <token>`; without it, requests from web pages are
//! refused (from_a_web_page) and any other local program may use the API. The
//! server lives in the app's process, so it cannot open inside Chrome's
//! sandbox (an AppContainer cannot listen).
//!
//! The API (JSON in and out; the newest session; between two sessions of an
//! app, what sets the user acts on the one the next session starts with):
//!
//! | Request | Does |
//! | --- | --- |
//! | `GET /v1/state` | device, session state, limit and frame, the states of the last session that ended (`last_session`), app, interaction profile and bindings, the user (presence, head, eyes, gaze, controllers: aim, grip and palm poses, inputs), haptics, the clock, the depth (`upside_down`: read that way; `checked`: the window may turn it over) |
//! | `POST /v1/head` `{position?, yaw?, pitch?}` | move and turn the head (STAGE, metres and radians) |
//! | `POST /v1/eyes` `{yaw?, pitch?, tracked?}` | where the eyes look, relative to the head (radians; XR_EXT_eye_gaze_interaction), and whether the headset sees them |
//! | `POST /v1/presence` `{present}` | put the headset on or take it off (XR_EXT_user_presence; off: FOCUSED becomes VISIBLE) |
//! | `POST /v1/session` `{limit}` | the furthest the session may go, from now on (with xrmimic-server: from the app's next call): `VISIBLE`, `SYNCHRONIZED`, `IDLE` (standby), `LOSS_PENDING`; `FOCUSED` lifts it. `RESTART`: standby, lifted already when the app calls xrEndSession, which readies the session again |
//! | `POST /v1/recenter` `{stage?}` | LOCAL and LOCAL_FLOOR (with `stage`, STAGE too) start under the head: the app gets the event, then the first frame that shows it |
//! | `POST /v1/controller/{left,right}` `{input?, replace?, put?}` | hold inputs on a controller (merged into what is held unless `replace`); `put`: an aim pose `{position, orientation?}` to put it down at, or `null` to give it back to the head |
//! | `POST /v1/hands` `{on}` | put the controllers down (tracked hands) or pick them up |
//! | `POST /v1/device` `{preset?, settings?}` | a device preset, or settings lines as the Device tab saves them; `next_session` in the reply names what the session keeps until the next one |
//! | `POST /v1/views` `{depth?, centre?, reproject?, mask?}` | the window's views and lens mask |
//! | `POST /v1/window` `{panel?, tab?, help?}` (and the views' keys) | the window's inspector panel, its tab (`input`, `device`, `calls`, `library`), the shortcuts sheet |
//! | `POST /v1/keys` `{down?, up?, press?, release_all?, drag?, wheel?}` | the scene's keyboard and mouse, as the window's user has them: keys held or let go, pressed once; a drag `{kind, dx, dy}` (`look`, `pan`, `hand`, `hand_turn`), wheel notches |
//! | `POST /v1/active_hand` `{hand}` | the hand the keyboard drives (Tab) |
//! | `GET /v1/calls?name=&since=&limit=` | the OpenXR calls the app made (the Calls tab), newest last: the newest `limit`; `truncated`: more match; `dropped`: some that would match are no longer kept |
//! | `POST /v1/close` | close the headset, as closing its window does: the app is asked to quit |
//! | `POST /v1/clock` `{paused?, step?, wait?}` | hold frames back, allow `step` more (409 unless held), `wait` until they have ended (408 after 10 s without a frame: what is left of the step is taken back); between sessions only `paused`, for the next one |
//! | `GET /v1/wait?frame=N&state=FOCUSED&timeout_ms=` | until the app has ended frame N and/or the session is in that state; a state alone also counts when the session only passed through it since the request, or ended with it |
//! | `GET /v1/capture/eyes?format=png\|bmp` | the eyes side by side, as the app drew them, of a frame that starts after the request (while frames are held: of the last one ended); 504 with the reason when there is no such picture, never an older one |
//! | `GET /v1/capture/window?format=png\|bmp` | the headset window, drawn after the request (Linux without a window: the eyes, or their depth in the Depth view); 504 likewise |
//! | `POST /v1/user` `{head?, yaw?, pitch?, eyes?, eyes_tracked?, present?, hands?, left?, right?}` | set the user exactly (what a recording's `set_user` lines do): head position, yaw and pitch, the eyes' `[yaw, pitch]` and whether they are seen, worn, hands; per hand `{put?: pose\|null, input?}` |
//! | `POST /v1/script` `{source? \| path?, async?}` | run a test script (crate::script); the report when it ends, or `{running}` at once with `async` |
//! | `POST /v1/script/stop` | stop the running script (it ends failed, "stopped") |
//! | `GET /v1/script` | whether a script runs, and the last report |
//! | `POST /v1/record` `{on, path?}` | record the user as frames end; off: write the recording (a script) and return its path and text |
//!
//! A key that is not listed, or a value of another kind, is a 400 that names
//! it, and nothing is changed.
//!
//! The same operations are plain functions over JSON ([`call`]) that test
//! scripts call directly.

use crate::headset::{self, FrameGate, HeadsetControl};
use crate::state::rt;
use crate::xlog;
use openxr_sys as xr;
use serde_json::{json, Value};
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};
use xrmimic_core::device::DeviceProfile;
use xrmimic_core::math::{Pose, Quat, Vec3};
use xrmimic_core::sim::{ControllerInput, SessionLimit, LEFT, RIGHT};

static STARTED: std::sync::Once = std::sync::Once::new();

/// Start the server once per process, if XRMIMIC_CONTROL asks for one.
pub fn start_once() {
    STARTED.call_once(|| {
        let Ok(addr) = std::env::var("XRMIMIC_CONTROL") else { return };
        let token = match std::env::var("XRMIMIC_CONTROL_TOKEN") {
            Ok(t) if !t.is_empty() => Some(t),
            Err(std::env::VarError::NotPresent) => None,
            // A secret that did not get through must not turn the check off.
            _ => {
                xlog!("control API: off: XRMIMIC_CONTROL_TOKEN is set but empty or not text (unset it to run without a token)");
                return;
            }
        };
        let server = match tiny_http::Server::http(&addr) {
            Ok(s) => s,
            Err(e) => {
                xlog!("control API: cannot listen on {addr}: {e} (inside Chrome's sandbox it cannot)");
                return;
            }
        };
        let ip = server.server_addr().to_ip();
        let local = ip.map(|a| a.to_string()).unwrap_or(addr);
        xlog!("control API on http://{local}/v1/");
        if token.is_none() && ip.is_some_and(|a| !a.ip().is_loopback()) {
            xlog!("control API: open to the network without XRMIMIC_CONTROL_TOKEN: whoever reaches it can run scripts and write files here");
        }
        // The server's threads outlive the instance: keep this DLL loaded for
        // the rest of the process, or a loader that unloads the runtime when
        // its last instance goes (Unreal makes and drops one at start-up)
        // leaves them running code that is gone.
        pin_module();
        if let Some(file) = std::env::var_os("XRMIMIC_CONTROL_FILE") {
            if let Err(e) = std::fs::write(&file, &local) {
                xlog!("control API: cannot write {}: {e}", std::path::Path::new(&file).display());
            }
        }
        let server = Arc::new(server);
        let _ = std::thread::Builder::new().name("xrmimic-control".into()).spawn(move || {
            for request in server.incoming_requests() {
                let token = token.clone();
                // One thread a request: waits and captures block.
                let _ = std::thread::Builder::new().name("xrmimic-control-request".into()).spawn(move || {
                    respond(request, token.as_deref());
                });
            }
        });
    });
}

struct Reply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

fn json_reply(status: u16, v: Value) -> Reply {
    Reply { status, content_type: "application/json", body: v.to_string().into_bytes() }
}

fn error(status: u16, message: impl Into<String>) -> Reply {
    json_reply(status, json!({ "error": message.into() }))
}

/// A failed operation: the HTTP status and the JSON body to answer with.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub body: Value,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> ApiError {
        ApiError { status, body: json!({ "error": message.into() }) }
    }

    /// The error's text (its body's "error", or the whole body).
    pub fn message(&self) -> String {
        match self.body["error"].as_str() {
            Some(m) => m.to_string(),
            None => self.body.to_string(),
        }
    }
}

impl From<String> for ApiError {
    fn from(message: String) -> ApiError {
        ApiError::new(400, message)
    }
}

impl From<&str> for ApiError {
    fn from(message: &str) -> ApiError {
        ApiError::new(400, message)
    }
}

pub type ApiResult = Result<Value, ApiError>;

/// The largest request body taken (a script's source is the longest there is).
const MAX_BODY: u64 = 8 << 20;

fn respond(mut request: tiny_http::Request, token: Option<&str>) {
    // Dropping a request, tiny_http allocates what is unread of the length it
    // announced: a made-up one would end the process. Leave that one unanswered.
    if let Some(n) = request.body_length().filter(|n| *n as u64 > 8 * MAX_BODY) {
        xlog!("control API: ignored a request that announced a body of {n} bytes");
        std::mem::forget(request);
        return;
    }
    let reply = handle(&mut request, token);
    let header = tiny_http::Header::from_bytes(&b"Content-Type"[..], reply.content_type.as_bytes()).unwrap();
    let response = tiny_http::Response::from_data(reply.body).with_status_code(reply.status).with_header(header);
    let _ = request.respond(response);
}

/// Why a request looks like a web page's: a browser says where a page's
/// request comes from (Origin, Sec-Fetch-Site; `none` is an address the user
/// typed), and a page that points its own domain at this machine (DNS
/// rebinding) still names that domain as the Host.
fn from_a_web_page(headers: &[tiny_http::Header]) -> Option<&'static str> {
    let value = |name: &'static str| headers.iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str());
    if value("Origin").is_some() || value("Sec-Fetch-Site").is_some_and(|s| s != "none") {
        Some("a web page's request")
    } else if value("Host").is_some_and(|h| !local_host(h)) {
        Some("a public host name (use the IP address or localhost)")
    } else {
        None
    }
}

/// A Host no web site can have: an IP address, a name without a dot, or one
/// under a suffix the public DNS never serves.
fn local_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let name = name.trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
    name.parse::<std::net::IpAddr>().is_ok()
        || name.ends_with(".home.arpa")
        || name.rsplit_once('.').is_none_or(|(_, suffix)| matches!(suffix, "localhost" | "local" | "internal" | "lan"))
}

fn handle(request: &mut tiny_http::Request, token: Option<&str>) -> Reply {
    if let Some(t) = token {
        let want = format!("Bearer {t}");
        let ok = request.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == want);
        if !ok {
            return error(401, "missing or wrong Authorization: Bearer <XRMIMIC_CONTROL_TOKEN>");
        }
    } else if let Some(why) = from_a_web_page(request.headers()) {
        return error(403, format!("{why}: without XRMIMIC_CONTROL_TOKEN, web pages may not use the control API"));
    }
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    // The query's values as JSON (numbers where they read as numbers).
    let query: Value = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| kv.split_once('=').unwrap_or((kv, "")))
        .map(|(k, v)| (k.to_string(), v.parse::<f64>().ok().filter(|n| n.is_finite()).map_or_else(|| json!(v), |n| json!(n))))
        .collect();
    let mut bytes = Vec::new();
    if request.as_reader().take(MAX_BODY + 1).read_to_end(&mut bytes).is_err() {
        return error(400, "unreadable body");
    }
    if bytes.len() as u64 > MAX_BODY {
        return error(413, format!("body over {} MiB", MAX_BODY >> 20));
    }
    let body: Value = if bytes.trim_ascii().is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return error(400, format!("body is not JSON: {e}")),
        }
    };
    let method = request.method().as_str().to_string();
    let result = match (method.as_str(), path) {
        ("GET", "/v1/capture/eyes") => return capture_reply(&query, false).unwrap_or_else(|e| json_reply(e.status, e.body)),
        ("GET", "/v1/capture/window") => return capture_reply(&query, true).unwrap_or_else(|e| json_reply(e.status, e.body)),
        ("GET", p) if p.starts_with("/v1/") && matches!(&p[4..], "state" | "wait" | "script" | "calls") => {
            let op = if &p[4..] == "script" { "script/status" } else { &p[4..] };
            call(op, &query)
        }
        ("POST", p) if p.starts_with("/v1/") && !matches!(&p[4..], "state" | "wait" | "script/status") => call(&p[4..], &body),
        _ => return error(404, format!("no {method} {path}; see GET /v1/state and the list in control.rs")),
    };
    match result {
        Ok(v) => json_reply(200, v),
        Err(e) => json_reply(e.status, e.body),
    }
}

/// One operation of the control API: `op` is the request's path after
/// `/v1/` (`head`, `controller/right`, `wait`...), `body` its JSON (a GET's
/// query as an object). The HTTP server and test scripts both call this.
pub fn call(op: &str, body: &Value) -> ApiResult {
    match op {
        "state" => Ok(state()),
        "head" => with_user(|c| {
            known(body, &["position", "yaw", "pitch"])?;
            c.set_head(opt(body, "position", "[x, y, z]", vec3)?, number(body, "yaw")?, number(body, "pitch")?);
            Ok(json!({ "ok": true }))
        }),
        "eyes" => with_user(|c| {
            known(body, &["yaw", "pitch", "tracked"])?;
            let (yaw, pitch, tracked) = (number(body, "yaw")?, number(body, "pitch")?, flag(body, "tracked")?);
            c.set_gaze(yaw, pitch);
            if let Some(on) = tracked {
                c.set_gaze_tracked(on);
            }
            let user = c.user();
            Ok(json!({ "ok": true, "gaze": gaze_json(&user) }))
        }),
        "presence" => with_user(|c| {
            known(body, &["present"])?;
            let on = body["present"].as_bool().ok_or("presence: {\"present\": true|false}")?;
            c.set_present(on);
            Ok(json!({ "ok": true, "present": on }))
        }),
        p if p.starts_with("controller/") => {
            let hand = hand_of(&p["controller/".len()..]).map_err(|e| ApiError::new(404, e))?;
            with_user(|c| set_controller(c, hand, body))
        }
        "session" => with_user(|c| {
            known(body, &["limit"])?;
            let name = body["limit"].as_str().unwrap_or("");
            let (name, limits) = LIMITS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).ok_or_else(|| {
                format!("session: {{\"limit\": one of {}}}", LIMITS.map(|(n, _)| n).join(", "))
            })?;
            crate::api::limit_session(c, limits)?;
            Ok(json!({ "ok": true, "limit": name }))
        }),
        "recenter" => with_user(|c| {
            known(body, &["stage"])?;
            c.recenter(flag(body, "stage")?.unwrap_or(false));
            Ok(json!({ "ok": true, "head": pose_json(&c.user().head_pose()) }))
        }),
        "hands" => with_user(|c| {
            known(body, &["on"])?;
            let on = body["on"].as_bool().ok_or("hands: {\"on\": true|false}")?;
            c.set_hands(on);
            Ok(json!({ "ok": true, "hands": on }))
        }),
        "device" => set_device(body),
        "views" | "window" => with_headset(|c| window(c, body)),
        "keys" => with_user(|c| keys(c, body)),
        "active_hand" => with_user(|c| {
            known(body, &["hand"])?;
            let hand = hand_of(body["hand"].as_str().unwrap_or(""))?;
            c.set_active_hand(hand);
            Ok(json!({ "ok": true }))
        }),
        "calls" => calls(body),
        "close" => with_headset(|c| {
            c.request_close();
            Ok(json!({ "ok": true }))
        }),
        "script/stop" => {
            let running = crate::script::running();
            crate::script::cancel();
            Ok(json!({ "ok": true, "was_running": running }))
        }
        "clock" => clock(body),
        "wait" => wait(body),
        "user" => with_user(|c| set_user(c, body)),
        "script" => crate::script::run_request(body),
        "script/status" => Ok(crate::script::status()),
        "record" => crate::record::request(body),
        _ => Err(ApiError::new(404, format!("no operation {op:?}; see the list in control.rs"))),
    }
}

/// How far `POST /v1/session` lets a session go. RESTART: standby, lifted
/// before the app has ended its session, so READY comes with xrEndSession.
const LIMITS: [(&str, &[SessionLimit]); 6] = [
    ("FOCUSED", &[SessionLimit::Focused]),
    ("VISIBLE", &[SessionLimit::Visible]),
    ("SYNCHRONIZED", &[SessionLimit::Synchronized]),
    ("IDLE", &[SessionLimit::Idle]),
    ("LOSS_PENDING", &[SessionLimit::LossPending]),
    ("RESTART", &[SessionLimit::Idle, SessionLimit::Focused]),
];

/// "left" or "right" to a hand index.
pub fn hand_of(name: &str) -> Result<usize, String> {
    match name {
        "left" => Ok(LEFT),
        "right" => Ok(RIGHT),
        other => Err(format!("no hand {other:?}: left or right")),
    }
}

/// What the control API knows of a session, wherever its headset runs.
pub struct SessionInfo {
    pub handle: u64,
    pub state: String,
    pub running: bool,
    /// Frames the app has ended, and those with a projection layer.
    pub frame: u64,
    pub shown: u64,
    pub app: String,
    pub profile: Option<String>,
    /// The app's bindings in that profile: (binding path, action name).
    pub bound: Vec<(String, String)>,
}

/// A session the control API can drive: one in this process, or one the
/// server runs for an app elsewhere (crate::server).
pub trait ControlledSession: Send + Sync {
    /// None once the session is gone.
    fn info(&self) -> Option<SessionInfo>;
    fn control(&self) -> Option<Arc<dyn HeadsetControl>>;
    fn gate(&self) -> Option<Arc<FrameGate>>;
    /// (the frame-stepped clock is on, the frame period in ns).
    fn clock(&self) -> (bool, i64);
}

/// (key, session, the device it started on).
static SESSIONS: crate::shared::Mutex<Vec<(u64, Arc<dyn ControlledSession>, DeviceProfile)>> = crate::shared::Mutex::new(Vec::new());

/// Make a session the control API's newest.
pub fn register(key: u64, session: Arc<dyn ControlledSession>) {
    let device = headset::device();
    {
        let mut s = SESSIONS.lock().unwrap();
        s.retain(|(k, ..)| *k != key);
        s.push((key, session, device));
    }
    // XRMIMIC_SCRIPT starts with the first session.
    crate::script::session_started();
}

/// The last session that ended: its key (0: none yet) and the states it went through.
static ENDED: crate::shared::Mutex<(u64, Vec<String>)> = crate::shared::Mutex::new((0, Vec::new()));

/// A session is gone, having gone through `states`.
pub fn unregister(key: u64, states: Vec<String>) {
    let mut s = SESSIONS.lock().unwrap();
    let before = s.len();
    s.retain(|(k, ..)| *k != key);
    if s.len() < before {
        *ENDED.lock().unwrap() = (key, states);
    }
}

/// The newest session's key and the states it went through so far.
fn current_states() -> Option<(u64, Vec<String>)> {
    let s = current()?;
    Some((s.info()?.handle, s.control()?.states()))
}

/// The newest session.
pub fn current() -> Option<Arc<dyn ControlledSession>> {
    SESSIONS.lock().unwrap().last().map(|(_, s, _)| s.clone())
}

/// A session of this process's runtime (its OpenXR side and headset here).
pub struct InProcessSession(pub u64);

impl ControlledSession for InProcessSession {
    fn info(&self) -> Option<SessionInfo> {
        let rt = rt();
        let s = rt.sessions.get(&self.0)?;
        let app = rt.instances.get(&s.instance).map(|i| i.app_name.clone()).unwrap_or_default();
        let bound = rt
            .instances
            .get(&s.instance)
            .and_then(|i| i.suggested.get(&s.profile))
            .map(|list| {
                list.iter()
                    .filter_map(|(action, path)| Some((rt.path_str(*path)?.to_string(), rt.actions.get(action)?.name.clone())))
                    .collect()
            })
            .unwrap_or_default();
        Some(SessionInfo {
            handle: self.0,
            state: state_name(s.state).to_string(),
            running: s.running,
            frame: s.frames_ended,
            shown: s.frames_shown,
            app,
            profile: rt.path_str(s.profile).map(str::to_string),
            bound,
        })
    }

    fn control(&self) -> Option<Arc<dyn HeadsetControl>> {
        rt().sessions.get(&self.0).map(|s| s.headset.control())
    }

    fn gate(&self) -> Option<Arc<FrameGate>> {
        rt().sessions.get(&self.0).map(|s| s.headset.frame_gate())
    }

    fn clock(&self) -> (bool, i64) {
        rt().sessions.get(&self.0).map(|s| (s.headset.stepped(), s.headset.period_ns())).unwrap_or((false, 0))
    }
}

pub fn current_control() -> Option<Arc<dyn HeadsetControl>> {
    current()?.control()
}

fn no_session() -> ApiError {
    ApiError::new(409, "no session")
}

/// The user, also between two sessions of the app: the next one starts with them.
fn with_user(f: impl FnOnce(&dyn HeadsetControl) -> Result<Value, String>) -> ApiResult {
    let control = current_control().or_else(headset::last_control).ok_or_else(no_session)?;
    f(control.as_ref()).map_err(ApiError::from)
}

fn with_headset(f: impl FnOnce(&dyn HeadsetControl) -> Result<Value, String>) -> ApiResult {
    let control = current_control().ok_or_else(no_session)?;
    f(control.as_ref()).map_err(ApiError::from)
}

/// Every key of `v` is one of `keys`: a mistyped one would be left out and
/// the request answered as done.
pub fn known(v: &Value, keys: &[&str]) -> Result<(), String> {
    let map = v.as_object().ok_or("not a JSON object")?;
    match map.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!("no key {k:?}: {}", keys.join(", "))),
        None => Ok(()),
    }
}

/// `v[key]` as `read` takes it, None when it is missing or null.
fn opt<'a, T>(v: &'a Value, key: &str, want: &str, read: impl Fn(&'a Value) -> Option<T>) -> Result<Option<T>, String> {
    match &v[key] {
        Value::Null => Ok(None),
        x => read(x).map(Some).ok_or_else(|| format!("{key}: {want}")),
    }
}

pub fn number(v: &Value, key: &str) -> Result<Option<f32>, String> {
    opt(v, key, "a number", f32_of)
}

pub fn flag(v: &Value, key: &str) -> Result<Option<bool>, String> {
    opt(v, key, "true or false", Value::as_bool)
}

pub fn text<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    opt(v, key, "text", Value::as_str)
}

fn whole(v: &Value, key: &str) -> Result<Option<u64>, String> {
    opt(v, key, "a whole number", |x| x.as_f64().filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| n as u64))
}

pub fn f32_of(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32).filter(|x| x.is_finite())
}

fn vec2(v: &Value) -> Option<[f32; 2]> {
    match v.as_array()?.as_slice() {
        [x, y] => Some([f32_of(x)?, f32_of(y)?]),
        _ => None,
    }
}

pub fn vec3(v: &Value) -> Option<[f32; 3]> {
    let a = v.as_array()?;
    if a.len() != 3 {
        return None;
    }
    Some([f32_of(&a[0])?, f32_of(&a[1])?, f32_of(&a[2])?])
}

pub fn pose_json(p: &Pose) -> Value {
    let (o, q) = (p.position, p.orientation);
    json!({ "position": [o.x, o.y, o.z], "orientation": [q.x, q.y, q.z, q.w] })
}

/// The gaze: yaw and pitch from the head's forward direction, and its pose in STAGE.
fn gaze_json(user: &xrmimic_core::sim::SimState) -> Value {
    json!({
        "yaw": user.gaze_yaw, "pitch": user.gaze_pitch, "tracked": user.gaze_tracked,
        "pose": pose_json(&user.gaze_pose()),
    })
}

/// `{position: [x, y, z], orientation?: [x, y, z, w]}`.
pub fn pose_of(v: &Value) -> Result<Pose, String> {
    known(v, &["position", "orientation"])?;
    let p = vec3(&v["position"]).ok_or("a pose needs \"position\": [x, y, z]")?;
    let quat = |v: &Value| {
        let f: Vec<f32> = v.as_array()?.iter().map(f32_of).collect::<Option<_>>()?;
        let length: f32 = f.iter().map(|x| x * x).sum();
        (f.len() == 4 && length.is_normal()).then(|| Quat { x: f[0], y: f[1], z: f[2], w: f[3] }.normalized())
    };
    let q = opt(v, "orientation", "[x, y, z, w], not all 0", quat)?.unwrap_or(Quat::IDENTITY);
    Ok(Pose::new(q, Vec3::new(p[0], p[1], p[2])))
}

/// A controller's inputs as JSON (the names of xrmimic_core::sim::ControllerInput).
pub fn input_json(c: &ControllerInput) -> Value {
    json!({
        "thumbstick": c.thumbstick, "trigger": c.trigger, "squeeze": c.squeeze,
        "button_lower": c.button_lower, "button_upper": c.button_upper,
        "thumbstick_click": c.thumbstick_click, "menu": c.menu,
        "trigger_touch": c.trigger_touch, "thumbstick_touch": c.thumbstick_touch,
        "button_lower_touch": c.button_lower_touch, "button_upper_touch": c.button_upper_touch,
        "thumbrest_touch": c.thumbrest_touch, "trackpad": c.trackpad, "trackpad_click": c.trackpad_click,
        "trackpad_touch": c.trackpad_touch, "squeeze_force": c.squeeze_force, "trackpad_force": c.trackpad_force,
        "curls": c.curls, "hand_hidden": c.hand_hidden, "disconnected": c.disconnected,
    })
}

/// Set the inputs `v` names on `c`; unknown names are an error.
pub fn apply_input_json(c: &mut ControllerInput, v: &Value) -> Result<(), String> {
    let Some(map) = v.as_object() else { return Err("\"input\" must be an object".into()) };
    for (k, x) in map {
        let num = || f32_of(x).ok_or_else(|| format!("{k}: a number"));
        // null: as the grip or the pad's click has it.
        let force = || if x.is_null() { Ok(None) } else { num().map(|f| Some(f.clamp(0.0, 1.0))) };
        let flag = || x.as_bool().ok_or_else(|| format!("{k}: true or false"));
        let pair = || vec2(x).ok_or_else(|| format!("{k}: [x, y]"));
        // Short names: a / x and b / y (the lower and upper buttons), grip, stick.
        let name = match k.as_str() {
            "a" | "x" => "button_lower",
            "b" | "y" => "button_upper",
            "grip" => "squeeze",
            "stick" => "thumbstick",
            other => other,
        };
        match name {
            "thumbstick" => c.thumbstick = pair()?,
            "trackpad" => c.trackpad = pair()?,
            "trigger" => c.trigger = num()?.clamp(0.0, 1.0),
            "squeeze" => c.squeeze = num()?.clamp(0.0, 1.0),
            "button_lower" => c.button_lower = flag()?,
            "button_upper" => c.button_upper = flag()?,
            "thumbstick_click" => c.thumbstick_click = flag()?,
            "menu" => c.menu = flag()?,
            "trigger_touch" => c.trigger_touch = flag()?,
            "thumbstick_touch" => c.thumbstick_touch = flag()?,
            "button_lower_touch" => c.button_lower_touch = flag()?,
            "button_upper_touch" => c.button_upper_touch = flag()?,
            "thumbrest_touch" => c.thumbrest_touch = flag()?,
            "trackpad_click" => c.trackpad_click = flag()?,
            "trackpad_touch" => c.trackpad_touch = flag()?,
            "squeeze_force" => c.squeeze_force = force()?,
            "trackpad_force" => c.trackpad_force = force()?,
            "hand_hidden" => c.hand_hidden = flag()?,
            "disconnected" => c.disconnected = flag()?,
            "curls" => {
                let a = x.as_array().filter(|a| a.len() == 5).ok_or("curls: five numbers, thumb to little finger")?;
                for (i, v) in a.iter().enumerate() {
                    c.curls[i] = f32_of(v).ok_or("curls: numbers")?.clamp(0.0, 1.0);
                }
            }
            other => return Err(format!("no input {other:?}")),
        }
    }
    Ok(())
}

/// A controller's `input` (on top of `held`) and `put`, both read before
/// either is applied.
type ControllerChange = (Option<ControllerInput>, Option<Option<Pose>>);

fn read_controller(v: &Value, mut held: ControllerInput) -> Result<ControllerChange, String> {
    let input = match &v["input"] {
        Value::Null => None,
        i => {
            apply_input_json(&mut held, i)?;
            Some(held)
        }
    };
    let put = match v.get("put") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(p) => Some(Some(pose_of(p).map_err(|e| format!("put: {e}"))?)),
    };
    Ok((input, put))
}

fn change_controller(c: &dyn HeadsetControl, hand: usize, (input, put): ControllerChange) {
    if let Some(input) = input {
        c.hold_input(hand, input);
    }
    if let Some(put) = put {
        c.place_controller(hand, put);
    }
}

fn set_controller(c: &dyn HeadsetControl, hand: usize, body: &Value) -> Result<Value, String> {
    known(body, &["input", "replace", "put"])?;
    // What the control API holds now, with this request's changes.
    let held = if flag(body, "replace")?.unwrap_or(false) { ControllerInput::default() } else { c.held_by_control(hand) };
    change_controller(c, hand, read_controller(body, held)?);
    let user = c.user();
    Ok(json!({ "ok": true, "aim": pose_json(&user.aim_pose(hand)), "input": input_json(&user.controllers[hand]) }))
}

/// `POST /v1/views`, `/v1/window`: what the window shows and how. Without
/// a window (Linux, no display) only the Depth view means anything.
fn window(c: &dyn HeadsetControl, body: &Value) -> Result<Value, String> {
    known(body, &["depth", "centre", "reproject", "mask", "panel", "tab", "help"])?;
    let flag = |k: &str| flag(body, k);
    let tab = match &body["tab"] {
        Value::Null => None,
        Value::String(t) => Some(
            crate::glass::TABS
                .iter()
                .position(|n| n.eq_ignore_ascii_case(t))
                .ok_or_else(|| format!("tab: input, device, calls or library, not {t:?}"))?,
        ),
        _ => return Err("tab: input, device, calls or library".into()),
    };
    let ask = crate::shared::WindowRequest {
        depth: flag("depth")?,
        centre: flag("centre")?,
        reproject: flag("reproject")?,
        mask: flag("mask")?,
        panel: flag("panel")?,
        tab,
        help: flag("help")?,
    };
    if let Some(state) = c.window_state().filter(|s| !s.window) {
        let wants = |o: Option<bool>| o == Some(true);
        let asked = [ask.depth, ask.centre, ask.reproject, ask.mask, ask.panel, ask.help].into_iter().any(wants) || ask.tab.is_some();
        if let Some(why) = state.error.filter(|_| state.no_depth && asked) {
            return Err(why);
        }
        if state.no_depth && wants(ask.depth) {
            return Err("no headset window in xrmimic-server (headless): no views, not even Depth; window captures are the eyes".into());
        }
        if wants(ask.centre) || wants(ask.reproject) || wants(ask.mask) || wants(ask.panel) || ask.tab.is_some() || wants(ask.help) {
            return Err(format!(
                "no headset window (headless): only the Depth view applies, to window captures (depth is {})",
                if state.depth { "on" } else { "off" }
            ));
        }
    }
    c.request_window(ask);
    Ok(json!({ "ok": true }))
}

/// `POST /v1/keys`: the scene's keyboard and mouse.
fn keys(c: &dyn HeadsetControl, body: &Value) -> Result<Value, String> {
    use crate::sceneinput::{Action, Drag, Key};
    known(body, &["down", "up", "press", "release_all", "drag", "wheel"])?;
    let names = |k: &str| -> Result<Vec<Key>, String> {
        let list: Vec<&Value> = match &body[k] {
            Value::Null => Vec::new(),
            Value::String(_) => vec![&body[k]],
            Value::Array(a) => a.iter().collect(),
            _ => return Err(format!("{k}: a key name or a list of them")),
        };
        list.into_iter()
            .map(|v| {
                let n = v.as_str().unwrap_or("");
                Key::from_name(n).ok_or_else(|| format!("{k}: no key {n:?} (w a s d q e i j k l f g m h p r 1 2 3 shift ctrl left right tab f9)"))
            })
            .collect()
    };
    let (down, up, press) = (names("down")?, names("up")?, names("press")?);
    let drag = match &body["drag"] {
        Value::Null => None,
        d => {
            known(d, &["kind", "dx", "dy"]).map_err(|e| format!("drag: {e}"))?;
            let kind = text(d, "kind")?.unwrap_or("look");
            let kind = Drag::from_name(kind).ok_or_else(|| format!("drag: kind look, pan, hand or hand_turn, not {kind:?}"))?;
            Some((kind, number(d, "dx")?.unwrap_or(0.0), number(d, "dy")?.unwrap_or(0.0)))
        }
    };
    let wheel = number(body, "wheel")?;
    let release_all = flag(body, "release_all")?.unwrap_or(false);
    let mut held = Vec::new();
    let actions = c.scene(&mut |scene| {
        let mut acts = Vec::new();
        if release_all {
            scene.release_all();
        }
        for k in &up {
            scene.key(*k, false, false);
        }
        for k in &down {
            acts.extend(scene.key(*k, true, false));
        }
        for k in &press {
            acts.extend(scene.key(*k, true, false));
            scene.key(*k, false, false);
        }
        if let Some((kind, dx, dy)) = drag {
            scene.drag_by(kind, dx, dy);
        }
        if let Some(n) = wheel {
            scene.wheel(n);
        }
        held = scene.held();
        acts
    });
    // The presses that act once, as the window carries them out.
    for a in actions {
        match a {
            Action::ToggleHands => c.set_hands(!c.hands()),
            Action::Presence => c.set_present(!c.user().user_present),
            Action::Record => crate::record::toggle(),
        }
    }
    Ok(json!({ "ok": true, "held": held }))
}

/// `GET /v1/calls {name?, since?, limit?}`: the OpenXR calls recorded
/// (crate::trace; in the app's process), newest last. What is missing from
/// the answer is said: `truncated`, more match than `limit`; `dropped`, some
/// that would match are no longer kept.
fn calls(body: &Value) -> ApiResult {
    known(body, &["name", "since", "limit"])?;
    let since = whole(body, "since")?.unwrap_or(0);
    let limit = whole(body, "limit")?.unwrap_or(200) as usize;
    let name = text(body, "name")?;
    let all = crate::trace::since(since);
    let last = all.last().map(|e| e.seq).unwrap_or(since);
    let matching: Vec<_> = all.iter().filter(|e| name.is_none_or(|n| e.name == n)).collect();
    let cut = matching.len().saturating_sub(limit);
    let picked: Vec<Value> = matching[cut..]
        .iter()
        .map(|e| {
            json!({
                "seq": e.seq, "t_ms": e.t_ms, "name": e.name, "args": e.args, "result": format!("{:?}", e.result),
                "outs": e.outs, "per_frame": e.per_frame(),
            })
        })
        .collect();
    Ok(json!({ "calls": picked, "last": last, "truncated": cut > 0, "dropped": crate::trace::dropped(name, since) }))
}

/// What of the device `d` a session that `started` on another keeps as it
/// was: only the next one gets it (GET /v1/state's names).
fn next_session(started: &DeviceProfile, d: &DeviceProfile) -> Vec<&'static str> {
    let differs = [("controllers", started.controllers != d.controllers), ("refresh_hz", started.default_refresh != d.default_refresh)];
    differs.into_iter().filter(|(_, yes)| *yes).map(|(k, _)| k).collect()
}

fn set_device(body: &Value) -> ApiResult {
    known(body, &["preset", "settings"])?;
    let (preset, settings) = (text(body, "preset")?, text(body, "settings")?);
    let mut d = headset::device();
    let mut problems = Vec::new();
    if let Some(p) = preset {
        d.set("preset", p)?;
    }
    if let Some(lines) = settings {
        problems = d.apply_ini(lines);
    }
    if !problems.is_empty() {
        return Err(problems.join("; ").into());
    }
    let name = d.name.clone();
    let waits = SESSIONS.lock().unwrap().last().map(|(_, _, started)| next_session(started, &d)).unwrap_or_default();
    match crate::devstore::set(d) {
        Ok(_) => Ok(json!({ "ok": true, "device": name, "next_session": waits })),
        Err(e) => Err(ApiError::new(500, e)),
    }
}

/// Set the user exactly (`POST /v1/user`, a recording's `set_user`): each
/// key given is set, the rest left as they are. A hand's `input` is merged
/// into what the control API holds on it.
fn set_user(c: &dyn HeadsetControl, body: &Value) -> Result<Value, String> {
    // Read whole before any of it is set.
    known(body, &["head", "yaw", "pitch", "eyes", "eyes_tracked", "present", "hands", "left", "right"])?;
    let head = opt(body, "head", "[x, y, z]", vec3)?;
    let (yaw, pitch) = (number(body, "yaw")?, number(body, "pitch")?);
    let (eyes, eyes_tracked) = (opt(body, "eyes", "[yaw, pitch]", vec2)?, flag(body, "eyes_tracked")?);
    let (present, hands) = (flag(body, "present")?, flag(body, "hands")?);
    let mut controllers = Vec::new();
    for (name, hand) in [("left", LEFT), ("right", RIGHT)] {
        let h = &body[name];
        if !h.is_null() {
            let read = known(h, &["input", "put"]).and_then(|()| read_controller(h, c.held_by_control(hand)));
            controllers.push((hand, read.map_err(|e| format!("{name}: {e}"))?));
        }
    }
    c.set_head(head, yaw, pitch);
    if let Some([yaw, pitch]) = eyes {
        c.set_gaze(Some(yaw), Some(pitch));
    }
    if let Some(on) = eyes_tracked {
        c.set_gaze_tracked(on);
    }
    if let Some(on) = present {
        c.set_present(on);
    }
    if let Some(on) = hands {
        c.set_hands(on);
    }
    for (hand, change) in controllers {
        change_controller(c, hand, change);
    }
    Ok(json!({ "ok": true }))
}

/// How long a step waits for the app without it ending a frame.
const STEP_STALL: Duration = Duration::from_secs(10);

fn clock(body: &Value) -> ApiResult {
    known(body, &["paused", "step", "wait"])?;
    let (paused, wait) = (flag(body, "paused")?, flag(body, "wait")?.unwrap_or(false));
    let step = whole(body, "step")?.unwrap_or(0);
    let Some(session) = current() else {
        // Between sessions: whether the next one's frames wait.
        let (Some(gate), Some(p), 0) = (headset::last_gate(), paused, step) else {
            return Err(no_session());
        };
        gate.set_paused(p);
        return Ok(json!({ "ok": true, "paused": p, "allowed": 0, "frame": 0 }));
    };
    let gate = session.gate().ok_or_else(no_session)?;
    if step > 0 && !paused.unwrap_or(gate.status().0) {
        return Err(ApiError::new(409, "step: the frames are not held back (send {\"paused\": true} first)"));
    }
    if let Some(p) = paused {
        gate.set_paused(p);
    }
    let late = if step > 0 && wait {
        step_frames(&*session, step, STEP_STALL, || true).err()
    } else {
        gate.step(step);
        None
    };
    let frame = session.info().ok_or_else(no_session)?.frame;
    let (paused, allowed) = gate.status();
    let mut reply = json!({ "ok": late.is_none(), "paused": paused, "allowed": allowed, "frame": frame });
    match late {
        None => Ok(reply),
        Some(why) => {
            reply["error"] = why.into();
            Err(ApiError { status: 408, body: reply })
        }
    }
}

/// Let `n` more frames through a held gate and wait until the app has ended
/// every frame that went through, one it was in the middle of included. An
/// error once `stall` goes by without a frame (what is left of the step is
/// then taken back, not kept for the next one), or `go` says to stop.
pub fn step_frames(session: &dyn ControlledSession, n: u64, stall: Duration, go: impl Fn() -> bool) -> Result<(), String> {
    let info = || session.info().ok_or("the session ended");
    let gate = session.gate().ok_or("the session ended")?;
    let start = info()?.frame;
    let target = gate.step(n);
    let mut last = ((start, gate.passed()), Instant::now());
    loop {
        if !go() {
            return Err("stopped".into());
        }
        let passed = gate.passed();
        let i = info()?;
        if (i.frame, passed) != last.0 {
            last = ((i.frame, passed), Instant::now());
        }
        let quiet = last.1.elapsed();
        // A frame the app waited for but threw away (no xrEndFrame) never
        // ends: enough frames ended, and the app asks for the next one (or
        // stopped its session).
        let thrown = i.frame >= start.saturating_add(n) && (gate.waiting() || !i.running) && quiet > Duration::from_millis(500);
        if passed >= target && (i.frame >= passed || thrown) {
            return Ok(());
        }
        if quiet > stall {
            gate.take_back();
            return Err(format!("the app ended frame {} and stopped ({} s without a frame)", i.frame, stall.as_secs()));
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

pub fn state_name(s: xr::SessionState) -> &'static str {
    match s {
        xr::SessionState::IDLE => "IDLE",
        xr::SessionState::READY => "READY",
        xr::SessionState::SYNCHRONIZED => "SYNCHRONIZED",
        xr::SessionState::VISIBLE => "VISIBLE",
        xr::SessionState::FOCUSED => "FOCUSED",
        xr::SessionState::STOPPING => "STOPPING",
        xr::SessionState::LOSS_PENDING => "LOSS_PENDING",
        xr::SessionState::EXITING => "EXITING",
        _ => "UNKNOWN",
    }
}

pub fn state() -> Value {
    let d = headset::device();
    let fov = |f: xrmimic_core::math::Fov| [f.left, f.right, f.up, f.down];
    let device = json!({
        "name": d.name, "preset": d.preset, "refresh_hz": d.default_refresh, "refresh_rates": d.refresh_rates,
        "ipd": d.ipd, "eye_size": [d.eye_width, d.eye_height], "eye_height_m": d.eye_height_m,
        "fov": [fov(d.fov(0)), fov(d.fov(1))], "vendor_id": d.vendor_id,
        "play_area": d.play_area, "controllers": d.controllers, "extensions": d.extensions,
        "headset": d.headset,
    });
    let last_session = match &*ENDED.lock().unwrap() {
        (0, _) => Value::Null,
        (handle, states) => json!({ "handle": handle, "states": states }),
    };
    let none = json!({ "runtime": "XRMimic", "device": device, "last_session": last_session, "session": null });
    let Some(session) = current() else { return none };
    let (Some(info), Some(control), Some(gate)) = (session.info(), session.control(), session.gate()) else {
        return none;
    };
    let (stepped, period) = session.clock();
    let bound: Vec<Value> = info.bound.iter().map(|(p, a)| json!([p, a])).collect();
    let user = control.user();
    let held = control.held_inputs();
    let now = control.now();
    let haptics = control.haptics();
    let controllers: Vec<Value> = [LEFT, RIGHT]
        .iter()
        .map(|&i| {
            json!({
                "hand": if i == LEFT { "left" } else { "right" },
                "aim": pose_json(&user.aim_pose(i)),
                "grip": pose_json(&user.grip_pose(i)),
                "palm": pose_json(&user.palm_pose(i)),
                "put_down": user.placed[i].is_some(),
                "input": input_json(&user.controllers[i]),
                "held": input_json(&held[i]),
            })
        })
        .collect();
    let log = control.haptic_log();
    let event = |e: &crate::shared::HapticEvent| match e.vibration {
        Some(v) => json!({
            "seq": e.seq, "time_ns": e.at,
            "amplitude": v.amplitude, "frequency": v.frequency, "duration_ns": v.duration_ns,
        }),
        None => json!({ "seq": e.seq, "time_ns": e.at, "stop": true }),
    };
    let dpad: Vec<Value> = control
        .dpad()
        .iter()
        .map(|(h, input, d)| {
            json!({
                "hand": if *h == LEFT { "left" } else { "right" }, "input": input,
                "up": d[0], "down": d[1], "left": d[2], "right": d[3], "center": d[4],
            })
        })
        .collect();
    let haptics: Vec<Value> = [LEFT, RIGHT]
        .iter()
        .map(|&i| {
            let hs = &haptics[i];
            json!({
                "hand": if i == LEFT { "left" } else { "right" },
                "amplitude": hs.amplitude(now),
                "last": hs.last.map(|(v, at)| json!({
                    "amplitude": v.amplitude, "frequency": v.frequency, "duration_ns": v.duration_ns,
                    "time_ns": at, "played_ns": hs.played_ns(now),
                })),
                "count": hs.count,
                "stops": hs.stops,
                "history": log[i].iter().map(event).collect::<Vec<_>>(),
            })
        })
        .collect();
    let (paused, allowed) = gate.status();
    let (upside_down, checked) = control.depth_flip();
    json!({
        "runtime": "XRMimic",
        "device": device,
        "last_session": last_session,
        "session": {
            "handle": info.handle, "state": info.state, "running": info.running, "frame": info.frame,
            "frames_shown": info.shown, "app": info.app, "profile": info.profile, "bound": bound,
            "hands": control.hands(),
            "presence": user.user_present,
            "limit": LIMITS.iter().find(|(_, l)| **l == [user.session_limit]).map(|(n, _)| n),
            "states": control.states(),
            "dpad": dpad,
            "window": control.window_state(),
            "depth": { "upside_down": upside_down, "checked": checked },
            "clock": { "stepped": stepped, "period_ns": period, "paused": paused, "allowed": allowed },
            "user": {
                "present": user.user_present,
                "head": pose_json(&user.head_pose()),
                "yaw": user.yaw, "pitch": user.pitch,
                "eyes": [pose_json(&user.eye_pose(0)), pose_json(&user.eye_pose(1))],
                "gaze": gaze_json(&user),
                "active_hand": if user.active_controller == LEFT { "left" } else { "right" },
                "controllers": controllers,
            },
            "haptics": haptics,
        },
    })
}

/// `{frame?, state?, timeout_ms?}`: until the app has ended that frame and/or
/// the session is in that state (408 with where it got to, on time-out). A
/// state alone also counts when the session only went through it since the
/// request, or, between sessions, when it is how the last one ended.
fn wait(args: &Value) -> ApiResult {
    known(args, &["frame", "state", "timeout_ms"])?;
    let frame = whole(args, "frame")?;
    let want_state = text(args, "state")?.map(|s| s.to_ascii_uppercase());
    let timeout = Duration::from_millis(number(args, "timeout_ms")?.unwrap_or(10_000.0) as u64);
    let deadline = Instant::now() + timeout;
    // The states gone through before the request do not count: the newest
    // session's, or, when it is gone, all but its end.
    let (mark, seen) = current_states().map(|(k, s)| (k, s.len())).unwrap_or_else(|| {
        let (k, s) = &*ENDED.lock().unwrap();
        (*k, s.iter().position(|s| s == "EXITING" || s == "LOSS_PENDING").unwrap_or(s.len()))
    });
    let passed = |want: &str| {
        // (In this order: a session that ends in between is in ENDED.)
        let newest = current_states();
        let ended = ENDED.lock().unwrap().clone();
        newest.into_iter().chain([ended]).any(|(k, states)| {
            k >= mark && states.iter().skip(if k == mark { seen } else { 0 }).any(|s| s == want)
        })
    };
    loop {
        let (now_frame, now_state) = match current().and_then(|s| s.info()) {
            Some(i) => (i.frame, i.state),
            None => (0, "NONE".to_string()),
        };
        let ok = frame.is_none_or(|f| now_frame >= f)
            && want_state.as_deref().is_none_or(|w| w == now_state.as_str() || (frame.is_none() && passed(w)));
        if ok {
            return Ok(json!({ "ok": true, "frame": now_frame, "state": now_state }));
        }
        if Instant::now() > deadline {
            return Err(ApiError { status: 408, body: json!({ "ok": false, "frame": now_frame, "state": now_state }) });
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The eyes side by side of a frame that starts after this call (while frames
/// are held: of the last one ended), or the headset window drawn after it.
pub fn capture(window: bool, timeout: Duration) -> Result<crate::shared::Image, ApiError> {
    let control = current_control().ok_or_else(no_session)?;
    let image = if window { control.capture_window(timeout) } else { control.capture_eyes(timeout) };
    image.map_err(|e| ApiError::new(504, e))
}

fn capture_reply(query: &Value, window: bool) -> Result<Reply, ApiError> {
    known(query, &["format", "timeout_ms"])?;
    let timeout = Duration::from_millis(number(query, "timeout_ms")?.unwrap_or(5_000.0) as u64);
    let format = text(query, "format")?.unwrap_or("png");
    if format != "png" && format != "bmp" {
        return Err("format: png or bmp".into());
    }
    let image = capture(window, timeout)?;
    let (content_type, body) = match format {
        "bmp" => ("image/bmp", bmp_bytes(&image)),
        _ => ("image/png", png_bytes(&image).map_err(|e| ApiError::new(500, e))?),
    };
    Ok(Reply { status: 200, content_type, body })
}

pub fn bmp_bytes(i: &crate::shared::Image) -> Vec<u8> {
    let mut out = Vec::with_capacity(54 + i.bgra.len());
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54 + i.bgra.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(i.width as i32).to_le_bytes());
    out.extend_from_slice(&(-(i.height as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    out.extend_from_slice(&i.bgra);
    out
}

pub fn png_bytes(i: &crate::shared::Image) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, i.width, i.height);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().map_err(|e| e.to_string())?;
        let rgb: Vec<u8> = i.bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        w.write_image_data(&rgb).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Keep the runtime's DLL in the process until it exits.
#[cfg(windows)]
pub(crate) fn pin_module() {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    };
    let mut module = HMODULE::default();
    let here = pin_module as fn() as *const u16;
    if let Err(e) = unsafe {
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, PCWSTR(here), &mut module)
    } {
        xlog!("control API: cannot pin the runtime in memory: {e}");
    }
}

/// Keep the runtime's shared library in the process until it exits.
#[cfg(unix)]
pub(crate) fn pin_module() {
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(pin_module as fn() as *const libc::c_void, &mut info) != 0 && !info.dli_fname.is_null() {
            // RTLD_NODELETE: dlclose never unloads it.
            libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_NODELETE);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::MutexGuard;

    /// One test at a time: they share the newest session (with session_tests, where it is built).
    #[cfg(target_os = "linux")]
    use crate::session_tests::one;
    #[cfg(not(target_os = "linux"))]
    fn one() -> MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Views nobody can show are refused with the window's own reason.
    #[test]
    fn views_of_a_failed_window_say_why() {
        let shared = Arc::new(crate::shared::Shared::default());
        let c = headset::test_control(shared.clone());
        let state = crate::shared::WindowState { no_depth: true, error: Some("device lost".into()), ..Default::default() };
        *shared.window_state.lock().unwrap() = Some(state.clone());
        for ask in [json!({ "depth": true }), json!({ "panel": true }), json!({ "tab": "input" })] {
            assert_eq!(window(&*c, &ask), Err("device lost".into()), "{ask}");
        }
        assert!(window(&*c, &json!({ "depth": false })).is_ok());
        // Linux: the graphics backend still has the Depth view.
        *shared.window_state.lock().unwrap() = Some(crate::shared::WindowState { no_depth: false, ..state });
        assert!(window(&*c, &json!({ "depth": true })).is_ok());
    }

    /// A focused session without an app: `ended` frames have ended.
    pub(crate) struct Fake {
        gate: Arc<FrameGate>,
        ended: AtomicU64,
        control: Arc<dyn HeadsetControl>,
    }

    impl ControlledSession for Fake {
        fn info(&self) -> Option<SessionInfo> {
            Some(SessionInfo {
                handle: 1,
                state: "FOCUSED".into(),
                running: true,
                frame: self.ended.load(Ordering::SeqCst),
                shown: 0,
                app: String::new(),
                profile: None,
                bound: Vec::new(),
            })
        }
        fn control(&self) -> Option<Arc<dyn HeadsetControl>> {
            Some(self.control.clone())
        }
        fn gate(&self) -> Option<Arc<FrameGate>> {
            Some(self.gate.clone())
        }
        fn clock(&self) -> (bool, i64) {
            (false, 1)
        }
    }

    /// Takes the session away again, before the next test may start.
    pub(crate) struct One(#[allow(dead_code)] MutexGuard<'static, ()>);

    impl Drop for One {
        fn drop(&mut self) {
            unregister(1, Vec::new());
        }
    }

    /// The newest session is a [`Fake`], as long as the first value lives.
    pub(crate) fn session() -> (One, Arc<Fake>) {
        let one = One(one());
        let s = Arc::new(Fake { gate: Arc::default(), ended: AtomicU64::new(0), control: headset::test_control(Arc::default()) });
        register(1, s.clone());
        (one, s)
    }

    /// One request as a client sends it, to an API without a token; the
    /// status it is answered with.
    fn status(head: &str, body: &str) -> u16 {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let mut c = std::net::TcpStream::connect(server.server_addr().to_ip().unwrap()).unwrap();
        let text = format!("{head}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let t = std::thread::spawn(move || {
            let _ = c.write_all(text.as_bytes());
            let mut out = String::new();
            let _ = c.read_to_string(&mut out);
            out[9..12].parse().unwrap()
        });
        respond(server.recv().unwrap(), None);
        t.join().unwrap()
    }

    #[test]
    fn web_pages_are_refused_and_other_clients_are_not() {
        let (_one, _s) = session();
        let get = |rest: &str| status(&format!("GET /v1/state HTTP/1.1\r\n{rest}"), "");
        for ok in [
            "Host: 127.0.0.1:8790",
            "Host: localhost:8790",
            "Host: [::1]:8790",
            "Host: 192.168.1.7:8790",
            "Host: gamepc:8790",
            "Host: gamepc.local:8790",
            "Host: gamepc.lan:8790",
            "Host: gamepc.home.arpa:8790",
            "Host: host.docker.internal:8790",
            "Host: 127.0.0.1:8790\r\nSec-Fetch-Site: none",
        ] {
            assert_eq!(get(ok), 200, "{ok}");
        }
        for page in [
            "Host: 127.0.0.1:8790\r\nOrigin: https://evil.example",
            "Host: 127.0.0.1:8790\r\nOrigin: null",
            "Host: 127.0.0.1:8790\r\nSec-Fetch-Site: cross-site",
            "Host: evil.example:8790",
            "Host: evil.example",
            "Host: evilhome.arpa",
        ] {
            assert_eq!(get(page), 403, "{page}");
        }
        let post = "POST /v1/head HTTP/1.1\r\nHost: 127.0.0.1:8790\r\nContent-Type: text/plain\r\nOrigin: https://evil.example";
        assert_eq!(status(post, "{\"yaw\": 1.0}"), 403);
    }

    #[test]
    fn a_body_over_the_limit_is_refused() {
        let (_one, _s) = session();
        let body = format!("{{\"yaw\": 1.0{}}}", " ".repeat(9 << 20));
        assert_eq!(status("POST /v1/head HTTP/1.1\r\nHost: 127.0.0.1", &body), 413);
        // A made-up length does not end the process.
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let mut c = std::net::TcpStream::connect(server.server_addr().to_ip().unwrap()).unwrap();
        c.write_all(b"POST /v1/head HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 999999999999999\r\n\r\n{").unwrap();
        let request = server.recv().unwrap();
        drop(c);
        respond(request, None);
    }

    #[test]
    fn a_device_change_says_what_waits_for_the_next_session() {
        let (quest, index) = (DeviceProfile::quest2(), DeviceProfile::preset_by_id("index").unwrap());
        assert_eq!(next_session(&quest, &index), ["controllers"], "both presets run at 90 Hz");
        let mut fast = index.clone();
        fast.default_refresh = 144.0;
        assert_eq!(next_session(&quest, &fast), ["controllers", "refresh_hz"]);
        let started = fast.clone();
        fast.ipd = 0.07;
        assert!(next_session(&started, &fast).is_empty(), "the IPD applies at once");
    }

    #[test]
    fn forces_can_be_set_and_handed_back() {
        let mut c = ControllerInput::default();
        apply_input_json(&mut c, &json!({ "squeeze": 0.5, "squeeze_force": 0.0, "trackpad_force": 1.5, "disconnected": true })).unwrap();
        assert_eq!((c.squeeze_force, c.trackpad_force, c.disconnected), (Some(0.0), Some(1.0), true));
        // What input_json writes reads back (recordings), null included.
        let mut back = ControllerInput { squeeze_force: Some(0.9), ..Default::default() };
        c.squeeze_force = None;
        apply_input_json(&mut back, &input_json(&c)).unwrap();
        assert_eq!(back, c);
        assert!(apply_input_json(&mut c, &json!({ "squeeze_force": "hard" })).is_err());
    }

    #[test]
    fn a_step_waits_for_the_stepped_frame_and_says_when_it_does_not_come() {
        let (_one, s) = session();
        // Not held: a step means nothing, and must not come through a later pause.
        for body in [json!({ "step": 5 }), json!({ "paused": false, "step": 5 })] {
            assert_eq!(call("clock", &body).unwrap_err().status, 409);
        }
        // The app is in the middle of a frame; it ends it, then does the stepped one.
        s.gate.pass();
        call("clock", &json!({ "paused": true })).unwrap();
        assert_eq!(s.gate.status(), (true, 0));
        let app = s.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            app.ended.fetch_add(1, Ordering::SeqCst);
            app.gate.pass();
            std::thread::sleep(Duration::from_millis(700));
            app.ended.fetch_add(1, Ordering::SeqCst);
        });
        let r = call("clock", &json!({ "step": 1, "wait": true })).unwrap();
        assert_eq!(r["frame"], 2, "{r}");
        t.join().unwrap();
        // The app starts no more frames: said, and the step is not kept.
        let e = step_frames(&*s, 1, Duration::from_millis(100), || true).unwrap_err();
        assert!(e.contains("frame 2"), "{e}");
        assert_eq!(s.gate.status(), (true, 0));
        // More than can be counted is only a great many.
        call("clock", &json!({ "step": 1e300 })).unwrap();
        assert!(step_frames(&*s, u64::MAX, Duration::ZERO, || true).is_err());
        assert_eq!(s.gate.status(), (true, 0));
    }

    #[test]
    fn mistyped_requests_are_refused_and_change_nothing() {
        let (_one, s) = session();
        let user = || format!("{:?} {:?} {:?}", s.control.user(), s.control.held_inputs(), s.gate.status());
        let before = user();
        for (op, body) in [
            ("head", json!({ "position": [1, 2] })),
            ("head", json!({ "yaw": "0.5" })),
            ("head", json!({ "Yaw": 0.5 })),
            ("head", json!({ "yaw": 1e300 })),
            ("head", json!([1.0])),
            ("eyes", json!({ "yaw": 0.1, "roll": 1 })),
            ("eyes", json!({ "yaw": 0.1, "tracked": 0 })),
            ("presence", json!({ "present": false, "on": false })),
            ("session", json!({ "limit": "IDLE", "stage": true })),
            ("recenter", json!({ "stage": 1 })),
            ("recenter", json!({ "Stage": true })),
            ("controller/right", json!({ "trigger": 1 })),
            ("controller/right", json!({ "input": { "trigger": 1 }, "replace": 1 })),
            ("controller/right", json!({ "input": { "trigger": 1 }, "put": { "position": [0, 1, 0], "orientation": [0, 0, 0, 0] } })),
            ("controller/right", json!({ "put": { "position": [0, 1, 0], "orientation": "up" } })),
            ("controller/right", json!({ "put": { "position": [0, 1, 0], "orientaton": [0, 0, 0, 1] } })),
            ("user", json!({ "yaw": 1.0, "eyes": 5 })),
            ("user", json!({ "yaw": 1.0, "eyes_tracked": "no" })),
            ("user", json!({ "yaw": 1.0, "right": { "trigger": 1 } })),
            ("views", json!({ "dept": true })),
            ("keys", json!({ "wheel": "1" })),
            ("keys", json!({ "drag": { "dx": "40" } })),
            ("clock", json!({ "paused": true, "step": 1.5 })),
            ("clock", json!({ "paused": 1 })),
            ("wait", json!({ "frame": "ten" })),
            ("calls", json!({ "nam": "xrEndFrame" })),
            ("script", json!({ "source": "", "async": "yes" })),
            ("record", json!({ "on": true, "path": 5 })),
            ("device", json!({ "preset": 5 })),
        ] {
            assert_eq!(call(op, &body).map_err(|e| e.status), Err(400), "{op} {body}");
        }
        assert_eq!(user(), before);
        // A query too.
        for path in ["wait?frame=nan", "wait?frame", "capture/eyes?fromat=bmp", "capture/eyes?timeout_ms=soon"] {
            assert_eq!(status(&format!("GET /v1/{path} HTTP/1.1\r\nHost: 127.0.0.1"), ""), 400, "{path}");
        }
        assert_eq!(status("GET /v1/wait?frame=0&timeout_ms=5 HTTP/1.1\r\nHost: 127.0.0.1", ""), 200);
        // What clients send today still goes through.
        for (op, body) in [
            ("head", json!({ "position": [1.0, 1.5, -2], "yaw": 0.5, "pitch": null })),
            ("eyes", json!({ "yaw": 0.1, "pitch": 0, "tracked": true })),
            ("controller/right", json!({ "input": { "trigger": 1, "squeeze_force": null }, "put": { "position": [0, 1, 0] } })),
            ("controller/right", json!({ "put": null })),
            ("user", json!({ "eyes": [0, 0], "eyes_tracked": true, "left": null, "right": { "put": null, "input": {} } })),
            ("wait", json!({ "frame": 0.0, "timeout_ms": 5.0 })),
        ] {
            call(op, &body).unwrap_or_else(|e| panic!("{op} {body}: {}", e.message()));
        }
        assert_eq!(s.control.user().controllers[RIGHT].trigger, 1.0);
    }

    #[test]
    fn calls_say_what_is_missing() {
        for n in 0..3 {
            crate::trace::note("xrTestCalls", n.to_string());
        }
        let calls = |limit: u32| call("calls", &json!({ "name": "xrTestCalls", "limit": limit })).unwrap();
        let r = calls(2);
        let args: Vec<&Value> = r["calls"].as_array().unwrap().iter().map(|c| &c["args"]).collect();
        assert_eq!((args, &r["truncated"], &r["dropped"]), (vec![&json!("1"), &json!("2")], &json!(true), &json!(false)));
        assert_eq!(calls(3)["truncated"], false);
    }
}
