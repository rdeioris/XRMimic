//! State the runtime shares with the session's headset thread.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use xrmimic_core::math::Pose;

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
    /// Each hand's haptics as they came, newest last (None: a stop), up to
    /// [`HAPTIC_LOG`] of them.
    pub haptic_log: Mutex<[std::collections::VecDeque<Option<xrmimic_core::haptics::Vibration>>; 2]>,
    /// The session's states, in the order it went through them.
    pub states: Mutex<Vec<String>>,
    /// Linux without a window, while a script runs: the last frame's eyes
    /// and window picture, for captures while the script holds the frames.
    #[cfg_attr(windows, allow(dead_code))]
    pub last_pictures: Mutex<Option<(Image, Image)>>,
    /// Pictures the control API is waiting for: the next frame's eyes (both
    /// side by side) and the window.
    pub eye_requests: Mutex<Vec<std::sync::mpsc::Sender<Result<Image, String>>>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub window_requests: Mutex<Vec<std::sync::mpsc::Sender<Result<Image, String>>>>,
    /// Linux: the headset window is up and answers the requests above (else
    /// the graphics backend reads them back itself).
    #[cfg_attr(windows, allow(dead_code))]
    pub window_up: AtomicBool,
    /// The headset window was asked for and is still opening: until it is up
    /// (or has failed), pictures wait for it rather than being answered as
    /// if there were no window.
    #[cfg_attr(windows, allow(dead_code))]
    pub window_coming: AtomicBool,
}

/// How many haptic events [`Shared::haptic_log`] keeps per hand.
pub const HAPTIC_LOG: usize = 64;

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
    /// False: no window (Linux without a display); captures are the eyes,
    /// and only the Depth view applies to them.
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
}

/// A picture: rows top down, 4 bytes a pixel (B, G, R, A).
#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}
