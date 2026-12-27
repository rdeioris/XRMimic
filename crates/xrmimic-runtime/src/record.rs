//! Recordings: the simulated user as each frame ends, written as a test
//! script (crate::script) that plays it back.
//!
//! Started and stopped by the headset window's Record button (or F9) and by
//! `POST /v1/record`. While on, every frame the session ends adds what about
//! the user changed since the frame before: head position, yaw and pitch, the
//! eyes, presence, hands mode, and each controller's put-down pose and inputs.
//! The script that comes out is a header with the device preset, then
//! `set_user(#{...})` lines (exact values, not moves) between `frames(n)`
//! lines, so it can be read, edited and given checks. Replayed on the stepped
//! clock (as scripts run by default) it gives the app the same user on the
//! same frames every time.

use crate::control::{input_json, known, pose_json, text, ApiError, ApiResult};
use crate::shared::Mutex;
use crate::xlog;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use xrmimic_core::sim::{SimState, LEFT, RIGHT};

static ON: AtomicBool = AtomicBool::new(false);
static RECORDING: Mutex<Option<Recording>> = Mutex::new(None);

struct Recording {
    path: PathBuf,
    app: String,
    preset: String,
    /// The script's body so far.
    body: String,
    /// The user as last written: (key, value as script text).
    last: Vec<(String, String)>,
    /// Frames recorded since the last set_user, not yet written as frames(n).
    pending: u64,
    frames: u64,
    first_frame: Option<u64>,
    started: Instant,
}

/// A recording is running.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The recording in progress: frames so far, and for how long.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn status() -> Option<(u64, Duration)> {
    RECORDING.lock().unwrap().as_ref().map(|r| (r.frames, r.started.elapsed()))
}

/// The file of the recording in progress.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn file() -> Option<PathBuf> {
    RECORDING.lock().unwrap().as_ref().map(|r| r.path.clone())
}

/// Where recordings go without a path: XRMIMIC_RECORD_DIR, else Documents\XRMimic.
pub fn folder() -> PathBuf {
    std::env::var_os("XRMIMIC_RECORD_DIR").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
        home.join("Documents").join("XRMimic")
    })
}

fn default_path() -> PathBuf {
    let dir = folder();
    let _ = std::fs::create_dir_all(&dir);
    (1..)
        .map(|n| dir.join(format!("recording-{n}.rhai")))
        .find(|p| !p.exists())
        .unwrap()
}

/// Start recording into `path` (a new file in the default folder if None).
pub fn start(path: Option<PathBuf>) -> Result<PathBuf, String> {
    // Before taking the lock: frames end (and record) under the runtime's lock.
    let app = crate::control::current().and_then(|s| s.info()).map(|i| i.app).unwrap_or_default();
    let mut r = RECORDING.lock().unwrap();
    if let Some(r) = r.as_ref() {
        return Err(format!("already recording to {}", r.path.display()));
    }
    let path = path.unwrap_or_else(default_path);
    // Fail now rather than when the recording stops.
    std::fs::write(&path, "").map_err(|e| format!("{}: {e}", path.display()))?;
    *r = Some(Recording {
        path: path.clone(),
        app,
        preset: crate::headset::device().preset,
        body: String::new(),
        last: Vec::new(),
        pending: 0,
        frames: 0,
        first_frame: None,
        started: Instant::now(),
    });
    ON.store(true, Ordering::Relaxed);
    xlog!("recording the user to {}", path.display());
    crate::trace::note("XRMimic record", format!("recording to {}", path.display()));
    Ok(path)
}

/// Stop and write the recording: (its file, frames, the script).
pub fn stop() -> Result<(PathBuf, u64, String), String> {
    let mut r = RECORDING.lock().unwrap().take().ok_or("not recording")?;
    ON.store(false, Ordering::Relaxed);
    flush_frames(&mut r);
    let mut text = format!(
        "// XRMimic recording: {} frames of {:?}{}.\n\
         // Replay: run it as a script (XRMIMIC_SCRIPT=<this file>); on the stepped clock\n\
         // every replay gives the app the same user on the same frames.\n\
         device({:?});\n",
        r.frames,
        r.app,
        r.first_frame.map(|f| format!(", from its frame {f}")).unwrap_or_default(),
        r.preset,
    );
    text.push_str(&r.body);
    std::fs::write(&r.path, &text).map_err(|e| format!("{}: {e}", r.path.display()))?;
    xlog!("recorded {} frames to {}", r.frames, r.path.display());
    crate::trace::note("XRMimic record", format!("recorded {} frames to {}", r.frames, r.path.display()));
    Ok((r.path, r.frames, text))
}

/// The window's Record button and F9: start in the default folder, or stop.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn toggle() {
    use crate::notify::{post, Act, Note};
    let stopping = on();
    if stopping {
        match stop() {
            Ok((path, frames, _)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                post(Note::new("Recording saved", format!("{name}, {frames} frames")).act(Act::Replay(path.clone())).act(Act::Show(path)));
                return;
            }
            Err(e) => {
                xlog!("record: {e}");
                post(Note::error("The recording was not saved", e));
            }
        }
    } else if let Err(e) = start(None) {
        xlog!("record: {e}");
        post(Note::error("Recording could not start", e));
    }
}

/// `POST /v1/record {on, path?}`.
pub fn request(body: &Value) -> ApiResult {
    known(body, &["on", "path"])?;
    let path = text(body, "path")?.map(PathBuf::from);
    let want = body["on"].as_bool().ok_or("record: {\"on\": true|false, \"path\"?: file}")?;
    if want {
        let path = start(path).map_err(|e| ApiError::new(409, e))?;
        Ok(json!({ "ok": true, "recording": true, "path": path }))
    } else {
        let (path, frames, script) = stop().map_err(|e| ApiError::new(409, e))?;
        Ok(json!({ "ok": true, "recording": false, "path": path, "frames": frames, "script": script }))
    }
}

