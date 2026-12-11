//! The headset window's picture, drawn with compushady (D3D12 on Windows):
//! the app's eyes and layers read from the hub's shared textures, the views
//! the window offers (Centre, Reproject, Depth), the lens mask, the
//! boundary, passthrough's backdrops and the haptics bars, then the glass
//! interface over them (xrmimic_ui::gpu), into one canvas the size of the
//! window that its swapchain shows.
//!
//! App frames land in the hub (crate::gfx) as D3D11 textures shared by NT
//! handle. The canvas opens them on its own D3D12 device, on the hub's
//! adapter, and its queue waits on the hub's shared fence on the GPU before
//! the frame that reads them: the CPU never waits for the app.

use crate::gfx::{DepthSlot, Slot};
use crate::xlog;
use compushady::*;
use std::collections::HashMap;
use windows::core::Interface;
use windows::Win32::Foundation::{HANDLE, LUID};
use windows::Win32::Graphics::Direct3D12::*;
use xrmimic_core::math::{Fov, Pose, Vec3};

mod blobs {
    include!(concat!(env!("OUT_DIR"), "/shaders.rs"));
}

/// What the window shows: an 8-bit BGRA canvas, read and written as sRGB too.
const FORMAT: Format = Format::B8G8R8A8_UNORM;
const FORMAT_SRGB: Format = Format::B8G8R8A8_UNORM_SRGB;
/// The visibility mask's triangles' corners at most, as the shader takes them.
const MASK_VERTICES: usize = xrmimic_core::mask::SEGMENTS * 6;
/// Quad views: the width of the soft edge where a focus view blends into its
/// context view, as a fraction of the inset.
const FOCUS_EDGE: f32 = 0.06;
/// Constants a frame starts with room for (float4s; it grows).
const ROOM: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Vs {
    Full,
    Point,
    Quad,
    Grid,
    Mask,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Ps {
    Proj,
    Down,
    Fill,
    Quad,
    Depth,
    Centre,
    Focus,
    Grid,
    Pass,
    Back,
    Mask,
    Watch,
}

/// How a draw lands on what is there.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Blend {
    /// Replaces it.
    None,
    /// Premultiplied: ONE, INV_SRC_ALPHA.
    Over,
    /// Straight alpha: SRC_ALPHA, INV_SRC_ALPHA.
    Mix,
    /// ONE, ONE.
    Add,
}

impl Blend {
    fn state(self) -> Option<BlendState> {
        let c = |src, dst| BlendComponent { src, dst, op: BlendOp::Add };
        let (color, alpha) = match self {
            Blend::None => return None,
            Blend::Over => (c(BlendFactor::One, BlendFactor::OneMinusSrcAlpha), c(BlendFactor::One, BlendFactor::OneMinusSrcAlpha)),
            Blend::Mix => (c(BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha), c(BlendFactor::One, BlendFactor::OneMinusSrcAlpha)),
            Blend::Add => (c(BlendFactor::One, BlendFactor::One), c(BlendFactor::One, BlendFactor::One)),
        };
        Some(BlendState { color, alpha, write_mask: ColorWrites::ALL })
    }

    fn of(b: crate::shared::Blend) -> Blend {
        match b {
            crate::shared::Blend::Opaque => Blend::None,
            crate::shared::Blend::Premultiplied => Blend::Over,
            crate::shared::Blend::Straight => Blend::Mix,
        }
    }
}

fn shader(device: &Device, pair: [(&'static [u8], &'static str); 2]) -> Shader {
    let (dxil, spirv) = (pair[0], pair[1]);
    match device.shader_binary_type() {
        ShaderBinaryType::Dxil => Shader::from(ShaderBlob {
            binary_type: ShaderBinaryType::Dxil,
            code: dxil.0.to_vec(),
            entry_point: Some(dxil.1.into()),
            workgroup_size: [0; 3],
        }),
        _ => Shader::from(ShaderBlob { entry_point: Some(spirv.1.into()), ..ShaderBlob::spirv(spirv.0.to_vec()) }),
    }
}

macro_rules! blob {
    ($dxil:ident, $spv:ident) => {{
        #[cfg(windows)]
        let d = blobs::$dxil;
        #[cfg(not(windows))]
        let d: (&[u8], &str) = (&[], "");
        [d, blobs::$spv]
    }};
}

/// The device's pipelines, the constants a frame gives its draws, and what
/// fills a texture slot a draw does not use.
pub struct Gpu {
    pub device: Device,
    vs: HashMap<Vs, Shader>,
    ps: HashMap<Ps, Shader>,
    pipes: HashMap<(Vs, Ps, Blend, Format), Rasterizer>,
    sampler: Sampler,
    blank: Texture,
    blank_depth: Texture,
    /// This frame's constants (float4s) and the upload buffer they go in.
    consts: Vec<[f32; 4]>,
    consts_buf: Buffer,
    room: usize,
    /// The most a frame wanted (the buffer grows to it before the next).
    wanted: usize,
}

impl Gpu {
    fn new(device: &Device) -> Result<Gpu> {
        let vs = HashMap::from([
            (Vs::Full, shader(device, blob!(VS_DXIL, VS_SPV))),
            (Vs::Point, shader(device, blob!(VS_POINT_DXIL, VS_POINT_SPV))),
            (Vs::Quad, shader(device, blob!(QVS_DXIL, QVS_SPV))),
            (Vs::Grid, shader(device, blob!(GVS_DXIL, GVS_SPV))),
            (Vs::Mask, shader(device, blob!(MVS_DXIL, MVS_SPV))),
        ]);
        let ps = HashMap::from([
            (Ps::Proj, shader(device, blob!(PS_DXIL, PS_SPV))),
            (Ps::Down, shader(device, blob!(PS_DOWN_DXIL, PS_DOWN_SPV))),
            (Ps::Fill, shader(device, blob!(PS_FILL_DXIL, PS_FILL_SPV))),
            (Ps::Quad, shader(device, blob!(QPS_DXIL, QPS_SPV))),
            (Ps::Depth, shader(device, blob!(DPS_DXIL, DPS_SPV))),
            (Ps::Centre, shader(device, blob!(CPS_DXIL, CPS_SPV))),
            (Ps::Focus, shader(device, blob!(FPS_DXIL, FPS_SPV))),
            (Ps::Grid, shader(device, blob!(GPS_DXIL, GPS_SPV))),
            (Ps::Pass, shader(device, blob!(PPS_DXIL, PPS_SPV))),
            (Ps::Back, shader(device, blob!(BPS_DXIL, BPS_SPV))),
            (Ps::Mask, shader(device, blob!(MPS_DXIL, MPS_SPV))),
            (Ps::Watch, shader(device, blob!(PS_WATCH_DXIL, PS_WATCH_SPV))),
        ]);
        // Anisotropic: layers are often seen at a slant (a cylinder's sides,
        // an equirect band); trilinear between the layers' mips.
        let sampler = device.create_sampler(SamplerDesc {
            address_mode_u: AddressMode::Clamp,
            address_mode_v: AddressMode::Clamp,
            address_mode_w: AddressMode::Clamp,
            filter_min: Filter::Linear,
            filter_mag: Filter::Linear,
            filter_mip: Filter::Linear,
            anisotropy: 8,
            lod_max: 1000.0,
            ..Default::default()
        })?;
        let blank = device.create_texture(TextureDesc::d2(1, 1, Format::R8G8B8A8_UNORM))?;
        let blank_depth = device.create_texture(TextureDesc::d2(1, 1, Format::R32_FLOAT))?;
        let consts_buf = Self::consts_buffer(device, ROOM)?;
        Ok(Gpu { device: device.clone(), vs, ps, pipes: HashMap::new(), sampler, blank, blank_depth, consts: Vec::new(), consts_buf, room: ROOM, wanted: 0 })
    }

