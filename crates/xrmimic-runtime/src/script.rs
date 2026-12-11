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
//!   `hands(bool)`, `device("index")`, `set_user(#{...})` (exact values, as
//!   recordings write them); over frames: `turn(#{yaw, pitch}, frames)`,
//!   `walk([dx, dy, dz], frames)`;
//! - time: `frames(n)`, `frame()`, `wait_state("FOCUSED", timeout_ms)`,
//!   `realtime()`, `stepped()`, `sleep(ms)`;
//! - reading: `state()`, `pixel(eye, x, y)`, `capture("eyes.png")`,
//!   `haptics("right")`, `called("xrSyncActions")`, `fps()`;
//! - checks: `expect(cond, msg)`, `require(cond, msg)`, `near(a, b, tol)`, `log(msg)`;
//! - hooks: `on("state" | "haptic" | "frame", |x| ...)`.
//!
//! The end is a report (crate::script::Report): logged, shown in the
//! window's Logs tab, written to XRMIMIC_SCRIPT_REPORT as JSON (scripts from
//! XRMIMIC_SCRIPT), returned by `/v1/script`. XRMIMIC_SCRIPT_EXIT=1 then asks
//! the app to quit; a failed script ends the process with exit code 1 once
//! the session is gone, and a process still there after a grace period ends
//! with 0 (passed) or 1.

use crate::control::{self, ApiError};
use crate::xlog;
use rhai::{Array, Dynamic, Engine, EvalAltResult, FnPtr, Map, NativeCallContext, FLOAT, INT};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use xrmimic_core::sim::{LEFT, RIGHT};

type R<T> = Result<T, Box<EvalAltResult>>;

/// The frame clock is held from the first session's first frame for XRMIMIC_SCRIPT.
static CLAIMED: AtomicBool = AtomicBool::new(false);
/// A script runs (one at a time).
static RUNNING: AtomicBool = AtomicBool::new(false);
/// The running script is asked to stop (crate::script::cancel).
static CANCEL: AtomicBool = AtomicBool::new(false);
static LAST_REPORT: Mutex<Option<Value>> = Mutex::new(None);
static ENV_SCRIPT: Once = Once::new();

/// How long frames(n) waits for the app without it ending a frame.
const STALL: Duration = Duration::from_secs(60);
/// How long a quitting app has before XRMIMIC_SCRIPT_EXIT ends the process.
const EXIT_GRACE: Duration = Duration::from_secs(15);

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
            let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()));
            let report = run(&path.display().to_string(), source, path.parent().map(Path::to_path_buf));
            finish(&report);
            if let Some(out) = std::env::var_os("XRMIMIC_SCRIPT_REPORT").filter(|v| !v.is_empty()) {
                let text = serde_json::to_string_pretty(&report).unwrap_or_default();
                if let Err(e) = std::fs::write(&out, text) {
                    xlog!("script: cannot write the report to {}: {e}", Path::new(&out).display());
                }
            }
            RUNNING.store(false, Ordering::SeqCst);
            if std::env::var("XRMIMIC_SCRIPT_EXIT").is_ok_and(|v| !v.is_empty() && v != "0") {
                exit_after(report["passed"].as_bool().unwrap_or(false));
            }
        });
    });
}

