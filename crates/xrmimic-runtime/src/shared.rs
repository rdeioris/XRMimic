//! State the runtime shares with the session's headset thread.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, LazyLock};
use xrmimic_core::math::Pose;

/// A mutex that a panic does not poison: one thread's failure must not make
/// every later call of the session fail. `lock()` never returns an error.
#[derive(Default)]
pub struct Mutex<T>(std::sync::Mutex<T>);

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Mutex<T> {
        Mutex(std::sync::Mutex::new(value))
    }

    pub fn lock(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, T>> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// How a layer's colours combine with what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Blend {
    /// No XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT: alpha ignored.
    #[default]
    Opaque,
    /// Source alpha, colours already multiplied by it (OpenXR's default).
    Premultiplied,
    /// Source alpha with XR_COMPOSITION_LAYER_UNPREMULTIPLIED_ALPHA_BIT.
    Straight,
}

/// The shape of a layer drawn over the projection layer.
#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Shape {
    /// Width and height in metres.
    Quad { width: f32, height: f32 },
    /// XR_KHR_composition_layer_cylinder: arc of `central_angle` radians at
    /// `radius` metres around the pose, `height` metres tall.
    Cylinder { radius: f32, central_angle: f32, height: f32 },
    /// XR_KHR_composition_layer_equirect2: sphere section `h_angle` radians
    /// wide, from `upper` to `lower` radians of elevation, at `radius`. An
    /// `infinite` sphere is centred on each eye instead of the pose's position.
    /// `uv`: where the band's (u, v) reads the texture, (u * uv[0] + uv[2],
    /// v * uv[1] + uv[3]): (1, 1, 0, 0) but for XR_KHR_composition_layer_equirect
    /// layers (math::equirect1_band).
    Equirect { radius: f32, h_angle: f32, upper: f32, lower: f32, infinite: bool, uv: [f32; 4] },
    /// XR_KHR_composition_layer_cube: a cube map at infinity, centred on each
    /// eye, turned by the pose's orientation.
    Cube,
}

/// XR_KHR_composition_layer_depth for one eye of the projection layer: `near`
/// is the distance (m) at depth `min`, `far` at `max` (near > far: reversed;
/// either may be infinite).
#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct DepthInfo {
    pub min: f32,
    pub max: f32,
    pub near: f32,
    pub far: f32,
}

/// XR_KHR_composition_layer_color_scale_bias: a layer's colour (RGBA, as
/// sampled) becomes colour * scale + bias.
#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct ScaleBias {
    pub scale: [f32; 4],
    pub bias: [f32; 4],
}

impl ScaleBias {
    /// The eight values a shader takes: scale, then bias (identity for None).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn values(c: Option<ScaleBias>) -> [f32; 8] {
        let c = c.unwrap_or(ScaleBias { scale: [1.0; 4], bias: [0.0; 4] });
        let (s, b) = (c.scale, c.bias);
        [s[0], s[1], s[2], s[3], b[0], b[1], b[2], b[3]]
    }
}

/// Where a quad or cylinder layer sits (in STAGE space, resolved when it was
/// submitted) and how it is drawn.
#[derive(Clone, Copy, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))] // drawn by the Windows headset window only
pub struct QuadMeta {
    pub pose: Pose,
    pub shape: Shape,
    pub left: bool,
    pub right: bool,
    pub blend: Blend,
    /// XR_EXT_composition_layer_inverted_alpha: the layer's alpha is 1 - its texture's.
    pub inverted: bool,
    /// XR_FB_composition_layer_depth_test: the XrCompareOpFB its distance is
    /// tested with against the projection layer's depth (None: drawn over it).
    pub depth_test: Option<i32>,
    /// XR_KHR_composition_layer_color_scale_bias (None: as sampled).
    pub color: Option<ScaleBias>,
}