    fn consts_buffer(device: &Device, room: usize) -> Result<Buffer> {
        device.create_buffer(BufferDesc { size: (room * 16) as u64, stride: 16, heap_type: HeapType::Upload, ..Default::default() })
    }

    /// A new frame: its constants start empty (in a buffer with room for the last frame's).
    fn begin(&mut self) -> Result<()> {
        if self.wanted > self.room {
            self.room = self.wanted.next_power_of_two();
            self.consts_buf = Self::consts_buffer(&self.device, self.room)?;
        }
        self.consts.clear();
        Ok(())
    }

    /// The frame's constants go up (before it is submitted).
    fn finish(&mut self) -> Result<()> {
        self.wanted = self.wanted.max(self.consts.len());
        let n = self.consts.len().min(self.room);
        if n > 0 {
            let bytes = unsafe { std::slice::from_raw_parts(self.consts.as_ptr() as *const u8, n * 16) };
            self.consts_buf.upload(bytes, 0)?;
        }
        Ok(())
    }

    /// A draw's constants: where they start (float4s), or None if the frame has no room left.
    fn put(&mut self, v: &[f32]) -> Option<u32> {
        let base = self.consts.len();
        for c in v.chunks(4) {
            let mut f = [0f32; 4];
            f[..c.len()].copy_from_slice(c);
            self.consts.push(f);
        }
        (self.consts.len() <= self.room).then_some(base as u32)
    }

    fn pipe(&mut self, vs: Vs, ps: Ps, blend: Blend, format: Format) -> Result<&Rasterizer> {
        let key = (vs, ps, blend, format);
        if !self.pipes.contains_key(&key) {
            let blend = blend.state();
            let blends: Vec<BlendState> = blend.into_iter().collect();
            let r = self.device.create_rasterizer(
                &self.vs[&vs],
                &self.ps[&ps],
                RasterizerDesc {
                    rtv_formats: &[format],
                    srv: &[&self.consts_buf, &self.blank, &self.blank_depth, &self.blank_depth, &self.blank_depth, &self.blank],
                    samplers: &[&self.sampler],
                    push_size: 16,
                    blend: &blends,
                    cull: CullMode::None,
                    ..Default::default()
                },
            )?;
            self.pipes.insert(key, r);
        }
        Ok(&self.pipes[&key])
    }

    /// Draw `vertices` with constants `v`, reading `tex` (t1), `dep` (t2,
    /// t3, t4) and `cam` (t5), in the open render pass of `format`.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        list: &mut CommandList,
        (vs, ps, blend, format): (Vs, Ps, Blend, Format),
        v: &[f32],
        tex: Option<&Texture>,
        dep: [Option<&Texture>; 3],
        cam: Option<&Texture>,
        vertices: u32,
    ) -> Result<()> {
        let Some(base) = self.put(v) else { return Ok(()) };
        let (consts, blank, blank_depth) = (self.consts_buf.clone(), self.blank.clone(), self.blank_depth.clone());
        let r = self.pipe(vs, ps, blend, format)?;
        r.bind_srv(0, &consts)?;
        r.bind_srv(1, tex.unwrap_or(&blank))?;
        for (i, d) in dep.iter().enumerate() {
            r.bind_srv(2 + i as u32, d.unwrap_or(&blank_depth))?;
        }
        r.bind_srv(5, cam.unwrap_or(&blank))?;
        let push = [base, 0, 0, 0];
        let bytes = unsafe { std::slice::from_raw_parts(push.as_ptr() as *const u8, 16) };
        list.draw(r, vertices, 1, 0, 0, bytes)
    }
}

/// A ring of the hub's textures, opened here.
struct Ring {
    generation: u64,
    /// As shaders read them (depth: the depth plane).
    texs: Vec<Texture>,
}

/// A layer's picture with a full mip chain, so layers seen small or at a
/// slant are filtered instead of aliasing: the newest ring texture is copied
/// into mip 0 and the rest drawn from it, once per new frame.
struct Mipped {
    generation: u64,
    tex: Texture,
    /// Each level as a target.
    levels: Vec<Texture>,
    /// The ring index last copied in (a new frame always moves it on).
    filled: Option<usize>,
}

/// The eyes' ring and the fence the hub signals when a slot is written.
struct Eyes {
    generation: u64,
    texs: Vec<Texture>,
    fence: ID3D12Fence,
    aspect: f32,
    /// The eyes are sRGB (or linear half floats): what is drawn from them
    /// goes through sRGB views.
    srgb_out: bool,
}

/// An off-screen picture of both eyes side by side, with their layers, at
/// eye resolution (the Centre and Reproject views read it).
struct Comp {
    size: (u32, u32),
    srgb: bool,
    tex: Texture,
    /// Read and drawn through: sRGB when the eyes are.
    view: Texture,
}

/// The window's picture and the views of it.
struct Target {
    size: (u32, u32),
    tex: Texture,
    srgb: Texture,
}

/// The check of which way up the app's depth is (crate::depthwatch).
struct Watch {
    logic: crate::depthwatch::Watch,
    target: Texture,
    readback: Buffer,
    /// A grid was drawn into the readback buffer this frame.
    pending: bool,
}

/// Where the picture goes in the window, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Stage {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// What the frame shows, gathered by the window.
pub struct Scene<'a> {
    pub stage: Stage,
    pub shown: crate::glass::Views,
    pub slot: &'a Slot,
    /// The play area (width, depth) and the head, for the boundary.
    pub play_area: [f32; 2],
    pub head: Vec3,
    /// The eyes where they are now (Reproject).
    pub now: [Pose; 2],
    /// Haptics: how strongly each hand vibrates (0: no bar).
    pub amps: [f32; 2],
    pub passthrough: &'a crate::passthrough::Passthrough,
    /// The camera's newest picture, to go on the GPU.
    pub picture: Option<crate::camera::Frame>,
    /// The app's depth may be upside down: check it.
    pub depth_check: bool,
}

pub struct Canvas {
    pub gpu: Gpu,
    d12: ID3D12Device,
    queue: ID3D12CommandQueue,
    queue_lock: NativeLock,
    display: raw_window_handle::RawDisplayHandle,
    window: raw_window_handle::RawWindowHandle,
    swapchain: Option<(Swapchain, (u32, u32))>,
    /// The window's own DXGI swapchain on the queue, its buffers adopted: the
    /// copy into one goes in the frame's own submission (compushady's present
    /// makes a submission of its own). XRMIMIC_CS_PRESENT=compushady: theirs.
    own: Option<Own>,
    hwnd: windows::Win32::Foundation::HWND,
    target: Option<Target>,
    comp: Option<Comp>,
    eyes: Option<Eyes>,
    depth: Vec<Option<Ring>>,
    quads: Vec<Option<Ring>>,
    mipped: Vec<Option<Mipped>>,
    focus: Option<Ring>,
    camera: Option<(Texture, Buffer)>,
    watch: Option<Watch>,
    /// The fence value to wait for before the frame's submission.
    wait: Option<u64>,
    /// Generations of the hub's textures that did not open (not tried again).
    tried: std::collections::HashSet<u64>,
    /// XRMIMIC_WINDOW_TIMING=1: the GPU time of the frame's parts, logged.
    timing: Option<Timing>,
}

