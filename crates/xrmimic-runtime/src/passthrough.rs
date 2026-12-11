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
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use xrmimic_core::math::{Fov, Pose};

/// How long passthrough must be off before the camera closes.
const LINGER: Duration = Duration::from_secs(2);

struct CameraTexture {
    width: u32,
    height: u32,
    tex: ID3D11Texture2D,
    unorm: ID3D11ShaderResourceView,
    srgb: ID3D11ShaderResourceView,
}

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
    texture: Option<CameraTexture>,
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
        self.texture = None;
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

    /// The D3D11 window: its newest picture on that GPU.
    pub unsafe fn upload(&mut self, device: &ID3D11Device) {
        let Some(f) = self.pending.take() else { return };
        let f = &f;
        if self.texture.as_ref().is_none_or(|t| t.width != f.width || t.height != f.height) {
            self.texture = make_texture(device, f.width, f.height);
        }
        let Some(t) = &self.texture else { return };
        let Ok(context) = device.GetImmediateContext() else { return };
        context.UpdateSubresource(&t.tex, 0, None, f.bgra.as_ptr() as *const _, f.width * 4, 0);
    }

    /// The camera picture for the shader, read as sRGB when the target is.
    pub fn srv(&self, srgb: bool) -> Option<ID3D11ShaderResourceView> {
        self.camera.as_ref()?;
        let t = self.texture.as_ref()?;
        Some(if srgb { t.srgb.clone() } else { t.unorm.clone() })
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

unsafe fn make_texture(device: &ID3D11Device, width: u32, height: u32) -> Option<CameraTexture> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    if let Err(e) = device.CreateTexture2D(&desc, None, Some(&mut tex)) {
        xlog!("camera texture {width}x{height} failed: {e:?}");
        return None;
    }
    let tex = tex?;
    let view = |format: DXGI_FORMAT| {
        let sd = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
        };
        let mut srv = None;
        device.CreateShaderResourceView(&tex, Some(&sd), Some(&mut srv)).ok().and(srv)
    };
    Some(CameraTexture {
        width,
        height,
        unorm: view(DXGI_FORMAT_B8G8R8A8_UNORM)?,
        srgb: view(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)?,
        tex,
    })
}