/// The session ended frame `frame` with the user so: record what changed.
pub fn frame(frame: u64, user: &SimState, hands: bool) {
    let mut guard = RECORDING.lock().unwrap();
    let Some(r) = guard.as_mut() else { return };
    r.first_frame.get_or_insert(frame);
    let now = flatten(user, hands);
    let changed: Vec<(String, String)> = now.iter().filter(|kv| !r.last.contains(kv)).cloned().collect();
    if !changed.is_empty() {
        flush_frames(r);
        r.body.push_str(&format!("set_user({});\n", nest(&changed)));
        r.last = now;
    }
    r.pending += 1;
    r.frames += 1;
}

fn flush_frames(r: &mut Recording) {
    if r.pending > 0 {
        r.body.push_str(&format!("frames({});\n", r.pending));
        r.pending = 0;
    }
}

/// The user as (key, script text) pairs; a hand's put pose and each input
/// are keys of their own (`right.input.trigger`), so a change writes only them.
fn flatten(u: &SimState, hands: bool) -> Vec<(String, String)> {
    let p = u.head_position;
    let mut out = vec![
        ("head".to_string(), lit(&json!([p.x, p.y, p.z]))),
        ("yaw".to_string(), lit(&json!(u.yaw))),
        ("pitch".to_string(), lit(&json!(u.pitch))),
        ("eyes".to_string(), lit(&json!([u.gaze_yaw, u.gaze_pitch]))),
        ("eyes_tracked".to_string(), lit(&json!(u.gaze_tracked))),
        ("present".to_string(), lit(&json!(u.user_present))),
        ("hands".to_string(), lit(&json!(hands))),
    ];
    for (name, h) in [("left", LEFT), ("right", RIGHT)] {
        let put = u.placed[h].as_ref().map(pose_json).unwrap_or(Value::Null);
        out.push((format!("{name}.put"), lit(&put)));
        if let Value::Object(inputs) = input_json(&u.controllers[h]) {
            for (k, v) in inputs {
                out.push((format!("{name}.input.{k}"), lit(&v)));
            }
        }
    }
    out
}

/// Flattened keys back into a script map: `#{yaw: 0.1, right: #{input: #{trigger: 1.0}}}`.
fn nest(kv: &[(String, String)]) -> String {
    let mut top: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    for (k, v) in kv {
        match k.split_once('.') {
            None => plain.push(format!("{k}: {v}")),
            Some((head, rest)) => match top.iter_mut().find(|(h, _)| h == head) {
                Some((_, list)) => list.push((rest.to_string(), v.clone())),
                None => top.push((head.to_string(), vec![(rest.to_string(), v.clone())])),
            },
        }
    }
    for (k, list) in top {
        plain.push(format!("{k}: {}", nest(&list)));
    }
    format!("#{{{}}}", plain.join(", "))
}

/// A JSON value as a script literal. Numbers are written as the f32 they
/// came from (the shortest text that reads back to the same f32; scripts'
/// numbers are f32), always with a decimal point.
pub fn lit(v: &Value) -> String {
    match v {
        Value::Null => "()".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0) as f32;
            let s = format!("{f}");
            if s.contains(['.', 'e', 'E', 'i', 'N']) {
                s
            } else {
                format!("{s}.0")
            }
        }
        Value::String(s) => format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
        Value::Array(a) => format!("[{}]", a.iter().map(lit).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => format!("#{{{}}}", m.iter().map(|(k, v)| format!("{k}: {}", lit(v))).collect::<Vec<_>>().join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_read_back_as_the_same_f32() {
        assert_eq!(lit(&json!(0.3f32)), "0.3");
        assert_eq!(lit(&json!(1.0f32)), "1.0");
        assert_eq!(lit(&json!(-2.0f32)), "-2.0");
        assert_eq!(lit(&json!(null)), "()");
        assert_eq!(lit(&json!([true, 0.5f32])), "[true, 0.5]");
        for x in [0.1f32, 1.7f32, -0.35f32, 1e-7f32, 123456.79f32] {
            let back: f32 = lit(&json!(x)).parse().unwrap();
            assert_eq!(back, x);
        }
    }

    #[test]
    fn what_is_lost_is_recorded() {
        let mut u = SimState::new(&xrmimic_core::device::DeviceProfile::quest2());
        let before = flatten(&u, false);
        u.gaze_tracked = false;
        u.controllers[LEFT].disconnected = true;
        u.controllers[RIGHT].hand_hidden = true;
        u.controllers[RIGHT].squeeze_force = Some(0.5);
        let changed: Vec<_> = flatten(&u, false).into_iter().filter(|kv| !before.contains(kv)).collect();
        let script = "#{eyes_tracked: false, left: #{input: #{disconnected: true}}, right: #{input: #{hand_hidden: true, squeeze_force: 0.5}}}";
        assert_eq!(nest(&changed), script);
    }

    #[test]
    fn changes_nest_into_one_map() {
        let kv = vec![
            ("yaw".to_string(), "0.5".to_string()),
            ("right.input.trigger".to_string(), "1.0".to_string()),
            ("right.put".to_string(), "()".to_string()),
            ("left.input.squeeze".to_string(), "0.25".to_string()),
        ];
        assert_eq!(nest(&kv), "#{yaw: 0.5, right: #{put: (), input: #{trigger: 1.0}}, left: #{input: #{squeeze: 0.25}}}");
    }
}