/// The GPU time of the window's frames: marks 0 (start) to MARKS - 1 (end),
/// averaged and logged every few seconds.
struct Timing {
    queries: compushady::TimestampQueries,
    buffer: Buffer,
    period_ns: f64,
    sums: [f64; MARKS - 1],
    frames: u32,
}

/// The marks: start, interface under, picture, interface over (the end).
pub const MARKS: usize = 4;

/// The compushady D3D12 device on the adapter of `luid`.
pub fn device_on(luid: LUID) -> Result<Device> {
    // compushady's discover makes a device on every adapter (most of a second,
    // and the app's frames stall meanwhile): make the one wanted here and
    // hand it over.
    let fail = |what: &'static str| move |e: windows::core::Error| Error::Backend(format!("{what}: {e}"));
    unsafe {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::*;
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(fail("DXGI factory"))?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).map_err(fail("the app's adapter"))?;
        let mut d12: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut d12).map_err(fail("D3D12 device"))?;
        let d12 = d12.ok_or_else(|| Error::Backend("no D3D12 device".into()))?;
        let queue = |t: D3D12_COMMAND_LIST_TYPE| -> Result<ID3D12CommandQueue> {
            d12.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: t, ..Default::default() }).map_err(fail("D3D12 queue"))
        };
        let queues = [queue(D3D12_COMMAND_LIST_TYPE_DIRECT)?, queue(D3D12_COMMAND_LIST_TYPE_COMPUTE)?, queue(D3D12_COMMAND_LIST_TYPE_COPY)?];
        let mut handles = [0u64; 8];
        handles[0] = d12.as_raw() as u64;
        for (i, q) in queues.iter().enumerate() {
            handles[i + 1] = q.as_raw() as u64;
        }
        let native = NativeDevice {
            version: NATIVE_VERSION,
            backend: NATIVE_BACKEND_D3D12,
            handles,
            features: 0,
            queue_lock: NativeLock { ctx: &QUEUE_LOCK as *const QueueLock as *const std::ffi::c_void, lock: Some(queue_lock), unlock: Some(queue_unlock) },
        };
        // The adopted device holds references of its own to the device and queues.
        Device::adopt_native(&native)
    }
}

/// A DXGI flip swapchain on the window's queue, its buffers adopted.
struct Own {
    /// The adopted buffers go first: they borrow the resources.
    buffers: Vec<(Texture, ID3D12Resource)>,
    chain: windows::Win32::Graphics::Dxgi::IDXGISwapChain3,
}

impl Own {
    unsafe fn new(device: &Device, queue: &ID3D12CommandQueue, hwnd: windows::Win32::Foundation::HWND, size: (u32, u32)) -> Result<Own> {
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::*;
        let fail = |what: &'static str| move |e: windows::core::Error| Error::Backend(format!("{what}: {e}"));
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(fail("DXGI factory"))?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
            Stereo: false.into(),
        };
        let chain: IDXGISwapChain1 = factory.CreateSwapChainForHwnd(queue, hwnd, &desc, None, None).map_err(fail("the window's swapchain"))?;
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        let chain: IDXGISwapChain3 = chain.cast().map_err(fail("IDXGISwapChain3"))?;
        let mut buffers = Vec::new();
        for i in 0..2 {
            let r: ID3D12Resource = chain.GetBuffer(i).map_err(fail("a swapchain buffer"))?;
            let native = NativeResource { version: NATIVE_VERSION, handles: [r.as_raw() as u64, 0], state: NATIVE_STATE_COMMON, ..Default::default() };
            let t = device.adopt_texture(&native, TextureDesc::d2(size.0, size.1, FORMAT))?;
            buffers.push((t, r));
        }
        Ok(Own { buffers, chain })
    }
}

/// The window's queues' lock (compushady's adopted devices take one).
struct QueueLock {
    held: std::sync::Mutex<bool>,
    free: std::sync::Condvar,
}

static QUEUE_LOCK: QueueLock = QueueLock { held: std::sync::Mutex::new(false), free: std::sync::Condvar::new() };

unsafe extern "C" fn queue_lock(ctx: *const std::ffi::c_void) {
    let l = &*(ctx as *const QueueLock);
    let mut held = l.held.lock().unwrap_or_else(|e| e.into_inner());
    while *held {
        held = l.free.wait(held).unwrap_or_else(|e| e.into_inner());
    }
    *held = true;
}

unsafe extern "C" fn queue_unlock(ctx: *const std::ffi::c_void) {
    let l = &*(ctx as *const QueueLock);
    *l.held.lock().unwrap_or_else(|e| e.into_inner()) = false;
    l.free.notify_one();
}

/// The compushady format of a DXGI one (compushady's are DXGI's numbers).
fn format_of(dxgi: i32) -> Format {
    Format(dxgi as u32)
}

/// A shared texture of the hub, opened here as `format` (its size, format
/// and memory from the texture, when `size` is None).
/// `typeless`: the texture may be its format's typeless one (R32_TYPELESS).
unsafe fn import(device: &Device, d12: &ID3D12Device, handle: usize, format: Option<Format>, typeless: bool) -> Result<Texture> {
    let mut r: Option<ID3D12Resource> = None;
    d12.OpenSharedHandle(HANDLE(handle as _), &mut r).map_err(|e| Error::Value(format!("opening the shared handle: {e}")))?;
    let r = r.ok_or_else(|| Error::Value("no resource".into()))?;
    let d = r.GetDesc();
    let (w, h) = (d.Width as u32, d.Height);
    let format = format.unwrap_or(format_of(d.Format.0));
    let bytes = d12.GetResourceAllocationInfo(0, &[d]).SizeInBytes;
    // The handle stays the hub's: D3D12 opens it without taking it over.
    let shared = SharedMemory {
        version: SHARED_VERSION,
        handle_type: SHARED_HANDLE_D3D12_RESOURCE,
        handle: handle as u64,
        size: bytes,
        offset: 0,
        dedicated: 1,
        memory_type: u32::MAX,
        dimension: 2,
        width: w,
        height: h,
        depth: 1,
        slices: 1,
        mips: 1,
        ..Default::default()
    };
    let typeless = typeless && d.Format.0 != format.0 as i32;
    device.import_texture(&shared, TextureDesc::d2(w, h, format).with_mutable_format(typeless))
}

/// How a depth ring is opened: R32_FLOAT, over R32_TYPELESS (a D32_FLOAT
/// copy) or an R32_FLOAT ring the hub drew (D16 and D24 depth, MSAA, turned).
fn depth_format(srv_format: i32) -> Option<Format> {
    (srv_format == 41).then_some(Format::R32_FLOAT)
}

/// Half of `vp` (one eye's), `e` = 0 left, 1 right.
fn half(vp: Viewport, e: usize) -> Viewport {
    Viewport { x: vp.x + e as f32 * vp.width * 0.5, width: vp.width * 0.5, ..vp }
}

fn tans(f: Fov) -> [f32; 4] {
    [f.left.tan(), f.right.tan(), f.up.tan(), f.down.tan()]
}

