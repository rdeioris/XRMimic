//! Test scripts: Rhai scripts that drive the simulated user from inside the
//! runtime, frame by frame, and check what the app does.
//!
//! `XRMIMIC_SCRIPT=<file.rhai>` runs one on its own thread once the first
//! session exists; `POST /v1/script {source | path}` runs one over the control
//! API. A script holds the frame clock from the start: the session's frames
//! are held back (crate::headset::FrameGate) and the clock is stepped (each
//! frame one period of the user's time), and `frames(n)` lets exactly n more
//! frames through and waits until the app has ended them. With XRMIMIC_SCRIPT
//! the frames are held from the session's first one, so a run of the same
//! script on the same app sees the same frames every time. `realtime()` hands
//! the clock back.
//!
//! The functions call the control API's operations (crate::control::call):
//!
//! - the user: `head(#{position, yaw, pitch})`, `eyes(#{yaw, pitch})`,
//!   `presence(bool)`, `controller("right", #{trigger: 0.7, a: true})`,
//!   `release("right")`, `put("left", #{position, orientation} | ())`,
//!   `session("IDLE")` (how far the session may go, or `"RESTART"`), `recenter()`,
//!   `hands(bool)`, `device("index" | "ipd_mm=70" | #{...})`, `set_user(#{...})`
//!   (exact values, as recordings write them); over frames: `turn(#{yaw,
//!   pitch}, frames)`, `walk([dx, dy, dz], frames)`;
//! - the window's user: `key("w", true)`, `press("h")`, `drag("look", dx,
//!   dy)`, `wheel(n)`, `release_keys()`, `active_hand("left")`; the window:
//!   `views(#{depth, centre, reproject, mask})`, `window(#{panel, tab,
//!   help})`, `close()`; `record("rec.rhai")`, `record_stop()`;
//! - time: `frames(n)`, `frame()`, `wait_state("FOCUSED", timeout_ms)`,
//!   `realtime()`, `stepped()`, `sleep(ms)`;
//! - reading: `state()`, `states()`, `profile()`, `pixel(eye, x, y)`,
//!   `eye_size()`, `capture("eyes.png")`, `window_pixel(x, y)`,
//!   `window_size()`, `capture_window("w.png")`, `haptics("right")`,
//!   `dpad("right")`, `called("xrSyncActions")`, `calls("xrEndFrame")`, `fps()`;
//! - checks: `expect(cond, msg)`, `require(cond, msg)`, `near(a, b, tol)`, `log(msg)`;
//! - hooks: `on("state" | "haptic" | "frame", |x| ...)`.
//!
//! The end is a report (crate::script::Report): logged, shown in the
//! window's Logs tab, written to XRMIMIC_SCRIPT_REPORT as JSON (scripts from
//! XRMIMIC_SCRIPT), returned by `/v1/script`. XRMIMIC_SCRIPT_EXIT=1 then asks
//! the app to quit; a failed script ends the process with exit code 1 once
//! the session is gone, and a process still there after a grace period ends
//! with 4 (passed, but the app did not quit) or 1.

use crate::control::{self, ApiError};
use crate::shared::Mutex;
use crate::xlog;
use rhai::{Array, Dynamic, Engine, EvalAltResult, FnPtr, Map, NativeCallContext, FLOAT, INT};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};
use xrmimic_core::sim::{LEFT, RIGHT};

type R<T> = Result<T, Box<EvalAltResult>>;

/// The frame clock is held from the first session's first frame for XRMIMIC_SCRIPT.
static CLAIMED: AtomicBool = AtomicBool::new(false);
/// A script runs (one at a time).
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Held by the script's thread: however the thread ends, no script runs then,
/// and one that panicked lets go of the clock (run() did not get to it).
struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        if std::thread::panicking() {
            release_clock();
        }
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// The running script is asked to stop (crate::script::cancel).
static CANCEL: AtomicBool = AtomicBool::new(false);
/// The script is in wait_state with no session, for longer than END_GRACE yet.
/// A wait with less than that left still holds up xrDestroySession, and so
/// never sees the next session: that one needs a longer timeout.
static AWAITS_SESSION: AtomicBool = AtomicBool::new(false);
static LAST_REPORT: Mutex<Option<Value>> = Mutex::new(None);
static ENV_SCRIPT: Once = Once::new();

/// How long frames(n) waits for the app without it ending a frame.
const STALL: Duration = Duration::from_secs(60);
/// How long xrDestroySession gives a running script to end.
const END_GRACE: Duration = Duration::from_secs(5);
/// How long a quitting app has before XRMIMIC_SCRIPT_EXIT ends the process.
const EXIT_GRACE: Duration = Duration::from_secs(15);
/// The exit code of a process ended after that though its script passed (3 is
/// what abort() gives on Windows).
const NOT_QUIT: i32 = 4;

fn env_script() -> Option<PathBuf> {
    std::env::var_os("XRMIMIC_SCRIPT").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The first session's headset is starting: whether a script (XRMIMIC_SCRIPT)
/// will hold its frames, so they are held from the first one.
pub fn claim_first_session() -> bool {
    env_script().is_some() && !CLAIMED.swap(true, Ordering::SeqCst)
}

/// A session exists (crate::control::register): start XRMIMIC_SCRIPT once.
pub fn session_started() {
    let Some(path) = env_script() else { return };
    ENV_SCRIPT.call_once(|| {
        // The script outlives the instance (XRMIMIC_SCRIPT_EXIT waits for the app to
        // go): keep this DLL loaded, or the loader unloads it under the sleeping thread.
        control::pin_module();
        let _ = std::thread::Builder::new().name("xrmimic-script".into()).spawn(move || {
            RUNNING.store(true, Ordering::SeqCst);
            CANCEL.store(false, Ordering::SeqCst);
            let running = Running;
            let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()));
            let report = run(&path.display().to_string(), source, path.parent().map(Path::to_path_buf));
            finish(&report);
            if let Some(out) = std::env::var_os("XRMIMIC_SCRIPT_REPORT").filter(|v| !v.is_empty()) {
                let text = serde_json::to_string_pretty(&report).unwrap_or_default();
                // Runners take the file's appearance as the end: it appears whole.
                let part = Path::new(&out).with_extension("part");
                if let Err(e) = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &out)) {
                    xlog!("script: cannot write the report to {}: {e}", Path::new(&out).display());
                }
            }
            drop(running);
            if std::env::var("XRMIMIC_SCRIPT_EXIT").is_ok_and(|v| !v.is_empty() && v != "0") {
                exit_after(report["passed"].as_bool().unwrap_or(false));
            }
        });
    });
}