/// How a frame meets the (simulated) real world: its XrEnvironmentBlendMode
/// (raw: 1 opaque, 2 additive, 3 alpha blend; 0 before the first frame) and
/// how its projection layer's alpha is read.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct FrameBlend {
    pub env: i32,
    pub layer: Blend,
    pub inverted: bool,
    /// The projection layer's XR_KHR_composition_layer_color_scale_bias.
    pub color: Option<ScaleBias>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl FrameBlend {
    pub const ADDITIVE: i32 = 2;
    pub const ALPHA_BLEND: i32 = 3;

    /// The window draws the real world behind the frame.
    pub fn passthrough(&self) -> bool {
        self.env == Self::ADDITIVE || self.env == Self::ALPHA_BLEND
    }
}

#[derive(Default)]
pub struct Shared {
    pub slot: Mutex<crate::gfx::Slot>,
    /// The user closed the headset window: the session should stop.
    pub close_requested: AtomicBool,
    /// The session is gone: the headset thread exits.
    pub stop: AtomicBool,
    pub app_name: Mutex<String>,
    /// The session's state ("FOCUSED"), for the headset window.
    pub session_state: Mutex<String>,
    /// Input from the headset window for the simulated user's thread.
    pub input: Mutex<crate::simthread::UserInput>,
    /// The interaction profile the app's actions were attached with ("" until then).
    pub profile: Mutex<String>,
    /// The app's suggested bindings for that profile: (binding path, action name).
    pub bound: Mutex<Vec<(String, String)>>,
    /// What the Input tab holds on each hand.
    pub tab_input: Mutex<[xrmimic_core::sim::ControllerInput; 2]>,
    /// The user put the controllers down and uses tracked hands.
    pub hands: AtomicBool,
    /// The app's depth images are read upside down (relative to its colour).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub depth_flip: AtomicBool,
    /// The window may turn depth_flip over when the pictures say so
    /// (crate::depthwatch); off when XRMIMIC_DEPTH_FLIP fixes it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub depth_flip_auto: AtomicBool,
    /// Haptic feedback the app sent each hand (xrApplyHapticFeedback).
    pub haptics: Mutex<[xrmimic_core::haptics::HapticState; 2]>,
    /// The app has attached its action sets.
    pub attached: AtomicBool,
    /// XR_EXT_dpad_binding: the dpads the app reads at its last sync, for the
    /// Input tab: (hand, "thumbstick" or "trackpad", up/down/left/right/center).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub dpad: Mutex<Vec<(usize, &'static str, [bool; 5])>>,
    /// Inputs the control API holds on each hand (crate::control).
    pub control_input: Mutex<[xrmimic_core::sim::ControllerInput; 2]>,
    /// The frame-stepped clock steps the simulated user per frame; its
    /// thread then leaves it alone (crate::headset).
    pub stepped: AtomicBool,
    /// When the last frame started (ns): the time on the frame-stepped clock.
    pub wake: AtomicI64,
    /// Frames held back or handed out by the control API (crate::headset).
    pub gate: Arc<crate::headset::FrameGate>,
    /// What the control API asked of the window: its views and interface.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub window_request: Mutex<WindowRequest>,
    /// What the window shows, as of its last frame (None: no window yet,
    /// or it is gone).
    pub window_state: Mutex<Option<WindowState>>,
    /// The scene's keyboard and mouse as the control API holds and moves
    /// them (crate::sceneinput), added to the window's.
    pub control_scene: Mutex<crate::sceneinput::Scene>,
    /// Each hand's haptics as they came, newest last, up to [`HAPTIC_LOG`]
    /// of them.
    pub haptic_log: Mutex<[std::collections::VecDeque<HapticEvent>; 2]>,
    /// The session's states, in the order it went through them.
    pub states: Mutex<Vec<String>>,
    /// The last frame's eyes and window picture, for captures while frames
    /// are held (None: not read back, or the window answers).
    pub last_pictures: Mutex<Option<(Picture, Picture)>>,
    /// Pictures the control API is waiting for: a frame's eyes (both side by
    /// side) and the window.
    pub eye_requests: Requests,
    pub window_requests: Requests,
    /// The headset window is up and answers the requests above (else the
    /// graphics backend reads back what it can itself).
    pub window_up: AtomicBool,
    /// The headset window was asked for and is still opening: until it is up
    /// (or has failed), pictures wait for it rather than being answered as
    /// if there were no window.
    pub window_coming: AtomicBool,
    /// The window has the newest frame's eyes open (else the graphics backend
    /// answers for them).
    pub window_sees: AtomicBool,
}