impl Canvas {
    /// # Safety
    /// `hwnd` must stay valid as long as the canvas.
    pub unsafe fn new(device: &Device, hwnd: isize) -> Result<Canvas> {
        use raw_window_handle::*;
        let native = device.export_native()?;
        let raw = native.handles[0] as *mut std::ffi::c_void;
        let d12 = ID3D12Device::from_raw_borrowed(&raw).ok_or_else(|| Error::Value("no D3D12 device".into()))?.clone();
        let rawq = native.handles[1] as *mut std::ffi::c_void;
        let queue = ID3D12CommandQueue::from_raw_borrowed(&rawq).ok_or_else(|| Error::Value("no D3D12 queue".into()))?.clone();
        let h = std::num::NonZeroIsize::new(hwnd).ok_or_else(|| Error::Value("no window".into()))?;
        Ok(Canvas {
            gpu: Gpu::new(device)?,
            d12,
            queue,
            queue_lock: native.queue_lock,
            display: RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
            window: RawWindowHandle::Win32(Win32WindowHandle::new(h)),
            swapchain: None,
            own: None,
            hwnd: windows::Win32::Foundation::HWND(hwnd as _),
            target: None,
            comp: None,
            eyes: None,
            depth: Vec::new(),
            quads: Vec::new(),
            mipped: Vec::new(),
            focus: None,
            camera: None,
            watch: None,
            wait: None,
            tried: Default::default(),
            timing: std::env::var_os("XRMIMIC_WINDOW_TIMING").filter(|v| v != "0").and_then(|_| {
                let made = (|| -> Result<Timing> {
                    let device = &device;
                    Ok(Timing {
                        queries: device.create_timestamps(MARKS as u32)?,
                        buffer: device.create_buffer(BufferDesc { size: 8 * MARKS as u64, heap_type: HeapType::Readback, ..Default::default() })?,
                        period_ns: device.timestamp_period_ns(),
                        sums: [0.0; MARKS - 1],
                        frames: 0,
                    })
                })();
                made.map_err(|e| xlog!("window timing: {e}")).ok()
            }),
        })
    }

    /// The eyes opened, and how wide both are against their height.
    pub fn eyes_aspect(&self) -> Option<f32> {
        self.eyes.as_ref().map(|e| e.aspect)
    }

