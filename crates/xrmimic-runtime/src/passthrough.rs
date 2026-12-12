//! What the headset window shows behind a passthrough frame (ALPHA_BLEND or
//! ADDITIVE): a webcam's picture, head-locked, where it covers the eye, and a
//! simulated room around the play area everywhere else (the shader's `bps`).
//!
//! The camera opens only while frames ask for passthrough, and closes a
//! couple of seconds after they stop (back to OPAQUE, paused, or the session
//! gone). The picture fills each eye, as a headset's passthrough does
//! (cropped to keep its aspect); XRMIMIC_PASSTHROUGH_FOV_DEG gives the
//! camera's true horizontal field of view instead, for a geometric mapping
//! with the room around it. XRMIMIC_PASSTHROUGH_MIRROR=1 mirrors it.

use crate::camera::{self, Camera, Choice};
use crate::shared::FrameBlend;
use crate::xlog;
use std::time::{Duration, Instant};
use xrmimic_core::math::{Fov, Pose};

// The camera's picture on the D3D11 window's GPU (XRMIMIC_WINDOW=d3d11).
#[cfg(windows)]
mod d3d11;

/// How long passthrough must be off before the camera closes.
const LINGER: Duration = Duration::from_secs(2);

pub struct Passthrough {
    choice: Choice,
    camera: Option<Camera>,
    /// The camera did not open in this stretch of passthrough: not tried again until it ends.
    gave_up: bool,
    /// The last time a fresh frame asked for passthrough.
    wanted_at: Option<Instant>,
    frames_seen: u64,
    frames_at: Instant,
    seq: u64,
    /// The camera's newest picture, not yet on the GPU.
    pending: Option<camera::Frame>,
    /// The size of the camera's pictures, once one came.
    size: Option<(u32, u32)>,
    /// The picture on the D3D11 window's GPU.
    #[cfg(windows)]
    texture: Option<d3d11::CameraTexture>,
    label: String,
    /// Tangent of half the camera's horizontal field of view; None: fill each eye.
    tan_h: Option<f32>,
    mirror: bool,
    /// Half width, half depth and height of the room (m).
    room: [f32; 3],
}

impl Passthrough {
    pub fn new() -> Passthrough {
        let fov: Option<f32> = std::env::var("XRMIMIC_PASSTHROUGH_FOV_DEG")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|f: &f32| *f > 1.0 && *f < 179.0)
            .map(|f| (f.to_radians() * 0.5).tan());
        Passthrough {
            choice: camera::choice(),
            camera: None,
            gave_up: false,
            wanted_at: None,
            frames_seen: 0,
            frames_at: Instant::now(),
            seq: 0,
            pending: None,
            size: None,
            #[cfg(windows)]
            texture: None,
            label: String::new(),
            tan_h: fov,
            mirror: std::env::var("XRMIMIC_PASSTHROUGH_MIRROR").is_ok_and(|v| v.trim() == "1"),
            room: [2.0, 2.0, 2.6],
        }
    }

    /// What the frame is blended with ("Opaque", or where passthrough comes from).
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Once per window frame: open or close the camera and take its newest
    /// picture (the window takes it with `take_picture`, or `upload`). True:
    /// the label changed.
    pub fn tick(&mut self, blend: FrameBlend, frames: u64) -> bool {
        let now = Instant::now();
        if frames != self.frames_seen {
            self.frames_seen = frames;
            self.frames_at = now;
        }
        let live = blend.passthrough() && now - self.frames_at < LINGER;
        if live {
            if self.wanted_at.is_none() {
                xlog!("passthrough on ({}): the window draws the real world behind the frames", mode_name(blend));
            }
            self.wanted_at = Some(now);
            if self.camera.is_none() && !self.gave_up && self.choice != Choice::Off {
                xlog!("passthrough on: opening a camera ({:?})", self.choice);
                self.camera = Some(Camera::open(self.choice.clone()));
            }
        } else if self.wanted_at.is_none_or(|t| now - t > LINGER) {
            if let Some(c) = self.camera.take() {
                xlog!("passthrough off: closing the camera{}", c.name().map(|n| format!(" \"{n}\"")).unwrap_or_default());
            }
            self.forget();
            self.gave_up = false;
            self.wanted_at = None;
        }
        if self.camera.as_ref().is_some_and(|c| c.failed()) {
            self.camera = None;
            self.forget();
            self.gave_up = true;
        }
        if let Some(f) = self.camera.as_ref().and_then(|c| c.take_frame(&mut self.seq)) {
            self.size = Some((f.width, f.height));
            self.pending = Some(f);
        }
        let [w, d] = crate::devstore::current().play_area;
        let (w, d) = if w > 0.0 && d > 0.0 { (w, d) } else { (4.0, 4.0) };
        self.room = [w * 0.5, d * 0.5, 2.6];

        let text = if blend.passthrough() {
            let source = match (&self.camera, &self.size) {
                (Some(c), Some(_)) => c.name().unwrap_or_else(|| "camera".into()),
                _ => "simulated room".into(),
            };
            format!("Passthrough: {source} ({})", mode_name(blend))
        } else if blend.env != 0 {
            "Opaque".into()
        } else {
            String::new()
        };
        let changed = text != self.label;
        self.label = text;
        changed
    }

    fn forget(&mut self) {
        #[cfg(windows)]
        {
            self.texture = None;
        }
        self.size = None;
        self.pending = None;
    }

    /// The camera's newest picture, if it has not been taken: (width, height, BGRA).
    pub fn take_picture(&mut self) -> Option<camera::Frame> {
        self.pending.take()
    }

    /// The camera shows (a picture came and it is still open).
    pub fn camera_on(&self) -> bool {
        self.camera.is_some() && self.size.is_some()
    }

    /// The shader's Backdrop constants for one eye.
    pub fn constants(&self, eye: &Pose, fov: Fov, srgb: bool) -> [f32; 20] {
        let (q, p) = (eye.orientation, eye.position);
        let (on, tan_h, tan_v) = match (&self.camera, &self.size) {
            (Some(_), Some(size)) => {
                let (width, height) = *size;
                let aspect = height as f32 / width.max(1) as f32;
                // Fill: wide enough for the eye's widest side, both ways.
                let tan_h = self.tan_h.unwrap_or_else(|| {
                    let h = fov.left.tan().abs().max(fov.right.tan().abs());
                    let v = fov.up.tan().abs().max(fov.down.tan().abs());
                    h.max(v / aspect)
                });
                (1.0, tan_h, tan_h * aspect)
            }
            _ => (0.0, 1.0, 1.0),
        };
        [
            q.x,
            q.y,
            q.z,
            q.w,
            p.x,
            p.y,
            p.z,
            if srgb { 1.0 } else { 0.0 },
            fov.left.tan(),
            fov.right.tan(),
            fov.up.tan(),
            fov.down.tan(),
            self.room[0],
            self.room[1],
            self.room[2],
            0.0,
            on,
            tan_h,
            tan_v,
            if self.mirror { 1.0 } else { 0.0 },
        ]
    }
}

impl Drop for Passthrough {
    fn drop(&mut self) {
        if let Some(c) = self.camera.take() {
            xlog!("headset window closing: closing the camera{}", c.name().map(|n| format!(" \"{n}\"")).unwrap_or_default());
        }
    }
}

fn mode_name(blend: FrameBlend) -> &'static str {
    if blend.env == FrameBlend::ADDITIVE {
        "additive"
    } else {
        "alpha blend"
    }
}