impl Shared {
    /// The haptics' time (ns): the start of the last frame on the
    /// frame-stepped clock, else the system clock's now.
    pub fn now(&self) -> i64 {
        if self.stepped.load(Ordering::Relaxed) {
            self.wake.load(Ordering::Relaxed)
        } else {
            crate::time::now_ns()
        }
    }

    /// Frames may be held (a script runs, or the control API paused them):
    /// captures then ask for a frame that has already ended.
    pub fn may_hold(&self) -> bool {
        crate::script::running() || self.gate.status().0
    }

    /// A frame begun at `started` ends now, or is the newest: the time up to
    /// which it answers the pictures asked for. While frames are held none
    /// comes after it, so it answers all of them.
    pub fn answers_until(&self, started: i64) -> i64 {
        let now = crate::time::now_ns();
        if self.gate.held() { now } else { started }
    }

    /// A frame begun at `started` has ended, its eyes and window picture read
    /// back (None: they were not). They are kept first and answer second,
    /// while a capture is queued first and looks for kept ones second
    /// (crate::headset): one that comes meanwhile finds one or the other.
    /// `eyes`, `window`: which requests the caller answers.
    pub fn frame_ended(&self, started: i64, pictures: Option<(Picture, Picture)>, eyes: bool, window: bool) {
        *self.last_pictures.lock().unwrap() = pictures.clone();
        let Some((colour, picture)) = pictures else { return };
        let until = self.answers_until(started);
        if eyes {
            self.eye_requests.answer(until, &colour);
        }
        if window {
            self.window_requests.answer(until, &picture);
        }
    }
}

/// How many haptic events [`Shared::haptic_log`] keeps per hand.
pub const HAPTIC_LOG: usize = 512;

/// One vibration or stop the app sent a hand.
#[derive(Clone, Copy, Debug)]
pub struct HapticEvent {
    /// 1 for the hand's first, one more for each after it.
    pub seq: u64,
    /// When it came ([`Shared::now`]).
    pub at: i64,
    /// None: a stop.
    pub vibration: Option<xrmimic_core::haptics::Vibration>,
}

/// What the control API asks of the headset window (None: leave as it is).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowRequest {
    pub depth: Option<bool>,
    pub centre: Option<bool>,
    pub reproject: Option<bool>,
    /// The lens mask.
    pub mask: Option<bool>,
    /// The inspector panel, its tab (crate::glass's TABS), the shortcuts sheet.
    pub panel: Option<bool>,
    pub tab: Option<usize>,
    pub help: Option<bool>,
}

/// What the headset window shows, for the control API's state.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct WindowState {
    /// False: no window (Linux without a display, XRMIMIC_WINDOW=off, or it
    /// failed). On Linux captures are the eyes then, and only the Depth view
    /// applies to them; on Windows they fail.
    pub window: bool,
    pub hidden: bool,
    /// The glass interface is up (not when the picture fills the window).
    pub interface: bool,
    pub depth: bool,
    pub centre: bool,
    pub reproject: bool,
    pub mask: bool,
    pub panel: bool,
    pub tab: String,
    pub help: bool,
    /// Where the app's picture is in the window: x, y, width, height (pixels).
    pub picture: [f32; 4],
    /// The blend mode the app submits, as the window's badge says it.
    pub blend: String,
    /// The window's own frames drawn so far (it draws while the app's wait).
    pub passes: u64,
    /// No Depth view either (xrmimic-server without a window: it sees only the eyes).
    pub no_depth: bool,
    /// Why there is no window, or why its frames fail (None: they do not).
    pub error: Option<String>,
}