    /// Before a frame: the canvas `size` pixels big (the swapchain follows).
    /// True: it was made again (the interface lets go of the old one).
    pub fn ensure(&mut self, size: (u32, u32)) -> Result<bool> {
        let size = (size.0.max(1), size.1.max(1));
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return Ok(false);
        }
        self.swapchain = None;
        self.own = None;
        let tex = self.gpu.device.create_texture(TextureDesc::d2(size.0, size.1, FORMAT).with_mutable_format(true))?;
        let srgb = tex.view(&ViewDesc::new().with_format(FORMAT_SRGB))?;
        self.target = Some(Target { size, tex, srgb });
        if std::env::var("XRMIMIC_CS_PRESENT").is_ok_and(|v| v == "compushady") {
            let desc = SwapchainDesc { format: FORMAT, num_buffers: 2, width: size.0, height: size.1, ..Default::default() };
            let s = unsafe { self.gpu.device.create_swapchain(self.display, self.window, desc)? };
            self.swapchain = Some((s, size));
        } else {
            self.own = Some(unsafe { Own::new(&self.gpu.device, &self.queue, self.hwnd, size)? });
        }
        Ok(true)
    }

    /// Open what the hub made since the last frame: the eyes' ring and its
    /// fence, depth buffers, layers, focus views.
    pub unsafe fn open(&mut self, slot: &Slot) {
        let device = self.gpu.device.clone();
        if slot.generation != 0 && self.eyes.as_ref().map(|o| o.generation) != Some(slot.generation) && !self.tried.contains(&slot.generation) {
            let open = || -> Result<Eyes> {
                let mut texs = Vec::new();
                for h in &slot.handles {
                    texs.push(import(&device, &self.d12, *h, Some(format_of(slot.format)), false)?);
                }
                let mut fence: Option<ID3D12Fence> = None;
                self.d12.OpenSharedHandle(HANDLE(slot.fence as _), &mut fence).map_err(|e| Error::Value(format!("opening the fence: {e}")))?;
                let srgb_out = matches!(slot.format, 29 | 91 | 10);
                Ok(Eyes {
                    generation: slot.generation,
                    texs,
                    fence: fence.ok_or_else(|| Error::Value("no fence".into()))?,
                    aspect: (slot.eye_w * 2) as f32 / slot.eye_h.max(1) as f32,
                    srgb_out,
                })
            };
            match open() {
                Ok(e) => {
                    self.eyes = Some(e);
                    xlog!("window opened frame texture generation {}", slot.generation);
                }
                Err(e) => {
                    self.eyes = None;
                    self.tried.insert(slot.generation);
                    xlog!("opening the frame textures failed: {e}");
                }
            }
        }
        let d12 = self.d12.clone();
        let tried = &mut self.tried;
        let ring = |tried: &mut std::collections::HashSet<u64>, handles: &[usize], generation: u64, format: Option<Format>, plane: bool, what: &str| {
            open_ring(&device, &d12, tried, handles, generation, format, plane, what)
        };
        self.depth.resize_with(slot.depth.len(), || None);
        for (i, d) in slot.depth.iter().enumerate() {
            if self.depth[i].as_ref().map(|o| o.generation) == Some(d.generation) {
                continue;
            }
            let Some(format) = depth_format(d.srv_format) else {
                if tried.insert(d.generation) {
                    xlog!("depth buffer {i}: the window cannot read format {}", d.srv_format);
                }
                continue;
            };
            self.depth[i] = ring(tried, &d.handles, d.generation, Some(format), true, &format!("depth buffer {i}")).map(|texs| Ring { generation: d.generation, texs });
        }
        if let Some(f) = &slot.focus {
            if self.focus.as_ref().map(|o| o.generation) != Some(f.generation) {
                self.focus = ring(tried, &f.handles, f.generation, None, false, "the focus views").map(|texs| Ring { generation: f.generation, texs });
            }
        }
        self.quads.resize_with(slot.quads.len(), || None);
        self.mipped.resize_with(slot.quads.len(), || None);
        for (i, q) in slot.quads.iter().enumerate() {
            if self.quads[i].as_ref().map(|o| o.generation) == Some(q.generation) {
                continue;
            }
            self.quads[i] = ring(tried, &q.handles, q.generation, None, false, &format!("quad layer {i}")).map(|texs| Ring { generation: q.generation, texs });
            // Cube maps keep mip 0: their faces sit side by side, and smaller
            // mips would bleed one face into the next.
            let cube = matches!(q.meta.shape, crate::shared::Shape::Cube);
            self.mipped[i] = match (&self.quads[i], cube) {
                (Some(r), false) => make_mipped(&device, &r.texs[0], q.generation),
                _ => None,
            };
        }
    }

    /// Record the frame up to the interface: the window's ground is drawn
    /// already (by the interface, or `clear`).
    pub fn begin(&mut self) -> Result<CommandList> {
        self.gpu.begin()?;
        let mut list = self.gpu.device.create_command_list()?;
        self.mark(&mut list, 0)?;
        Ok(list)
    }

    /// XRMIMIC_WINDOW_TIMING: the frame has got to mark `i`.
    pub fn mark(&self, list: &mut CommandList, i: u32) -> Result<()> {
        match &self.timing {
            Some(t) => list.write_timestamp(&t.queries, i),
            None => Ok(()),
        }
    }

    /// The window's own ground, when there is no interface.
    pub fn clear(&mut self, list: &mut CommandList, color: [f32; 4]) -> Result<()> {
        let Some(t) = &self.target else { return Ok(()) };
        list.begin_render(&RenderPassDesc { color: &[ColorTarget { view: &t.tex, load: Load::Clear(color), store: true }], depth: None })?;
        list.end_render()
    }

    /// The canvas, as the interface draws on it.
    pub fn target(&self) -> Option<&Texture> {
        self.target.as_ref().map(|t| &t.tex)
    }

    /// The eyes, their layers and what the window adds to them.
    pub fn compose(&mut self, list: &mut CommandList, mut s: Scene) -> Result<()> {
        self.wait = None;
        let slot = s.slot;
        let (Some(eyes), Some(target)) = (&self.eyes, &self.target) else { return Ok(()) };
        if slot.latest_value == 0 {
            return Ok(());
        }
        let stage = s.stage;
        let (cw, ch) = (stage.w, stage.h);
        let (mut vw, mut vh) = (cw, cw / eyes.aspect);
        if vh > ch {
            vh = ch;
            vw = ch * eyes.aspect;
        }
        if vw < 1.0 || vh < 1.0 {
            return Ok(());
        }
        let screen_vp = Viewport { x: stage.x + (cw - vw) * 0.5, y: stage.y + (ch - vh) * 0.5, width: vw, height: vh, min_depth: 0.0, max_depth: 1.0 };
        let views = &slot.views;
        let latest = slot.latest;
        let srgb = eyes.srgb_out;
        // The GPU waits for the app's copy into this slot; the CPU and the app carry on.
        self.wait = Some(slot.latest_value);
        let colour = eyes.texs[latest % eyes.texs.len()].clone();
        let (eye_w, eye_h) = (slot.eye_w, slot.eye_h);

        // Centre view: everything below is drawn off-screen at eye
        // resolution, then one camera between the eyes reads it.
        let centre_on = s.shown.centre && views.len() == 2;
        let reproject_on = !centre_on && s.shown.reproject && views.len() == 2;
        // Both draw the eyes off-screen first, then read them back.
        let centre = centre_on || reproject_on;
        if centre && self.comp.as_ref().map(|c| (c.size, c.srgb)) != Some(((eye_w * 2, eye_h), srgb)) {
            let make = || -> Result<Comp> {
                let tex = self.gpu.device.create_texture(TextureDesc::d2(eye_w * 2, eye_h, FORMAT).with_mutable_format(true))?;
                let view = if srgb { tex.view(&ViewDesc::new().with_format(FORMAT_SRGB))? } else { tex.clone() };
                Ok(Comp { size: (eye_w * 2, eye_h), srgb, tex, view })
            };
            self.comp = match make() {
                Ok(c) => Some(c),
                Err(e) => {
                    xlog!("centre view texture failed: {e}");
                    None
                }
            };
        }
        let centre = centre && self.comp.is_some();
        let out_fmt = if srgb { FORMAT_SRGB } else { FORMAT };
        let screen_draw = if srgb { target.srgb.clone() } else { target.tex.clone() };
        let screen_plain = target.tex.clone();
        let (draw, plain, vp) = match (&self.comp, centre) {
            (Some(c), true) => (
                c.view.clone(),
                c.tex.clone(),
                Viewport { x: 0.0, y: 0.0, width: (eye_w * 2) as f32, height: eye_h as f32, min_depth: 0.0, max_depth: 1.0 },
            ),
            _ => (screen_draw.clone(), screen_plain.clone(), screen_vp),
        };
        let eye_depths: Vec<Option<(Texture, &DepthSlot)>> = (0..2)
            .map(|e| {
                slot.depth.iter().enumerate().find_map(|(i, d)| {
                    let r = self.depth.get(i)?.as_ref()?;
                    (d.eye == e && r.generation == d.generation).then(|| (r.texs[latest % r.texs.len()].clone(), d))
                })
            })
            .collect();
        let eye_depth = |e: usize| eye_depths.get(e).cloned().flatten();

        // Which way up the app's depth is: a small grid, read back after the frame.
        if s.depth_check {
            if let (Some((d0, s0)), Some((d1, s1))) = (eye_depth(0), eye_depth(1)) {
                let watch = match &mut self.watch {
                    Some(w) => Some(w),
                    None => {
                        let g = crate::depthwatch::GRID;
                        let made = self.gpu.device.create_texture(TextureDesc::d2(g * 2, g, Format::R32G32_FLOAT)).and_then(|target| {
                            let readback = self.gpu.device.create_buffer(BufferDesc { size: target.size(), heap_type: HeapType::Readback, ..Default::default() })?;
                            Ok(Watch { logic: Default::default(), target, readback, pending: false })
                        });
                        match made {
                            Ok(w) => self.watch = Some(w),
                            Err(e) => xlog!("depth check unavailable: {e}"),
                        }
                        self.watch.as_mut()
                    }
                };
                if let Some(w) = watch {
                    if w.logic.due() {
                        let v = crate::depthwatch::Watch::constants([s0, s1]);
                        list.begin_render(&RenderPassDesc { color: &[ColorTarget { view: &w.target, load: Load::DontCare, store: true }], depth: None })?;
                        self.gpu.draw(list, (Vs::Point, Ps::Watch, Blend::None, Format::R32G32_FLOAT), &v, Some(&colour), [Some(&d0), Some(&d1), None], None, 3)?;
                        list.end_render()?;
                        list.copy(&w.target, &w.readback, &CopyRegion::default())?;
                        w.pending = true;
                    }
                }
            }
        }

        // Layers' mip chains, from their newest pictures.
        if views.len() == 2 && !slot.quads.is_empty() {
            for (i, m) in self.mipped.iter_mut().enumerate() {
                let (Some(m), Some(r)) = (m, self.quads.get(i).and_then(|r| r.as_ref())) else { continue };
                let k = latest % r.texs.len();
                if m.generation != r.generation || m.filled == Some(k) {
                    continue;
                }
                let info = m.tex.info().texture.unwrap();
                list.copy(&r.texs[k], &m.tex, &CopyRegion { width: info.width, height: info.height, depth: 1, ..Default::default() })?;
                for l in 1..m.levels.len() {
                    list.begin_render(&RenderPassDesc { color: &[ColorTarget { view: &m.levels[l], load: Load::DontCare, store: true }], depth: None })?;
                    let above = m.levels[l - 1].clone();
                    self.gpu.draw(list, (Vs::Full, Ps::Down, Blend::None, info.format), &[], Some(&above), [None; 3], None, 3)?;
                    list.end_render()?;
                }
                m.filled = Some(k);
            }
        }

        let blend = slot.blend;
        // The projection layer's constants: how its alpha is read
        // (passthrough) and its colour scale and bias.
        let mut proj = [0f32; 12];
        let layer = match blend.layer {
            crate::shared::Blend::Opaque => 0.0,
            crate::shared::Blend::Premultiplied => 1.0,
            crate::shared::Blend::Straight => 2.0,
        };
        proj[..2].copy_from_slice(&[layer, if blend.inverted { 1.0 } else { 0.0 }]);
        proj[4..].copy_from_slice(&crate::shared::ScaleBias::values(blend.color));
        fn pass(view: &Texture) -> [ColorTarget<'_>; 1] {
            [ColorTarget { view, load: Load::Load, store: true }]
        }

        // Passthrough (normal view only): the real world first, each eye
        // from its pose, then the projection layer over it.
        let backdrop = blend.passthrough() && !centre && views.len() == 2;
        if backdrop {
            if let Some(f) = s.picture.take() {
                self.upload_camera(list, f)?;
            }
            let cam = s.passthrough.camera_on().then(|| self.camera.as_ref().map(|c| c.0.clone())).flatten();
            list.begin_render(&RenderPassDesc { color: &pass(&plain), depth: None })?;
            for (e, (eye, fov)) in views.iter().enumerate() {
                list.set_viewport(half(vp, e))?;
                let v = s.passthrough.constants(eye, *fov, false);
                self.gpu.draw(list, (Vs::Full, Ps::Back, Blend::None, FORMAT), &v, None, [None; 3], cam.as_ref(), 3)?;
            }
            list.end_render()?;
        }
        list.begin_render(&RenderPassDesc { color: &pass(&draw), depth: None })?;
        list.set_viewport(vp)?;
        if backdrop {
            let b = if blend.env == crate::shared::FrameBlend::ADDITIVE { Blend::Add } else { Blend::Over };
            self.gpu.draw(list, (Vs::Full, Ps::Pass, b, out_fmt), &proj, Some(&colour), [None; 3], None, 3)?;
        } else {
            self.gpu.draw(list, (Vs::Full, Ps::Proj, Blend::None, out_fmt), &proj, Some(&colour), [None; 3], None, 3)?;
        }
        // Quad views: each eye's focus view over its context view (view 2
        // over 0, 3 over 1), where it was rendered, its edge blended softly
        // into the context view.
        if let (Some(f), Some(of)) = (&slot.focus, &self.focus) {
            if views.len() == 2 && f.views.len() == 2 && of.generation == f.generation {
                let ftex = of.texs[latest % of.texs.len()].clone();
                for e in 0..2 {
                    list.set_viewport(half(vp, e))?;
                    let ((cp, cf), (fp, ff)) = (views[e], f.views[e]);
                    let q = fp.orientation.conjugate() * cp.orientation;
                    let mut v = [0f32; 24];
                    v[..4].copy_from_slice(&tans(cf));
                    v[4..8].copy_from_slice(&tans(ff));
                    v[8..12].copy_from_slice(&[q.x, q.y, q.z, q.w]);
                    v[12..14].copy_from_slice(&[e as f32, FOCUS_EDGE]);
                    v[16..].copy_from_slice(&proj[4..]);
                    self.gpu.draw(list, (Vs::Full, Ps::Focus, Blend::Mix, out_fmt), &v, Some(&ftex), [None; 3], None, 3)?;
                }
                list.set_viewport(vp)?;
            }
        }
        // Quad layers, in order, over each eye, from that eye's pose.
        if views.len() == 2 && !slot.quads.is_empty() {
            for (e, (eye, fov)) in views.iter().enumerate() {
                let hv = half(vp, e);
                list.set_viewport(hv)?;
                for (i, q) in slot.quads.iter().enumerate() {
                    let visible = if e == 0 { q.meta.left } else { q.meta.right };
                    let Some(oq) = self.quads.get(i).and_then(|o| o.as_ref()) else { continue };
                    if !visible || oq.generation != q.generation {
                        continue;
                    }
                    use crate::shared::Shape;
                    let mut pose = q.meta.pose;
                    let mut uvt = [1.0f32, 1.0, 0.0, 0.0];
                    let (size, shape, vertices) = match q.meta.shape {
                        Shape::Quad { width, height } => ((width, height), [0.0; 8], 6),
                        Shape::Cylinder { radius, central_angle, height } => ((1.0, 1.0), [1.0, radius, central_angle, height, 0.0, 0.0, 0.0, 0.0], 6 * 64),
                        Shape::Equirect { radius, h_angle, upper, lower, infinite, uv } => {
                            if infinite {
                                pose.position = eye.position;
                            }
                            uvt = uv;
                            ((1.0, 1.0), [2.0, radius, h_angle, upper, lower, 0.0, 0.0, 0.0], 6 * 64 * 32)
                        }
                        Shape::Cube => {
                            pose.position = eye.position;
                            let half = xrmimic_core::math::FAR_SPHERE_RADIUS;
                            ((1.0, 1.0), [3.0, half, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 36)
                        }
                    };
                    let m = xrmimic_core::math::quad_clip_matrix(eye, *fov, &pose, size);
                    let mut v = [0f32; 52];
                    v[..16].copy_from_slice(&m);
                    let mut shape = shape;
                    shape[7] = if q.meta.inverted { 1.0 } else { 0.0 };
                    v[16..24].copy_from_slice(&shape);
                    v[24..28].copy_from_slice(&uvt);
                    v[28..36].copy_from_slice(&crate::shared::ScaleBias::values(q.meta.color));
                    // Depth-tested layers: against this eye's depth, if it sent one.
                    let tested = q.meta.depth_test.and_then(|op| eye_depth(e).map(|(t, d)| (op, t, d)));
                    if let Some((op, _, d)) = &tested {
                        let r = d.rect;
                        v[36..52].copy_from_slice(&[
                            1.0,
                            *op as f32,
                            0.0,
                            0.0,
                            r[0] as f32,
                            r[1] as f32,
                            r[2] as f32,
                            r[3] as f32,
                            d.info.min,
                            d.info.max,
                            d.info.near,
                            d.info.far,
                            hv.x,
                            hv.y,
                            hv.width,
                            hv.height,
                        ]);
                    }
                    let tex = match self.mipped.get(i).and_then(|m| m.as_ref()) {
                        Some(m) if m.generation == oq.generation && m.filled.is_some() => m.tex.clone(),
                        _ => oq.texs[latest % oq.texs.len()].clone(),
                    };
                    let ldep = tested.as_ref().map(|t| t.1.clone());
                    self.gpu.draw(list, (Vs::Quad, Ps::Quad, Blend::of(q.meta.blend), out_fmt), &v, Some(&tex), [None, None, ldep.as_ref()], None, vertices)?;
                }
            }
        }
        list.end_render()?;

        // From here on the window draws its own values (plain UNORM: they
        // land as they are, whatever the eyes' format).
        list.begin_render(&RenderPassDesc { color: &pass(&plain), depth: None })?;
        list.set_viewport(vp)?;
        // The play-area boundary, where the head comes near it.
        let [pw, pd] = s.play_area;
        let head = s.head;
        let gap = (pw * 0.5 - head.x.abs()).min(pd * 0.5 - head.z.abs());
        if views.len() == 2 && pw > 0.0 && pd > 0.0 && gap < 1.2 {
            for (e, (eye, fov)) in views.iter().enumerate() {
                list.set_viewport(half(vp, e))?;
                let m = xrmimic_core::math::quad_clip_matrix(eye, *fov, &Pose::IDENTITY, (1.0, 1.0));
                let mut v = [0f32; 24];
                v[..16].copy_from_slice(&m);
                v[16..24].copy_from_slice(&[pw * 0.5, pd * 0.5, 0.0, 0.0, head.x, head.y, head.z, 0.0]);
                self.gpu.draw(list, (Vs::Grid, Ps::Grid, Blend::Mix, FORMAT), &v, None, [None; 3], None, 24)?;
            }
            list.set_viewport(vp)?;
        }
        let depth_on = s.shown.depth;
        // The visibility mask (normal view): what each eye's lenses hide,
        // dimmed, from the device's field of view.
        if s.shown.mask && !centre && !depth_on && views.len() == 2 {
            let device = crate::devstore::current();
            for (e, (_, fov)) in views.iter().enumerate() {
                use xrmimic_core::mask;
                let Some(m) = mask::mask(device.fov(e), e, mask::HIDDEN_TRIANGLE_MESH) else { continue };
                list.set_viewport(half(vp, e))?;
                let mut v = tans(*fov).to_vec();
                for i in m.indices.iter().take(MASK_VERTICES) {
                    let p = m.vertices[*i as usize];
                    v.extend([p[0], p[1], 0.0, 0.0]);
                }
                self.gpu.draw(list, (Vs::Mask, Ps::Mask, Blend::Mix, FORMAT), &v, None, [None; 3], None, m.indices.len().min(MASK_VERTICES) as u32)?;
            }
            list.set_viewport(vp)?;
        }
        // Depth view: over everything, each eye that sent depth.
        if depth_on {
            for (i, d) in slot.depth.iter().enumerate() {
                let Some(od) = self.depth.get(i).and_then(|o| o.as_ref()) else { continue };
                if d.eye > 1 || od.generation != d.generation {
                    continue;
                }
                list.set_viewport(half(vp, d.eye))?;
                let r = d.rect;
                let v = [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32, d.info.min, d.info.max, d.info.near, d.info.far];
                let t = od.texs[latest % od.texs.len()].clone();
                self.gpu.draw(list, (Vs::Full, Ps::Depth, Blend::None, FORMAT), &v, None, [Some(&t), None, None], None, 3)?;
            }
        }
        list.end_render()?;

        // The centre view or the reprojected eyes, onto the window.
        if centre {
            let comp = self.comp.as_ref().unwrap().view.clone();
            list.begin_render(&RenderPassDesc { color: &pass(&screen_draw), depth: None })?;
            if reproject_on {
                // Each eye where it is now, from the frame drawn at its older pose.
                for (e, (_, fov)) in views.iter().enumerate() {
                    self.view_pass(list, slot, &comp, (&s.now[e], *fov), e as f32, half(screen_vp, e), out_fmt)?;
                }
            } else {
                let (cpose, cfov) = xrmimic_core::math::centre_eye((&views[0].0, views[0].1), (&views[1].0, views[1].1));
                let aspect = centre_aspect(views);
                let (mut w, mut h) = (cw, cw / aspect);
                if h > ch {
                    h = ch;
                    w = ch * aspect;
                }
                let cvp = Viewport { x: stage.x + (cw - w) * 0.5, y: stage.y + (ch - h) * 0.5, width: w.max(1.0), height: h.max(1.0), min_depth: 0.0, max_depth: 1.0 };
                self.view_pass(list, slot, &comp, (&cpose, cfov), -1.0, cvp, out_fmt)?;
            }
            list.end_render()?;
        }

        // Haptics: a bar on that hand's side of the view while it vibrates.
        if s.amps.iter().any(|a| *a > 0.0) {
            list.begin_render(&RenderPassDesc { color: &pass(&screen_plain), depth: None })?;
            for (hand, a) in s.amps.into_iter().enumerate() {
                if a <= 0.0 {
                    continue;
                }
                let (x0, y0) = (screen_vp.x, screen_vp.y);
                let bw = 4.0 + 14.0 * a;
                let left = if hand == xrmimic_core::sim::LEFT { x0 } else { x0 + vw - bw };
                // Whole pixels, as a clear of a rectangle would take them.
                let (l, t, r, b) = ((left as i32) as f32, (y0 as i32) as f32, ((left + bw) as i32) as f32, ((y0 + vh) as i32) as f32);
                if r > l && b > t {
                    list.set_viewport(Viewport { x: l, y: t, width: r - l, height: b - t, min_depth: 0.0, max_depth: 1.0 })?;
                    let c = [1.0, 0.45 + 0.3 * (1.0 - a), 0.05, 1.0];
                    self.gpu.draw(list, (Vs::Full, Ps::Fill, Blend::None, FORMAT), &c, None, [None; 3], None, 3)?;
                }
            }
            list.end_render()?;
        }
        Ok(())
    }

    /// One camera (`camera`, drawn into `vp`) reading the composed eyes
    /// (`comp`), through their depth buffers when both sent one: the centre
    /// view (`pick` -1), or an eye reprojected to where it is now (`pick` =
    /// that eye).
    #[allow(clippy::too_many_arguments)]
    fn view_pass(&mut self, list: &mut CommandList, slot: &Slot, comp: &Texture, (cpose, cfov): (&Pose, Fov), pick: f32, vp: Viewport, fmt: Format) -> Result<()> {
        let views = &slot.views;
        let latest = slot.latest;
        let find = |e: usize| {
            slot.depth.iter().enumerate().find_map(|(i, d)| {
                let r = self.depth.get(i)?.as_ref()?;
                (d.eye == e && r.generation == d.generation).then(|| (r.texs[latest % r.texs.len()].clone(), d))
            })
        };
        let (dl, dr) = (find(0), find(1));
        let has_depth = dl.is_some() && dr.is_some();
        let q4 = |p: &Pose| [p.orientation.x, p.orientation.y, p.orientation.z, p.orientation.w];
        let p4 = |p: &Pose, w: f32| [p.position.x, p.position.y, p.position.z, w];
        let rect = |d: &Option<(Texture, &DepthSlot)>| d.as_ref().map(|(_, d)| d.rect.map(|v| v as f32)).unwrap_or([0.0; 4]);
        let info = |d: &Option<(Texture, &DepthSlot)>| d.as_ref().map(|(_, d)| [d.info.min, d.info.max, d.info.near, d.info.far]).unwrap_or([0.0, 1.0, 1.0, 2.0]);
        let mut v: Vec<f32> = Vec::with_capacity(56);
        v.extend(tans(cfov));
        v.extend(q4(cpose));
        v.extend(p4(cpose, if has_depth { 1.0 } else { 0.0 }));
        v.extend(q4(&views[0].0));
        v.extend(q4(&views[1].0));
        v.extend(p4(&views[0].0, 0.0));
        v.extend(p4(&views[1].0, 0.0));
        v.extend(tans(views[0].1));
        v.extend(tans(views[1].1));
        v.extend(rect(&dl));
        v.extend(rect(&dr));
        v.extend(info(&dl));
        v.extend(info(&dr));
        v.extend([pick, 0.0, 0.0, 0.0]);
        list.set_viewport(vp)?;
        let (t0, t1) = if has_depth { (dl.map(|d| d.0), dr.map(|d| d.0)) } else { (None, None) };
        self.gpu.draw(list, (Vs::Full, Ps::Centre, Blend::None, fmt), &v, Some(comp), [t0.as_ref(), t1.as_ref(), None], None, 3)
    }

    fn upload_camera(&mut self, list: &mut CommandList, f: crate::camera::Frame) -> Result<()> {
        let fits = self.camera.as_ref().is_some_and(|(t, _)| t.info().texture.is_some_and(|i| (i.width, i.height) == (f.width, f.height)));
        if !fits {
            let tex = self.gpu.device.create_texture(TextureDesc::d2(f.width, f.height, FORMAT))?;
            let up = self.gpu.device.create_buffer(BufferDesc { size: tex.size(), heap_type: HeapType::Upload, ..Default::default() })?;
            self.camera = Some((tex, up));
        }
        let (tex, up) = self.camera.as_ref().unwrap();
        up.upload2d(&f.bgra, tex.row_pitch(), f.width, f.height, 4)?;
        list.copy(up, tex, &CopyRegion::default())
    }

    /// Submit the frame (its queue waiting for the app's frame on the GPU)
    /// and wait for it; then whether the depth should be turned over.
    pub fn submit(&mut self, mut list: CommandList) -> Result<bool> {
        if let (Some(o), Some(t)) = (&self.own, &self.target) {
            let i = unsafe { o.chain.GetCurrentBackBufferIndex() } as usize;
            list.copy(&t.tex, &o.buffers[i].0, &CopyRegion::default())?;
        }
        self.gpu.finish()?;
        if let Some(t) = &self.timing {
            list.resolve_timestamps(&t.queries, 0..MARKS as u32, &t.buffer, 0)?;
        }
        // The GPU waits for the hub's frame only if it is not done yet (a wait
        // is one more thing on the queue, and the GPU counters charge for it).
        if let (Some(value), Some(eyes)) = (self.wait.take().filter(|v| self.eyes.as_ref().is_some_and(|e| unsafe { e.fence.GetCompletedValue() } < *v)), &self.eyes) {
            let lock = |on: bool| {
                let f = if on { self.queue_lock.lock } else { self.queue_lock.unlock };
                if let Some(f) = f {
                    unsafe { f(self.queue_lock.ctx) }
                }
            };
            lock(true);
            let waited = unsafe { self.queue.Wait(&eyes.fence, value) };
            lock(false);
            if let Err(e) = waited {
                xlog!("the window's queue could not wait for the frame: {e}");
            }
        }
        self.gpu.device.submit(list)?.wait()?;
        if let Some(t) = &mut self.timing {
            let b = t.buffer.readback(8 * MARKS as u64, 0)?;
            let ticks: Vec<u64> = b.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
            if ticks.iter().all(|&v| v != 0) {
                for i in 0..MARKS - 1 {
                    t.sums[i] += ticks[i + 1].saturating_sub(ticks[i]) as f64 * t.period_ns / 1e6;
                }
                t.frames += 1;
            }
            if t.frames == 120 {
                let n = t.frames as f64;
                xlog!(
                    "window GPU ms a frame: interface under {:.3}, picture {:.3}, interface over {:.3}",
                    t.sums[0] / n,
                    t.sums[1] / n,
                    t.sums[2] / n
                );
                t.sums = [0.0; MARKS - 1];
                t.frames = 0;
            }
        }
        let mut turn = false;
        if let Some(w) = &mut self.watch {
            if std::mem::take(&mut w.pending) {
                let g = crate::depthwatch::GRID;
                let pitch = w.target.row_pitch();
                let px = w.readback.readback2d(pitch, g * 2, g, 8)?;
                let row = |y: usize| -> Vec<f32> {
                    let bytes = &px[y * (g as usize * 2 * 8)..(y + 1) * (g as usize * 2 * 8)];
                    bytes.chunks(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
                };
                turn = w.logic.judge(row);
            }
        }
        Ok(turn)
    }

    /// Show the canvas.
    pub fn present(&self) -> Result<()> {
        if let Some(o) = &self.own {
            let lock = |on: bool| {
                if let Some(f) = if on { self.queue_lock.lock } else { self.queue_lock.unlock } {
                    unsafe { f(self.queue_lock.ctx) }
                }
            };
            lock(true);
            let r = unsafe { o.chain.Present(1, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0)) };
            lock(false);
            return r.ok().map_err(|e| Error::Backend(format!("Present: {e}")));
        }
        match (&self.swapchain, &self.target) {
            (Some((s, _)), Some(t)) => s.present(&t.tex, 0, 0),
            _ => Ok(()),
        }
    }

    /// The canvas read back (8-bit BGRA, opaque).
    pub fn read_canvas(&self) -> std::result::Result<crate::shared::Image, String> {
        let t = self.target.as_ref().ok_or("nothing drawn yet")?;
        read(&self.gpu.device, &t.tex).map_err(|e| e.to_string())
    }

    /// The newest frame of the eyes, read back (8-bit RGBA or BGRA formats).
    pub fn read_eyes(&self, latest: usize) -> std::result::Result<crate::shared::Image, String> {
        let e = self.eyes.as_ref().ok_or("no frame")?;
        read(&self.gpu.device, &e.texs[latest % e.texs.len()]).map_err(|e| e.to_string())
    }
}