/// A session was destroyed: a running script notices at its next step or
/// wait; give it a moment to end and write its report, so an app that exits
/// next does not cut it short. One that waits longer than that for the next
/// session is not waited for: that session comes only after this returns.
pub fn session_destroyed() {
    let deadline = Instant::now() + END_GRACE;
    while RUNNING.load(Ordering::SeqCst) && !AWAITS_SESSION.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// XRMIMIC_SCRIPT_EXIT: ask the app to quit (as closing the window does);
/// end the process if it fails (once the session is gone) or lingers. An app
/// that has not quit in time gets an exit code of its own: its script passed,
/// its shutdown did not.
fn exit_after(passed: bool) {
    xlog!("script: asking the app to quit (XRMIMIC_SCRIPT_EXIT)");
    if let Some(c) = control::current_control() {
        c.request_close();
    }
    let deadline = Instant::now() + EXIT_GRACE;
    // In xrmimic-server the app is in another process: once its session is
    // gone there is nothing to wait for.
    let server = crate::remote::IS_SERVER.load(Ordering::SeqCst);
    let mut code = if passed { NOT_QUIT } else { 1 };
    while Instant::now() < deadline {
        if (!passed || server) && control::current().and_then(|s| s.info()).is_none() {
            code = if passed { 0 } else { 1 };
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if code == NOT_QUIT {
        xlog!("script: the app did not quit within {} s", EXIT_GRACE.as_secs());
    }
    xlog!("script: ending the process with exit code {code}");
    std::process::exit(code);
}

/// `POST /v1/script {source | path, async?}`.
pub fn run_request(body: &Value) -> Result<Value, ApiError> {
    control::known(body, &["source", "path", "async"])?;
    let background = control::flag(body, "async")?.unwrap_or(false);
    let (name, source, base) = match (control::text(body, "source")?, control::text(body, "path")?) {
        (Some(s), _) => ("<source>".to_string(), Ok(s.to_string()), None),
        (None, Some(p)) => {
            let p = PathBuf::from(p);
            (p.display().to_string(), std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display())), p.parent().map(Path::to_path_buf))
        }
        _ => return Err("script: {\"source\": text} or {\"path\": file}".into()),
    };
    let source = source.map_err(|e| ApiError::new(400, e))?;
    if control::current().is_none() {
        return Err(ApiError::new(409, "no session"));
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err(ApiError::new(409, "a script is running"));
    }
    // Here, not in run(): a stop sent once this has answered must hold.
    CANCEL.store(false, Ordering::SeqCst);
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("xrmimic-script".into()).spawn(move || {
        let running = Running;
        let report = run(&name, Ok(source), base);
        finish(&report);
        drop(running);
        let _ = tx.send(report);
    });
    if let Err(e) = spawned {
        RUNNING.store(false, Ordering::SeqCst);
        return Err(ApiError::new(500, e.to_string()));
    }
    if background {
        return Ok(json!({ "ok": true, "running": true }));
    }
    rx.recv().map_err(|_| ApiError::new(500, "the script's thread ended without a report"))
}

/// Stop the running script (it ends at its next step or wait, as failed).
pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

const STOPPED: &str = "stopped";

/// Asked to stop: an error that ends the script.
fn going() -> R<()> {
    if CANCEL.load(Ordering::SeqCst) {
        return Err(err(STOPPED));
    }
    Ok(())
}

/// `GET /v1/script`: whether one runs, and the last report.
pub fn status() -> Value {
    json!({ "running": RUNNING.load(Ordering::SeqCst), "report": LAST_REPORT.lock().unwrap().clone() })
}

/// Log the report, show it in the Logs tab, keep it for `GET /v1/script`.
fn finish(report: &Value) {
    let line = format!(
        "{} {}: {} checks, {} failed, {} frames, {:.1} s{}",
        report["script"].as_str().unwrap_or(""),
        if report["passed"].as_bool() == Some(true) { "PASSED" } else { "FAILED" },
        report["checks"],
        report["failed"],
        report["frames"],
        report["duration_ms"].as_f64().unwrap_or(0.0) / 1e3,
        report["error"].as_str().map(|e| format!("; error: {e}")).unwrap_or_default(),
    );
    xlog!("script: {line}");
    crate::trace::note("XRMimic script", line);
    for f in report["failures"].as_array().into_iter().flatten() {
        let l = format!("failed at frame {}: {}", f["frame"], f["message"].as_str().unwrap_or(""));
        xlog!("script: {l}");
        crate::trace::note("XRMimic script", l);
    }
    *LAST_REPORT.lock().unwrap() = Some(report.clone());
}

struct Check {
    ok: bool,
    message: String,
    frame: u64,
}

/// What a running script knows.
struct Ctx {
    /// Relative paths (capture) are taken from here: the script's folder.
    base: Option<PathBuf>,
    checks: Vec<Check>,
    log: Vec<String>,
    /// The script holds the frame clock.
    held: bool,
    hooks: Vec<(String, FnPtr)>,
    in_hook: bool,
    seen_state: String,
    seen_haptics: [u64; 2],
    fps_mark: (Instant, u64),
    /// The last capture of the eyes and of the window, and the frame each
    /// is of (while the clock is held).
    capture: [Option<(u64, Arc<crate::shared::Image>)>; 2],
    /// require() failed: the error that stops the script is not a second failure.
    required: bool,
}

fn err(msg: impl Into<String>) -> Box<EvalAltResult> {
    msg.into().into()
}

/// Change the device; what this session does not get goes in the report.
fn set_device(ctx: &Rc<RefCell<Ctx>>, body: Value) -> R<()> {
    let reply = api("device", body)?;
    let waits: Vec<&str> = reply["next_session"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !waits.is_empty() {
        log_line(ctx, format!("device: {} at the next session, not in this one", waits.join(" and ")));
    }
    Ok(())
}

fn api(op: &str, body: Value) -> R<Value> {
    control::call(op, &body).map_err(|e| err(format!("{op}: {}", e.message())))
}

fn to_json(d: &Dynamic) -> R<Value> {
    rhai::serde::from_dynamic(d)
}

fn to_dyn(v: &Value) -> Dynamic {
    rhai::serde::to_dynamic(v).unwrap_or(Dynamic::UNIT)
}

/// The session's headset control, or, once the session is gone, the last
/// one this script saw (its states stay readable).
static LAST_CONTROL: Mutex<Option<Arc<dyn crate::headset::HeadsetControl>>> = Mutex::new(None);

fn session_control() -> Option<Arc<dyn crate::headset::HeadsetControl>> {
    let mut last = LAST_CONTROL.lock().unwrap();
    if let Some(c) = control::current_control() {
        *last = Some(c);
    }
    last.clone()
}

fn frame_now() -> u64 {
    control::current().and_then(|s| s.info()).map(|i| i.frame).unwrap_or(0)
}

/// The stepped clock as XRMIMIC_CLOCK leaves it when no script holds it.
fn env_stepped() -> bool {
    std::env::var("XRMIMIC_CLOCK").is_ok_and(|v| v == "step")
}

/// Hold the newest session's frames and step its clock (again: a new
/// session may have come).
fn hold_clock() {
    if let Some(s) = control::current() {
        if let Some(c) = s.control() {
            c.set_stepped(true);
        }
        if let Some(g) = s.gate() {
            if !g.status().0 {
                g.set_paused(true);
            }
        }
    }
}

/// Just held: let a frame the app was already in the middle of end, so the
/// next frames(n) is exactly n frames.
fn settle() {
    let Some(s) = control::current() else { return };
    let Some(g) = s.gate() else { return };
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        match s.info() {
            Some(i) if i.frame < g.passed() => std::thread::sleep(Duration::from_micros(200)),
            _ => return,
        }
    }
}

fn release_clock() {
    let session = control::current();
    // Between sessions: the clock the next one starts with.
    if let Some(g) = session.as_ref().and_then(|s| s.gate()).or_else(crate::headset::last_gate) {
        g.set_paused(false);
    }
    if let Some(c) = session.and_then(|s| s.control()).or_else(crate::headset::last_control) {
        c.set_stepped(env_stepped());
    }
}

/// Run a script to its end; the report.
fn run(name: &str, source: Result<String, String>, base: Option<PathBuf>) -> Value {
    let started = Instant::now();
    *LAST_CONTROL.lock().unwrap() = None;
    hold_clock();
    settle();
    let start_frame = frame_now();
    xlog!("script: running {name}");
    let ctx = Rc::new(RefCell::new(Ctx {
        base,
        checks: Vec::new(),
        log: Vec::new(),
        held: true,
        hooks: Vec::new(),
        in_hook: false,
        seen_state: control::current().and_then(|s| s.info()).map(|i| i.state).unwrap_or_default(),
        seen_haptics: haptic_counts(),
        fps_mark: (Instant::now(), start_frame),
        capture: [None, None],
        required: false,
    }));
    let result = source.and_then(|src| {
        let engine = engine(&ctx);
        engine.run(&src).map_err(|e| if CANCEL.load(Ordering::SeqCst) { STOPPED.to_string() } else { e.to_string() })
    });
    // Before the clock runs on: the app's next frames are not the script's.
    let frames = frame_now().saturating_sub(start_frame);
    if ctx.borrow().held {
        release_clock();
    }
    let c = ctx.borrow();
    let error = match result {
        Err(e) if !c.required => Some(e),
        _ => None,
    };
    let failures: Vec<Value> =
        c.checks.iter().filter(|k| !k.ok).map(|k| json!({ "frame": k.frame, "message": k.message })).collect();
    let results: Vec<Value> = c.checks.iter().map(|k| json!({ "ok": k.ok, "frame": k.frame, "message": k.message })).collect();
    json!({
        "script": name,
        "passed": error.is_none() && failures.is_empty(),
        "checks": c.checks.len(),
        "failed": failures.len(),
        "failures": failures,
        "results": results,
        "error": error,
        "log": c.log,
        "frames": frames,
        "duration_ms": started.elapsed().as_millis() as u64,
    })
}

fn haptic_counts() -> [u64; 2] {
    control::current_control().map(|c| c.haptics().map(|h| h.count)).unwrap_or([0, 0])
}

/// Call the hooks for what changed since they were last called (and, for a
/// frame, the "frame" hooks).
fn poll_hooks(nc: &NativeCallContext, ctx: &Rc<RefCell<Ctx>>, frame: Option<u64>) -> R<()> {
    let hooks = {
        let c = ctx.borrow();
        if c.in_hook || c.hooks.is_empty() {
            return Ok(());
        }
        c.hooks.clone()
    };
    let mut calls: Vec<(FnPtr, Dynamic)> = Vec::new();
    let state = control::current().and_then(|s| s.info()).map(|i| i.state).unwrap_or_default();
    let counts = haptic_counts();
    {
        let mut c = ctx.borrow_mut();
        if state != c.seen_state {
            c.seen_state = state.clone();
            calls.extend(hooks.iter().filter(|(e, _)| e == "state").map(|(_, f)| (f.clone(), Dynamic::from(state.clone()))));
        }
        for (i, name) in [(LEFT, "left"), (RIGHT, "right")] {
            if counts[i] != c.seen_haptics[i] {
                c.seen_haptics[i] = counts[i];
                let h = haptics_json(name);
                calls.extend(hooks.iter().filter(|(e, _)| e == "haptic").map(|(_, f)| (f.clone(), to_dyn(&h))));
            }
        }
        if let Some(n) = frame {
            let mut m = Map::new();
            m.insert("frame".into(), Dynamic::from(n as INT));
            calls.extend(hooks.iter().filter(|(e, _)| e == "frame").map(|(_, f)| (f.clone(), Dynamic::from_map(m.clone()))));
        }
    }
    if calls.is_empty() {
        return Ok(());
    }
    ctx.borrow_mut().in_hook = true;
    let mut result = Ok(());
    for (f, arg) in calls {
        if let Err(e) = f.call_within_context::<Dynamic>(nc, (arg,)) {
            result = Err(e);
            break;
        }
    }
    ctx.borrow_mut().in_hook = false;
    result
}

fn haptics_json(hand: &str) -> Value {
    let state = control::state();
    state["session"]["haptics"]
        .as_array()
        .and_then(|a| a.iter().find(|h| h["hand"] == hand).cloned())
        .unwrap_or(Value::Null)
}

/// Let `n` frames through (or, on the real-time clock, wait for them) and
/// wait until the app has ended them.
fn advance(nc: &NativeCallContext, ctx: &Rc<RefCell<Ctx>>, n: u64) -> R<()> {
    let one_by_one = !ctx.borrow().hooks.is_empty();
    let mut left = n;
    while left > 0 {
        let k = if one_by_one { 1 } else { left };
        if ctx.borrow().held {
            step_held(k)?;
        } else {
            wait_frames(k)?;
        }
        left -= k;
        poll_hooks(nc, ctx, Some(frame_now()))?;
    }
    Ok(())
}

/// The clock is held: allow `k` frames and wait until every frame that went
/// through the gate has ended.
fn step_held(k: u64) -> R<()> {
    hold_clock();
    let session = control::current().ok_or_else(|| err("frames: no session"))?;
    control::step_frames(&*session, k, STALL, || !CANCEL.load(Ordering::SeqCst)).map_err(|e| err(format!("frames({k}): {e}")))
}

/// The real-time clock: wait until the app has ended `k` more frames.
fn wait_frames(k: u64) -> R<()> {
    let start = frame_now();
    let mut last = (start, Instant::now());
    loop {
        going()?;
        let now = frame_now();
        if now >= start + k {
            return Ok(());
        }
        if now != last.0 {
            last = (now, Instant::now());
        } else if last.1.elapsed() > STALL {
            return Err(err(format!("frames({k}): the app ended frame {now} and stopped")));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn hand_name(h: &str) -> R<&'static str> {
    match h {
        "left" => Ok("left"),
        "right" => Ok("right"),
        other => Err(err(format!("no hand {other:?}: \"left\" or \"right\""))),
    }
}

fn num(d: &Dynamic) -> Option<f64> {
    d.as_float().map(|f| f as f64).ok().or_else(|| d.as_int().map(|i| i as f64).ok())
}

fn near(a: &Dynamic, b: &Dynamic, tol: f64) -> R<bool> {
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return Ok((x - y).abs() <= tol);
    }
    match (a.clone().try_cast::<Array>(), b.clone().try_cast::<Array>()) {
        (Some(x), Some(y)) if x.len() == y.len() => {
            for (p, q) in x.iter().zip(&y) {
                if !near(p, q, tol)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Some(_), Some(_)) => Ok(false),
        _ => Err(err(format!("near: numbers or arrays of them, not {} and {}", a.type_name(), b.type_name()))),
    }
}

/// The eyes side by side as the app drew them (or the window: `window`): of
/// the last frame it ended while the clock is held, else of the next frame.
fn picture(ctx: &Rc<RefCell<Ctx>>, window: bool) -> R<Arc<crate::shared::Image>> {
    let held = ctx.borrow().held;
    // No picture yet (a session's first frame is not shown): with the clock held
    // none ever would come, so let its first two frames through. One in standby
    // makes none, and an app that draws nothing is not stepped again and again.
    let first = |i: control::SessionInfo| i.state != "IDLE" && i.shown == 0 && i.frame < 2;
    while held && control::current().and_then(|s| s.info()).is_some_and(first) {
        step_held(1)?;
    }
    let frame = frame_now();
    let which = window as usize;
    if held {
        if let Some((f, img)) = &ctx.borrow().capture[which] {
            if *f == frame {
                return Ok(img.clone());
            }
        }
    }
    let timeout = Duration::from_secs(10);
    let what = if window { "capture_window" } else { "capture" };
    let take = || control::capture(window, timeout).map_err(|e| err(format!("{what}: {}", e.message())));
    let img = Arc::new(take()?);
    ctx.borrow_mut().capture[which] = Some((frame, img.clone()));
    Ok(img)
}

fn eyes_image(ctx: &Rc<RefCell<Ctx>>) -> R<Arc<crate::shared::Image>> {
    picture(ctx, false)
}

/// Write a picture as PNG (or BMP, by the extension); relative paths are
/// the script's folder's.
fn write_picture(ctx: &Rc<RefCell<Ctx>>, img: &crate::shared::Image, path: &str, what: &str) -> R<String> {
    let p = resolve(ctx, path);
    let bytes = if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bmp")) {
        control::bmp_bytes(img)
    } else {
        control::png_bytes(img).map_err(err)?
    };
    std::fs::write(&p, bytes).map_err(|e| err(format!("{what}: {}: {e}", p.display())))?;
    Ok(p.display().to_string())
}

/// A path as the script gives it: relative ones are in the script's folder.
fn resolve(ctx: &Rc<RefCell<Ctx>>, path: &str) -> PathBuf {
    let mut p = PathBuf::from(path);
    if p.is_relative() {
        if let Some(base) = &ctx.borrow().base {
            p = base.join(p);
        }
    }
    p
}

/// A device given as a map: settings lines, `preset` first (it loads the
/// preset the other lines then change).
fn device_lines(m: &Map) -> String {
    let line = |k: &str, v: &Dynamic| {
        let v = if v.is_string() { v.clone().into_string().unwrap_or_default() } else { v.to_string() };
        format!("{k}={v}")
    };
    let preset = m.iter().filter(|(k, _)| k.as_str() == "preset");
    let rest = m.iter().filter(|(k, _)| k.as_str() != "preset");
    preset.chain(rest).map(|(k, v)| line(k.as_str(), v)).collect::<Vec<_>>().join("\n")
}

/// The window took what views() / window() asked (or there is no window to
/// wait for, or a second went by).
fn window_settles(ask: &Value) {
    let Some(c) = control::current_control() else { return };
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let Some(state) = c.window_state() else { return };
        if !state.window {
            return;
        }
        let have = serde_json::to_value(&state).unwrap_or_default();
        let done = ask.as_object().is_none_or(|m| {
            m.iter().all(|(k, v)| match k.as_str() {
                "tab" => v.as_str().is_none_or(|t| have["tab"].as_str() == Some(&t.to_ascii_lowercase())),
                _ => have[k] == *v,
            })
        });
        if done {
            // And drawn with it laid out (the picture's place follows a pass later).
            let at = state.passes;
            while Instant::now() < deadline && c.window_state().is_some_and(|s| s.passes < at + 2) {
                std::thread::sleep(Duration::from_millis(2));
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// `[r, g, b, a]` at (x, y) of the window's picture.
fn window_pixel(ctx: &Rc<RefCell<Ctx>>, x: INT, y: INT) -> R<Array> {
    let img = picture(ctx, true)?;
    if x < 0 || y < 0 || x >= img.width as INT || y >= img.height as INT {
        return Err(err(format!("window_pixel({x}, {y}): outside the window ({} x {})", img.width, img.height)));
    }
    let i = ((y * img.width as INT + x) * 4) as usize;
    let p = &img.bgra[i..i + 4];
    Ok([p[2], p[1], p[0], p[3]].iter().map(|v| Dynamic::from(*v as INT)).collect())
}

fn pixel(ctx: &Rc<RefCell<Ctx>>, eye: usize, x: INT, y: INT) -> R<Array> {
    let img = eyes_image(ctx)?;
    let eye_w = img.width as INT / 2;
    if eye > 1 || x < 0 || y < 0 || x >= eye_w || y >= img.height as INT {
        return Err(err(format!("pixel({eye}, {x}, {y}): outside the eye ({eye_w} x {})", img.height)));
    }
    let i = ((y * img.width as INT + eye as INT * eye_w + x) * 4) as usize;
    let p = &img.bgra[i..i + 4];
    Ok([p[2], p[1], p[0], p[3]].iter().map(|v| Dynamic::from(*v as INT)).collect())
}

fn eye_index(e: &str) -> R<usize> {
    match e {
        "left" => Ok(0),
        "right" => Ok(1),
        other => Err(err(format!("no eye {other:?}: \"left\" or \"right\" (or 0, 1)"))),
    }
}

/// A line in the report and the log (`log(x)`).
fn log_line(ctx: &Rc<RefCell<Ctx>>, s: String) {
    xlog!("script: {s}");
    ctx.borrow_mut().log.push(s);
}

/// The engine with XRMimic's functions over `ctx`.
fn engine(ctx: &Rc<RefCell<Ctx>>) -> Engine {
    let mut e = Engine::new();
    // `import "lib/probe" as probe;` reads lib/probe.rhai beside the script.
    if let Some(base) = &ctx.borrow().base {
        e.set_module_resolver(rhai::module_resolvers::FileModuleResolver::new_with_path(base));
    }
    e.on_progress(|_| CANCEL.load(Ordering::SeqCst).then(|| STOPPED.into()));
    {
        let c = ctx.clone();
        e.on_print(move |s| {
            xlog!("script: {s}");
            c.borrow_mut().log.push(s.to_string());
        });
    }
    {
        let c = ctx.clone();
        e.on_debug(move |s, _, pos| {
            let line = format!("{s} ({pos})");
            xlog!("script: {line}");
            c.borrow_mut().log.push(line);
        });
    }

    // ------------------------------------------------ the user
    e.register_fn("head", |m: Map| -> R<()> { api("head", to_json(&Dynamic::from_map(m))?).map(|_| ()) });
    e.register_fn("eyes", |m: Map| -> R<()> { api("eyes", to_json(&Dynamic::from_map(m))?).map(|_| ()) });
    e.register_fn("presence", |on: bool| -> R<()> { api("presence", json!({ "present": on })).map(|_| ()) });
    e.register_fn("session", |limit: &str| -> R<()> { api("session", json!({ "limit": limit })).map(|_| ()) });
    e.register_fn("recenter", || -> R<()> { api("recenter", json!({})).map(|_| ()) });
    e.register_fn("recenter", |m: Map| -> R<()> { api("recenter", to_json(&Dynamic::from_map(m))?).map(|_| ()) });
    e.register_fn("controller", |hand: &str, m: Map| -> R<()> {
        let input = to_json(&Dynamic::from_map(m))?;
        api(&format!("controller/{}", hand_name(hand)?), json!({ "input": input })).map(|_| ())
    });
    e.register_fn("release", |hand: &str| -> R<()> {
        api(&format!("controller/{}", hand_name(hand)?), json!({ "input": {}, "replace": true })).map(|_| ())
    });
    e.register_fn("put", |hand: &str, pose: Dynamic| -> R<()> {
        let put = to_json(&pose)?;
        api(&format!("controller/{}", hand_name(hand)?), json!({ "put": put })).map(|_| ())
    });
    e.register_fn("hands", |on: bool| -> R<()> { api("hands", json!({ "on": on })).map(|_| ()) });
    let c = ctx.clone();
    e.register_fn("device", move |preset: &str| -> R<()> {
        // Settings lines, as the Device tab saves them.
        if preset.contains('=') {
            return set_device(&c, json!({ "settings": preset }));
        }
        // Already that device: leave its settings as they are.
        if crate::headset::device().preset.eq_ignore_ascii_case(preset) {
            return Ok(());
        }
        set_device(&c, json!({ "preset": preset }))
    });
    let c = ctx.clone();
    e.register_fn("device", move |m: Map| -> R<()> { set_device(&c, json!({ "settings": device_lines(&m) })) });

    // ------------------------------------------------ the window's user and the window
    e.register_fn("key", |name: &str, down: bool| -> R<()> {
        let k = if down { "down" } else { "up" };
        api("keys", json!({ k: name })).map(|_| ())
    });
    e.register_fn("press", |name: &str| -> R<()> { api("keys", json!({ "press": name })).map(|_| ()) });
    e.register_fn("release_keys", || -> R<()> { api("keys", json!({ "release_all": true })).map(|_| ()) });
    e.register_fn("drag", |kind: &str, dx: Dynamic, dy: Dynamic| -> R<()> {
        let (dx, dy) = (num(&dx).ok_or_else(|| err("drag: dx is a number"))?, num(&dy).ok_or_else(|| err("drag: dy is a number"))?);
        api("keys", json!({ "drag": { "kind": kind, "dx": dx, "dy": dy } })).map(|_| ())
    });
    e.register_fn("wheel", |n: Dynamic| -> R<()> {
        let n = num(&n).ok_or_else(|| err("wheel: notches, a number"))?;
        api("keys", json!({ "wheel": n })).map(|_| ())
    });
    e.register_fn("active_hand", |hand: &str| -> R<()> { api("active_hand", json!({ "hand": hand_name(hand)? })).map(|_| ()) });
    {
        let c = ctx.clone();
        e.register_fn("views", move |m: Map| -> R<()> {
            let ask = to_json(&Dynamic::from_map(m))?;
            api("views", ask.clone())?;
            window_settles(&ask);
            c.borrow_mut().capture[1] = None;
            Ok(())
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("window", move |m: Map| -> R<()> {
            let ask = to_json(&Dynamic::from_map(m))?;
            api("window", ask.clone())?;
            window_settles(&ask);
            c.borrow_mut().capture[1] = None;
            Ok(())
        });
    }
    e.register_fn("close", || -> R<()> { api("close", json!({})).map(|_| ()) });
    {
        let c = ctx.clone();
        e.register_fn("record", move |path: &str| -> R<String> {
            let body = if path.is_empty() { json!({ "on": true }) } else { json!({ "on": true, "path": resolve(&c, path) }) };
            Ok(api("record", body)?["path"].as_str().unwrap_or("").to_string())
        });
    }
    e.register_fn("record", || -> R<String> { Ok(api("record", json!({ "on": true }))?["path"].as_str().unwrap_or("").to_string()) });
    e.register_fn("record_stop", || -> R<Dynamic> { Ok(to_dyn(&api("record", json!({ "on": false }))?)) });
    e.register_fn("set_user", |m: Map| -> R<()> { api("user", to_json(&Dynamic::from_map(m))?).map(|_| ()) });
    {
        let c = ctx.clone();
        e.register_fn("turn", move |nc: NativeCallContext, m: Map, frames: INT| -> R<()> {
            let by = to_json(&Dynamic::from_map(m))?;
            let get = |k: &str| control::number(&by, k).map(|v| v.unwrap_or(0.0));
            let (dy, dp) = control::known(&by, &["yaw", "pitch"])
                .and_then(|()| Ok((get("yaw")?, get("pitch")?)))
                .map_err(|e| err(format!("turn: {e}")))?;
            let control = control::current_control().ok_or_else(|| err("turn: no session"))?;
            let user = control.user();
            let n = frames.max(0) as u64;
            if n == 0 {
                control.set_head(None, Some(user.yaw + dy), Some(user.pitch + dp));
                return Ok(());
            }
            for i in 1..=n {
                let t = i as f32 / n as f32;
                control.set_head(None, Some(user.yaw + dy * t), Some(user.pitch + dp * t));
                advance(&nc, &c, 1)?;
            }
            Ok(())
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("walk", move |nc: NativeCallContext, d: Array, frames: INT| -> R<()> {
            let control = control::current_control().ok_or_else(|| err("walk: no session"))?;
            let v: Vec<f32> = d.iter().filter_map(num).map(|x| x as f32).filter(|x| x.is_finite()).collect();
            if v.len() != 3 || d.len() != 3 {
                return Err(err("walk: [dx, dy, dz] (metres, STAGE)"));
            }
            let p0 = control.user().head_position;
            let n = frames.max(0) as u64;
            let at = |t: f32| [p0.x + v[0] * t, p0.y + v[1] * t, p0.z + v[2] * t];
            if n == 0 {
                control.set_head(Some(at(1.0)), None, None);
                return Ok(());
            }
            for i in 1..=n {
                control.set_head(Some(at(i as f32 / n as f32)), None, None);
                advance(&nc, &c, 1)?;
            }
            Ok(())
        });
    }

    // ------------------------------------------------ time
    {
        let c = ctx.clone();
        e.register_fn("frames", move |nc: NativeCallContext, n: INT| -> R<()> { advance(&nc, &c, n.max(0) as u64) });
    }
    e.register_fn("frame", || -> INT { frame_now() as INT });
    {
        let c = ctx.clone();
        let wait_state = move |nc: NativeCallContext, want: &str, timeout_ms: INT| -> R<bool> {
            let want = want.to_ascii_uppercase();
            let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
            // The states the session went through, kept after it ends: a
            // state passed through quickly (STOPPING) still counts.
            let mut control = session_control();
            let seen = control.as_ref().map(|c| c.states().len()).unwrap_or(0);
            loop {
                going()?;
                // No session yet when the wait began: every state of the one
                // that comes counts (`seen` is 0).
                if control.is_none() {
                    control = session_control();
                }
                // A session already gone (the app ended it at once): its last state.
                let info = control::current().and_then(|s| s.info());
                let between = info.is_none() && deadline > Instant::now() + END_GRACE;
                let state = match info {
                    Some(i) => i.state,
                    None => session_control().and_then(|c| c.states().last().cloned()).unwrap_or_default(),
                };
                poll_hooks(&nc, &c, None)?;
                let passed = control.as_ref().is_some_and(|c| c.states().iter().skip(seen).any(|s| *s == want));
                if state == want || passed {
                    return Ok(true);
                }
                if Instant::now() > deadline {
                    return Ok(false);
                }
                // Holding the clock: let the app on one frame at a time, once
                // it asks for one (in xrmimic-server the app's state comes over
                // the pipe: a frame let on before the app asked would race it).
                if c.borrow().held {
                    hold_clock();
                    if let Some(g) = control::current().and_then(|s| s.gate()) {
                        if g.status().1 == 0 && g.waiting() {
                            g.step(1);
                        }
                    }
                }
                AWAITS_SESSION.store(between, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                AWAITS_SESSION.store(false, Ordering::SeqCst);
            }
        };
        let w2 = wait_state.clone();
        e.register_fn("wait_state", wait_state);
        e.register_fn("wait_state", move |nc: NativeCallContext, want: &str| -> R<bool> { w2(nc, want, 10_000) });
    }
    {
        let c = ctx.clone();
        e.register_fn("realtime", move || {
            let mut c = c.borrow_mut();
            if c.held {
                c.held = false;
                release_clock();
            }
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("stepped", move || {
            c.borrow_mut().held = true;
            hold_clock();
            settle();
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("sleep", move |nc: NativeCallContext, ms: INT| -> R<()> {
            let deadline = Instant::now() + Duration::from_millis(ms.max(0) as u64);
            while Instant::now() < deadline {
                going()?;
                poll_hooks(&nc, &c, None)?;
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        });
    }

    // ------------------------------------------------ reading
    e.register_fn("state", || -> Dynamic { to_dyn(&control::state()) });
    {
        let c = ctx.clone();
        e.register_fn("pixel", move |eye: INT, x: INT, y: INT| -> R<Array> {
            if !(0..=1).contains(&eye) {
                return Err(err(format!("no eye {eye}: 0 (left) or 1 (right)")));
            }
            pixel(&c, eye as usize, x, y)
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("pixel", move |eye: &str, x: INT, y: INT| -> R<Array> { pixel(&c, eye_index(eye)?, x, y) });
    }
    {
        let c = ctx.clone();
        e.register_fn("capture", move |path: &str| -> R<String> {
            let img = eyes_image(&c)?;
            write_picture(&c, &img, path, "capture")
        });
    }
    e.register_fn("haptics", |hand: &str| -> R<Dynamic> { Ok(to_dyn(&haptics_json(hand_name(hand)?))) });
    e.register_fn("states", || -> Array {
        session_control().map(|c| c.states()).unwrap_or_default().into_iter().map(Dynamic::from).collect()
    });
    e.register_fn("profile", || -> String { control::state()["session"]["profile"].as_str().unwrap_or("").to_string() });
    e.register_fn("dpad", |hand: &str| -> R<Map> {
        let hand = hand_name(hand)?;
        let mut out = Map::new();
        for d in control::state()["session"]["dpad"].as_array().into_iter().flatten().filter(|d| d["hand"] == hand) {
            let mut m = Map::new();
            for k in ["up", "down", "left", "right", "center"] {
                m.insert(k.into(), Dynamic::from(d[k].as_bool().unwrap_or(false)));
            }
            out.insert(d["input"].as_str().unwrap_or("").into(), Dynamic::from_map(m));
        }
        Ok(out)
    });
    e.register_fn("calls", |name: &str| -> Dynamic { to_dyn(&control::call("calls", &json!({ "name": name })).unwrap_or_default()["calls"]) });
    e.register_fn("calls", |name: &str, n: INT| -> Dynamic {
        to_dyn(&control::call("calls", &json!({ "name": name, "limit": n.max(0) })).unwrap_or_default()["calls"])
    });
    {
        let c = ctx.clone();
        e.register_fn("window_pixel", move |x: INT, y: INT| -> R<Array> { window_pixel(&c, x, y) });
    }
    {
        let c = ctx.clone();
        e.register_fn("window_size", move || -> R<Array> {
            let img = picture(&c, true)?;
            Ok(vec![Dynamic::from(img.width as INT), Dynamic::from(img.height as INT)])
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("eye_size", move || -> R<Array> {
            let img = eyes_image(&c)?;
            Ok(vec![Dynamic::from(img.width as INT / 2), Dynamic::from(img.height as INT)])
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("capture_window", move |path: &str| -> R<String> {
            let img = picture(&c, true)?;
            write_picture(&c, &img, path, "capture_window")
        });
    }
    e.register_fn("called", |name: &str| -> INT {
        crate::log::counts().into_iter().find(|(n, _)| *n == name).map(|(_, k)| k as INT).unwrap_or(0)
    });
    {
        let c = ctx.clone();
        e.register_fn("fps", move || -> FLOAT {
            let mut c = c.borrow_mut();
            let (t, f) = c.fps_mark;
            let now = frame_now();
            let secs = t.elapsed().as_secs_f64();
            c.fps_mark = (Instant::now(), now);
            if secs <= 0.0 {
                0.0
            } else {
                (now.saturating_sub(f) as f64 / secs) as FLOAT
            }
        });
    }

    // ------------------------------------------------ checks
    {
        let c = ctx.clone();
        e.register_fn("expect", move |ok: bool, msg: &str| -> bool {
            c.borrow_mut().checks.push(Check { ok, message: msg.to_string(), frame: frame_now() });
            if !ok {
                xlog!("script: expect failed: {msg}");
            }
            ok
        });
    }
    {
        let c = ctx.clone();
        e.register_fn("require", move |ok: bool, msg: &str| -> R<()> {
            let mut c = c.borrow_mut();
            c.checks.push(Check { ok, message: msg.to_string(), frame: frame_now() });
            if ok {
                return Ok(());
            }
            xlog!("script: require failed: {msg}");
            c.required = true;
            Err(err(format!("require failed: {msg}")))
        });
    }
    e.register_fn("near", |a: Dynamic, b: Dynamic, tol: Dynamic| -> R<bool> {
        let tol = num(&tol).ok_or_else(|| err("near: the tolerance is a number"))?;
        near(&a, &b, tol)
    });
    // log(x) for any x (numbers too: not Rhai's logarithm).
    {
        let c = ctx.clone();
        e.register_fn("log", move |msg: Dynamic| log_line(&c, msg.to_string()));
        let c = ctx.clone();
        e.register_fn("log", move |x: FLOAT| log_line(&c, x.to_string()));
        let c = ctx.clone();
        e.register_fn("log", move |x: INT| log_line(&c, x.to_string()));
    }

    // ------------------------------------------------ hooks
    {
        let c = ctx.clone();
        e.register_fn("on", move |event: &str, f: FnPtr| -> R<()> {
            if !matches!(event, "state" | "haptic" | "frame") {
                return Err(err(format!("on: no event {event:?}: \"state\", \"haptic\" or \"frame\"")));
            }
            let mut c = c.borrow_mut();
            // A first state hook is called with the state as it is now (at its
            // next poll), however early or late the app got there.
            if event == "state" && !c.hooks.iter().any(|(e, _)| e == "state") {
                c.seen_state.clear();
            }
            c.hooks.push((event.to_string(), f));
            Ok(())
        });
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(src: &str) -> R<Dynamic> {
        let ctx = Rc::new(RefCell::new(Ctx {
            base: None,
            checks: Vec::new(),
            log: Vec::new(),
            held: false,
            hooks: Vec::new(),
            in_hook: false,
            seen_state: String::new(),
            seen_haptics: [0, 0],
            fps_mark: (Instant::now(), 0),
            capture: [None, None],
            required: false,
        }));
        engine(&ctx).eval::<Dynamic>(src)
    }

    #[test]
    fn checks_and_numbers() {
        // CANCEL is shared with the tests that stop a script.
        let _one = control::tests::session();
        CANCEL.store(false, Ordering::SeqCst);
        assert!(eval("near(1.0, 1.05, 0.1)").unwrap().as_bool().unwrap());
        assert!(!eval("near([1.0, 2], [1.0, 2.5], 0.1)").unwrap().as_bool().unwrap());
        assert!(eval("expect(1 < 2, \"x\")").unwrap().as_bool().unwrap());
        assert!(eval("require(false, \"stop\")").unwrap_err().to_string().contains("require failed: stop"));
        assert!(eval("on(\"nope\", |x| x)").is_err());
        for wrong in ["turn(#{yw: 0.5}, 0)", "turn(#{yaw: \"0.5\"}, 0)"] {
            assert!(eval(wrong).unwrap_err().to_string().contains("turn: "), "{wrong}");
        }
        // Script numbers are f32: a recording's literals read back exactly.
        assert_eq!(eval("0.3").unwrap().as_float().unwrap(), 0.3f32);
    }

    /// Start a script without waiting for it.
    fn start(source: &str) {
        run_request(&json!({ "source": source, "async": true })).unwrap();
    }

    fn report() -> Value {
        while running() {
            std::thread::sleep(Duration::from_millis(1));
        }
        status()["report"].clone()
    }

    #[test]
    fn a_stop_right_after_the_start_is_kept() {
        let (_one, _s) = control::tests::session();
        for _ in 0..20 {
            start("sleep(200)");
            cancel();
            assert_eq!(report()["error"], STOPPED);
        }
    }

    #[test]
    fn a_destroyed_session_does_not_wait_for_a_script_that_waits_for_the_next() {
        let (_one, s) = control::tests::session();
        start("wait_state(\"READY\", 20000)");
        std::thread::sleep(Duration::from_millis(50));
        control::unregister(1, Vec::new());
        let t = Instant::now();
        session_destroyed();
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        cancel();
        report();
        // One about to end is waited for: its report is written before the app goes on.
        control::register(1, s);
        start("wait_state(\"READY\", 300)");
        control::unregister(1, Vec::new());
        session_destroyed();
        assert!(!running());
    }
}