/// A picture: rows top down, 4 bytes a pixel (B, G, R, A).
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// A picture, or why there is none.
pub type Picture = Result<Image, String>;

/// Why a frame of other layers only (or none) has no eyes to capture.
pub const NO_PROJECTION: &str = "the frame has no projection layer";

/// Pictures asked for, each with when (crate::time): only what began after
/// that may answer it, so nobody is shown an older frame as the newest.
#[derive(Default)]
pub struct Requests(Mutex<Vec<(i64, Sender<Picture>)>>);

impl Requests {
    pub fn ask(&self) -> Receiver<Picture> {
        let (tx, rx) = channel();
        let mut waiting = self.0.lock().unwrap();
        waiting.push((crate::time::now_ns(), tx));
        rx
    }

    /// A picture was asked for by `time`.
    pub fn any(&self, time: i64) -> bool {
        self.0.lock().unwrap().iter().any(|(asked, _)| *asked <= time)
    }

    /// Answer the requests made by `time`; later ones keep waiting.
    pub fn answer(&self, time: i64, picture: &Picture) {
        self.0.lock().unwrap().retain(|(asked, tx)| {
            let due = *asked <= time;
            if due {
                let _ = tx.send(picture.clone());
            }
            !due
        });
    }
}

impl crate::gfx::Slot {
    /// The newest frame (begun at `started`) shows nothing, because of `why`.
    pub fn blank(&mut self, started: i64, why: &str) {
        if why != NO_PROJECTION && self.no_picture.as_deref() != Some(why) {
            crate::xlog!("a frame is not shown: {why}");
        }
        self.started = started;
        self.no_picture = Some(why.to_string());
        self.latest_value = 0;
        self.views.clear();
        self.quads.clear();
        self.depth.clear();
        self.focus = None;
    }
}

/// `rect` (x, y, w, h) of an image `height` rows tall, in the image turned
/// upside down as a whole (`turned`).
pub fn turned_rect(rect: [i32; 4], height: i32, turned: bool) -> [i32; 4] {
    let [x, y, w, h] = rect;
    [x, if turned { height - y - h } else { y }, w, h]
}

/// How the texels of an image read back are laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Texels {
    Bgra8,
    Rgba8,
    /// 16-bit floats, linear: pictures show them as sRGB, as the window does.
    RgbaF16,
}

impl Texels {
    /// Bytes a texel.
    pub fn size(self) -> usize {
        if self == Texels::RgbaF16 { 8 } else { 4 }
    }

    /// Texels as a picture's pixels: B, G, R, 255.
    pub fn bgra(self, data: &[u8]) -> Vec<u8> {
        static SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| (0..=u16::MAX).map(half_to_srgb).collect());
        let half = |t: &[u8], i: usize| SRGB[u16::from_le_bytes([t[i], t[i + 1]]) as usize];
        data.chunks_exact(self.size())
            .flat_map(|t| match self {
                Texels::Bgra8 => [t[0], t[1], t[2], 255],
                Texels::Rgba8 => [t[2], t[1], t[0], 255],
                Texels::RgbaF16 => [half(t, 4), half(t, 2), half(t, 0), 255],
            })
            .collect()
    }
}