fn make_mipped(device: &Device, ring: &Texture, generation: u64) -> Option<Mipped> {
    let info = ring.info().texture?;
    if info.width < 2 && info.height < 2 {
        return None;
    }
    let made = device.create_texture(TextureDesc::d2(info.width, info.height, info.format).with_mips(0)).and_then(|tex| {
        let levels = (0..tex.mips()).map(|m| tex.mip_view(m)).collect::<Result<Vec<_>>>()?;
        Ok(Mipped { generation, tex, levels, filled: None })
    });
    match made {
        Ok(m) => Some(m),
        Err(e) => {
            xlog!("mipmapped layer texture {}x{} format {:?} failed: {e}", info.width, info.height, info.format);
            None
        }
    }
}

/// A texture read back as 8-bit BGRA (from RGBA or BGRA, sRGB or not).
fn read(device: &Device, tex: &Texture) -> Result<crate::shared::Image> {
    let info = tex.info().texture.ok_or_else(|| Error::Value("not a texture".into()))?;
    let bgra = matches!(info.format, Format::B8G8R8A8_UNORM | Format::B8G8R8A8_UNORM_SRGB);
    let rgba = matches!(info.format, Format::R8G8B8A8_UNORM | Format::R8G8B8A8_UNORM_SRGB);
    if !bgra && !rgba {
        return Err(Error::Value(format!("format {:?} not capturable", info.format)));
    }
    let rb = device.create_buffer(BufferDesc { size: tex.size(), heap_type: HeapType::Readback, ..Default::default() })?;
    let mut list = device.create_command_list()?;
    list.copy(tex, &rb, &CopyRegion::default())?;
    device.submit(list)?.wait()?;
    let (w, h) = (info.width, info.height);
    let mut px = rb.readback2d(tex.row_pitch(), w, h, 4)?;
    for p in px.chunks_mut(4) {
        if rgba {
            p.swap(0, 2);
        }
        p[3] = 255;
    }
    Ok(crate::shared::Image { width: w, height: h, bgra: px })
}

/// The centre view's width over its height: square pixels, so the ratio of
/// its camera's tangent extents.
pub fn centre_aspect(views: &[(Pose, Fov)]) -> f32 {
    let (_, f) = xrmimic_core::math::centre_eye((&views[0].0, views[0].1), (&views[1].0, views[1].1));
    (f.right.tan() - f.left.tan()) / (f.up.tan() - f.down.tan())
}

/// A ring of the hub's textures (their size from the texture), or None if
/// one does not open (`tried` then has its generation: not tried again).
#[allow(clippy::too_many_arguments)]
fn open_ring(
    device: &Device,
    d12: &ID3D12Device,
    tried: &mut std::collections::HashSet<u64>,
    handles: &[usize],
    generation: u64,
    format: Option<Format>,
    typeless: bool,
    what: &str,
) -> Option<Vec<Texture>> {
    if tried.contains(&generation) {
        return None;
    }
    let mut texs = Vec::new();
    for h in handles {
        match unsafe { import(device, d12, *h, format, typeless) } {
            Ok(t) => texs.push(t),
            Err(e) => {
                xlog!("opening {what} failed: {e}");
                tried.insert(generation);
                return None;
            }
        }
    }
    Some(texs)
}