/// XRMIMIC_SCRIPT_EXIT: ask the app to quit (as closing the window does);
/// end the process if it fails (once the session is gone) or lingers.
fn exit_after(passed: bool) {
    xlog!("script: asking the app to quit (XRMIMIC_SCRIPT_EXIT)");
    if let Some(c) = control::current_control() {
        c.request_close();
    }
    let deadline = Instant::now() + EXIT_GRACE;
    while Instant::now() < deadline {
        if !passed && control::current().and_then(|s| s.info()).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let code = if passed { 0 } else { 1 };
    xlog!("script: ending the process with exit code {code}");
    std::process::exit(code);
}

/// `POST /v1/script {source | path, async?}`.
pub fn run_request(body: &Value) -> Result<Value, ApiError> {
    let (name, source, base) = match (body["source"].as_str(), body["path"].as_str()) {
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
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("xrmimic-script".into()).spawn(move || {
        let report = run(&name, Ok(source), base);
        finish(&report);
        RUNNING.store(false, Ordering::SeqCst);
        let _ = tx.send(report);
    });
    if let Err(e) = spawned {
        RUNNING.store(false, Ordering::SeqCst);
        return Err(ApiError::new(500, e.to_string()));
    }
    if body["async"].as_bool().unwrap_or(false) {
        return Ok(json!({ "ok": true, "running": true }));
    }
    rx.recv().map_err(|_| ApiError::new(500, "the script's thread ended without a report"))
}

/// Stop the running script (it ends at its next step or wait, as failed).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

#[cfg_attr(not(windows), allow(dead_code))]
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
    /// The last capture, and the frame it is of (while the clock is held).
    capture: Option<(u64, Arc<crate::shared::Image>)>,
    /// require() failed: the error that stops the script is not a second failure.
    required: bool,
}

fn err(msg: impl Into<String>) -> Box<EvalAltResult> {
    msg.into().into()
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
    if let Some(s) = control::current() {
        if let Some(g) = s.gate() {
            g.set_paused(false);
        }
        if let Some(c) = s.control() {
            c.set_stepped(env_stepped());
        }
    }
}

/// Run a script to its end; the report.
fn run(name: &str, source: Result<String, String>, base: Option<PathBuf>) -> Value {
    let started = Instant::now();
    CANCEL.store(false, Ordering::SeqCst);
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
        capture: None,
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
    control::current_control().map(|c| c.haptics(crate::time::now_ns()).map(|h| h.count)).unwrap_or([0, 0])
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
    let gate = session.gate().ok_or_else(|| err("frames: no session"))?;
    let ended = |s: &Arc<dyn control::ControlledSession>| s.info().map(|i| i.frame);
    let start = ended(&session).ok_or_else(|| err("frames: the session ended"))?;
    let target_pass = gate.passed() + k;
    gate.step(k);
    let mut last = (start, gate.passed(), Instant::now());
    loop {
        going()?;
        let passed = gate.passed();
        let Some(now) = ended(&session) else { return Err(err("frames: the session ended")) };
        if passed >= target_pass && now >= passed {
            return Ok(());
        }
        // A frame the app waited for but threw away (no xrEndFrame) never
        // ends: enough frames ended and nothing moved for half a second.
        if passed >= target_pass && now >= start + k && last.2.elapsed() > Duration::from_millis(500) {
            return Ok(());
        }
        if (now, passed) != (last.0, last.1) {
            last = (now, passed, Instant::now());
        } else if last.2.elapsed() > STALL {
            return Err(err(format!(
                "frames({k}): the app ended frame {now} and stopped ({} s without a frame)",
                STALL.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_micros(200));
    }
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

/// The eyes side by side as the app drew them: of the last frame it ended
/// while the clock is held, else of the next frame.
fn eyes_image(ctx: &Rc<RefCell<Ctx>>) -> R<Arc<crate::shared::Image>> {
    let held = ctx.borrow().held;
    let frame = frame_now();
    if held {
        if let Some((f, img)) = &ctx.borrow().capture {
            if *f == frame {
                return Ok(img.clone());
            }
        }
    }
    let timeout = Duration::from_secs(10);
    let take = || control::capture(false, timeout).map_err(|e| err(format!("capture: {}", e.message())));
    let mut img = take()?;
    if held {
        // The first answer may come from a window pass that began before the
        // last frame ended; the second is from a later pass, so of that frame.
        img = take()?;
    }
    let img = Arc::new(img);
    ctx.borrow_mut().capture = Some((frame, img.clone()));
    Ok(img)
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

/// The engine with XRMimic's functions over `ctx`.
fn engine(ctx: &Rc<RefCell<Ctx>>) -> Engine {
    let mut e = Engine::new();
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
    e.register_fn("device", |preset: &str| -> R<()> {
        // Already that device: leave its settings as they are.
        if crate::headset::device().preset.eq_ignore_ascii_case(preset) {
            return Ok(());
        }
        api("device", json!({ "preset": preset })).map(|_| ())
    });
    e.register_fn("set_user", |m: Map| -> R<()> { api("user", to_json(&Dynamic::from_map(m))?).map(|_| ()) });
    {
        let c = ctx.clone();
        e.register_fn("turn", move |nc: NativeCallContext, m: Map, frames: INT| -> R<()> {
            let control = control::current_control().ok_or_else(|| err("turn: no session"))?;
            let user = control.user();
            let get = |k: &str| m.get(k).and_then(num).unwrap_or(0.0) as f32;
            let (dy, dp) = (get("yaw"), get("pitch"));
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
            let v: Vec<f32> = d.iter().filter_map(num).map(|x| x as f32).collect();
            if v.len() != 3 {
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
            loop {
                going()?;
                let state = control::current().and_then(|s| s.info()).map(|i| i.state).unwrap_or_default();
                poll_hooks(&nc, &c, None)?;
                if state == want {
                    return Ok(true);
                }
                if Instant::now() > deadline {
                    return Ok(false);
                }
                // Holding the clock: let the app on one frame at a time.
                if c.borrow().held {
                    hold_clock();
                    if let Some(g) = control::current().and_then(|s| s.gate()) {
                        if g.status().1 == 0 {
                            g.step(1);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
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
            let mut p = PathBuf::from(path);
            if p.is_relative() {
                if let Some(base) = &c.borrow().base {
                    p = base.join(p);
                }
            }
            let bytes = if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bmp")) {
                control::bmp_bytes(&img)
            } else {
                control::png_bytes(&img).map_err(err)?
            };
            std::fs::write(&p, bytes).map_err(|e| err(format!("capture: {}: {e}", p.display())))?;
            Ok(p.display().to_string())
        });
    }
    e.register_fn("haptics", |hand: &str| -> R<Dynamic> { Ok(to_dyn(&haptics_json(hand_name(hand)?))) });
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
    {
        let c = ctx.clone();
        e.register_fn("log", move |msg: Dynamic| {
            let s = msg.to_string();
            xlog!("script: {s}");
            c.borrow_mut().log.push(s);
        });
    }

    // ------------------------------------------------ hooks
    {
        let c = ctx.clone();
        e.register_fn("on", move |event: &str, f: FnPtr| -> R<()> {
            if !matches!(event, "state" | "haptic" | "frame") {
                return Err(err(format!("on: no event {event:?}: \"state\", \"haptic\" or \"frame\"")));
            }
            c.borrow_mut().hooks.push((event.to_string(), f));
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
            capture: None,
            required: false,
        }));
        engine(&ctx).eval::<Dynamic>(src)
    }

    #[test]
    fn checks_and_numbers() {
        assert!(eval("near(1.0, 1.05, 0.1)").unwrap().as_bool().unwrap());
        assert!(!eval("near([1.0, 2], [1.0, 2.5], 0.1)").unwrap().as_bool().unwrap());
        assert!(eval("expect(1 < 2, \"x\")").unwrap().as_bool().unwrap());
        assert!(eval("require(false, \"stop\")").unwrap_err().to_string().contains("require failed: stop"));
        assert!(eval("on(\"nope\", |x| x)").is_err());
        // Script numbers are f32: a recording's literals read back exactly.
        assert_eq!(eval("0.3").unwrap().as_float().unwrap(), 0.3f32);
    }
}