/// A linear half float as an 8-bit sRGB value (NaN and negatives: 0).
fn half_to_srgb(h: u16) -> u8 {
    let (exponent, mantissa) = ((h >> 10 & 31) as i32, (h & 1023) as f32 / 1024.0);
    let v = match exponent {
        _ if h >> 15 == 1 => 0.0,
        0 => mantissa * 2f32.powi(-14),
        31 => if mantissa == 0.0 { 1.0 } else { 0.0 },
        e => ((1.0 + mantissa) * 2f32.powi(e - 15)).min(1.0),
    };
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_does_not_poison_a_mutex() {
        let m = Mutex::new(1);
        let failed = std::thread::scope(|t| {
            t.spawn(|| {
                let mut held = m.lock().unwrap();
                *held = 2;
                panic!("while holding the lock");
            })
            .join()
        });
        assert!(failed.is_err());
        assert_eq!(*m.lock().unwrap(), 2);
    }

    #[test]
    fn a_picture_is_never_of_something_older_than_the_request() {
        let r = Requests::default();
        let before = crate::time::now_ns();
        std::thread::sleep(std::time::Duration::from_millis(1));
        let rx = r.ask();
        let image = |n: u32| Ok(Image { width: n, height: 1, bgra: Vec::new() });
        assert!(!r.any(before));
        r.answer(before, &image(1));
        assert!(rx.try_recv().is_err(), "a frame begun before the request does not answer it");
        let after = crate::time::now_ns();
        assert!(r.any(after));
        r.answer(after, &image(2));
        assert_eq!(rx.try_recv().unwrap(), image(2));
        assert!(!r.any(i64::MAX), "answered once");
    }

    /// Paused while a frame is under way, then a picture asked for: no other
    /// frame comes, so that one answers.
    #[test]
    fn the_last_frame_before_a_pause_answers() {
        let shared = Shared::default();
        let started = crate::time::now_ns();
        std::thread::sleep(std::time::Duration::from_millis(1));
        let _rx = shared.eye_requests.ask();
        assert!(!shared.eye_requests.any(shared.answers_until(started)), "frames run: a later one answers");
        shared.gate.set_paused(true);
        assert!(shared.eye_requests.any(shared.answers_until(started)));
        shared.gate.step(1);
        assert!(!shared.eye_requests.any(shared.answers_until(started)), "one more frame comes");
    }

    #[test]
    fn a_blank_frame_forgets_the_last_one() {
        let mut slot = crate::gfx::Slot { latest_value: 7, started: 1, generation: 3, ..Default::default() };
        slot.views.push((Pose::IDENTITY, xrmimic_core::math::Fov { left: -1.0, right: 1.0, up: 1.0, down: -1.0 }));
        slot.blank(2, NO_PROJECTION);
        assert_eq!((slot.latest_value, slot.started, slot.generation, slot.views.len()), (0, 2, 3, 0));
        assert_eq!(slot.no_picture.as_deref(), Some(NO_PROJECTION));
    }

    #[test]
    fn a_rectangle_turns_with_its_image() {
        assert_eq!(turned_rect([5, 0, 10, 40], 100, true), [5, 60, 10, 40]);
        assert_eq!(turned_rect([5, 0, 10, 40], 100, false), [5, 0, 10, 40]);
        assert_eq!(turned_rect([0, 0, 10, 100], 100, true), [0, 0, 10, 100], "the whole height stays");
    }

    #[test]
    fn texels_become_bgra() {
        assert_eq!(Texels::Rgba8.bgra(&[1, 2, 3, 4]), [3, 2, 1, 255]);
        assert_eq!(Texels::Bgra8.bgra(&[1, 2, 3, 4]), [1, 2, 3, 255]);
        // R 1.0, G 0.5, B 0.0 and R 65504 (over range), G -1.0, B 0.0031.
        let halves = |v: [u16; 4]| v.iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<_>>();
        assert_eq!(Texels::RgbaF16.bgra(&halves([0x3c00, 0x3800, 0, 0x3c00])), [0, 188, 255, 255]);
        assert_eq!(Texels::RgbaF16.bgra(&halves([0x7bff, 0xbc00, 0x1659, 0])), [5, 0, 255, 255]);
    }
}
