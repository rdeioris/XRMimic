//! D3D11 side: swapchain images on the app's device, and the copy of each
//! submitted frame into a shared side-by-side texture the window displays.

use crate::shared::{turned_rect, Picture, Shared, Texels, NO_PROJECTION};
use crate::{time, xlog};
use openxr_sys as xr;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::Foundation::{GENERIC_ALL, LUID};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

/// The extensions this backend adds.
pub const EXTENSIONS: &[(&str, u32)] = &[
    // Sandboxed Chrome only keeps runtimes that promise to work inside its
    // AppContainer. xrmimic does: it needs no IPC, only its own folder's files.
    ("XR_EXT_win32_appcontainer_compatible", 1),
    ("XR_KHR_D3D11_enable", 9),
    // D3D12 apps: their frames reach the window through crate::d3d12.
    ("XR_KHR_D3D12_enable", 9),
    // OpenGL apps: their frames reach the window through crate::opengl.
    ("XR_KHR_opengl_enable", 10),
    // Vulkan apps: their frames reach the window through crate::vkd3d. v1
    // apps (Unreal) create their own instance and device.
    ("XR_KHR_vulkan_enable", 8),
    ("XR_KHR_vulkan_enable2", 2),
    // Vulkan swapchains whose images are viewed in other formats (crate::vk).
    ("XR_KHR_vulkan_swapchain_format_list", 4),
    ("XR_KHR_win32_convert_performance_counter_time", 1),
    // Layers whose alpha says how transparent rather than how opaque (Unreal).
    ("XR_EXT_composition_layer_inverted_alpha", 1),
];

/// Entry points of this backend's extensions.
pub fn lookup(name: &str) -> Option<xr::pfn::VoidFunction> {
    use std::mem::transmute as t;
    unsafe {
        Some(match name {
            "xrGetD3D11GraphicsRequirementsKHR" => {
                t(d3d11_requirements as xr::pfn::GetD3D11GraphicsRequirementsKHR)
            }
            "xrGetD3D12GraphicsRequirementsKHR" => {
                t(d3d12_requirements as xr::pfn::GetD3D12GraphicsRequirementsKHR)
            }
            "xrGetOpenGLGraphicsRequirementsKHR" => {
                t(crate::opengl::requirements as xr::pfn::GetOpenGLGraphicsRequirementsKHR)
            }
            "xrConvertWin32PerformanceCounterToTimeKHR" => {
                t(qpc_to_time as xr::pfn::ConvertWin32PerformanceCounterToTimeKHR)
            }
            "xrConvertTimeToWin32PerformanceCounterKHR" => {
                t(time_to_qpc as xr::pfn::ConvertTimeToWin32PerformanceCounterKHR)
            }
            _ => return crate::vk::lookup(name),
        })
    }
}

pub unsafe extern "system" fn d3d11_requirements(
    instance: xr::Instance,
    system: xr::SystemId,
    req: *mut xr::GraphicsRequirementsD3D11KHR,
) -> xr::Result {
    crate::traced!("xrGetD3D11GraphicsRequirementsKHR", [instance, system, req], || {
        crate::needs!(req);
        if let Some(e) = crate::api::check_requirements(instance, system) {
            return e;
        }
        let Some(luid) = default_adapter_luid() else {
            return xr::Result::ERROR_RUNTIME_FAILURE;
        };
        (*req).adapter_luid = xr::platform::LUID { LowPart: luid.LowPart, HighPart: luid.HighPart };
        (*req).min_feature_level = 0xb000; // D3D_FEATURE_LEVEL_11_0
        xlog!("D3D11 requirements: adapter luid {:#x}:{:#x}", luid.HighPart, luid.LowPart);
        xr::Result::SUCCESS
    })
}

/// D3D12 apps get the same adapter as D3D11 ones (crate::d3d12).
pub unsafe extern "system" fn d3d12_requirements(
    instance: xr::Instance,
    system: xr::SystemId,
    req: *mut xr::GraphicsRequirementsD3D12KHR,
) -> xr::Result {
    crate::traced!("xrGetD3D12GraphicsRequirementsKHR", [instance, system, req], || {
        crate::needs!(req);
        if let Some(e) = crate::api::check_requirements(instance, system) {
            return e;
        }
        let Some(luid) = default_adapter_luid() else {
            return xr::Result::ERROR_RUNTIME_FAILURE;
        };
        (*req).adapter_luid = xr::platform::LUID { LowPart: luid.LowPart, HighPart: luid.HighPart };
        (*req).min_feature_level = 0xb000; // D3D_FEATURE_LEVEL_11_0
        xlog!("D3D12 requirements: adapter luid {:#x}:{:#x}", luid.HighPart, luid.LowPart);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn qpc_to_time(
    _instance: xr::Instance,
    counter: *const i64,
    out: *mut xr::Time,
) -> xr::Result {
    crate::traced!("xrConvertWin32PerformanceCounterToTimeKHR", [_instance, counter, out], || {
        crate::needs!(counter, out);
        *out = xr::Time::from_nanos(time::to_xr(time::ticks_to_ns(*counter, time::qpc_frequency())));
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn time_to_qpc(_instance: xr::Instance, t: xr::Time, out: *mut i64) -> xr::Result {
    crate::traced!("xrConvertTimeToWin32PerformanceCounterKHR", [_instance, t, out], || {
        crate::needs!(out);
        if t.as_nanos() <= 0 {
            return xr::Result::ERROR_TIME_INVALID;
        }
        *out = time::ns_to_ticks(time::to_clock(t.as_nanos()), time::qpc_frequency());
        xr::Result::SUCCESS
    })
}


pub fn swapchain_formats() -> Vec<i64> {
    COLOR_FORMATS.iter().chain(DEPTH_FORMATS.iter()).map(|f| f.0 as i64).collect()
}

pub unsafe fn write_images(sc: &SwapchainData, out: *mut xr::SwapchainImageBaseHeader) -> xr::Result {
    if let Some(v) = &sc.vk {
        return crate::vkd3d::write_images(v, out);
    }
    if let Some(d) = &sc.d12 {
        return crate::d3d12::write_images(d, out);
    }
    if let Some(g) = &sc.gl {
        return crate::opengl::write_images(g, out);
    }
    let out = out as *mut xr::SwapchainImageD3D11KHR;
    for (i, img) in sc.images.iter().enumerate() {
        let o = &mut *out.add(i);
        if o.ty != xr::StructureType::SWAPCHAIN_IMAGE_D3D11_KHR {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        o.texture = img.as_raw();
    }
    xr::Result::SUCCESS
}

pub fn eye_source(sc: &SwapchainData, idx: u32, sub: &xr::SwapchainSubImage) -> EyeSource {
    EyeSource {
        texture: sc.images[idx as usize].clone(),
        subresource: sub.image_array_index * sc.mip_count, // D3D11CalcSubresource(0, slice, mips)
        mips: sc.mip_count,
        rect: match &sc.gl {
            Some(g) => crate::opengl::flip_rect(g, sub.image_rect),
            None => sub.image_rect,
        },
        format: sc.format,
        sample_count: sc.sample_count,
        vk: sc.vk.as_ref().map(|v| crate::vkd3d::copy_for(v, idx, sub.image_array_index)),
        d12: sc.d12.as_ref().map(|d| crate::d3d12::copy_for(d, idx, sub.image_array_index)),
        gl: sc.gl.as_ref().map(|g| crate::opengl::copy_for(g, idx, sub.image_array_index)),
        flip: false,
    }
}

/// `rect` of `src`'s subresource into (x, 0) of `dst`; upside down (`flip`)
/// row by row, each into its mirror.
unsafe fn copy_rect(context: &ID3D11DeviceContext, dst: &ID3D11Texture2D, x: u32, src: &ID3D11Texture2D, sub: u32, r: xr::Rect2Di, flip: bool) {
    let (left, top) = (r.offset.x.max(0) as u32, r.offset.y.max(0) as u32);
    let (right, bottom) = ((r.offset.x + r.extent.width).max(0) as u32, (r.offset.y + r.extent.height).max(0) as u32);
    if !flip {
        let b = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
        context.CopySubresourceRegion(dst, 0, x, 0, 0, src, sub, Some(&b));
        return;
    }
    for y in top..bottom {
        let b = D3D11_BOX { left, top: y, front: 0, right, bottom: y + 1, back: 1 };
        context.CopySubresourceRegion(dst, 0, x, bottom - 1 - y, 0, src, sub, Some(&b));
    }
}

/// What the runtime and the window thread exchange about frames.
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Slot {
    /// NT handles of the ring of shared side-by-side textures and of the fence
    /// signalled after each copy (all owned by the runtime).
    pub handles: Vec<usize>,
    pub fence: usize,
    /// Ring slot holding the newest frame, and the fence value that marks it done.
    pub latest: usize,
    pub latest_value: u64,
    pub generation: u64,
    pub eye_w: u32,
    pub eye_h: u32,
    pub format: i32,
    /// Frames copied in so far.
    pub frames: u64,
    /// The newest frame's eye poses (STAGE space) and fields of view.
    pub views: Vec<(xrmimic_core::math::Pose, xrmimic_core::math::Fov)>,
    /// The newest frame's quad layers, in order.
    pub quads: Vec<QuadSlot>,
    /// The newest frame's depth buffers, one per eye that has one.
    pub depth: Vec<DepthSlot>,
    /// The newest frame's environment blend mode and projection-layer alpha.
    pub blend: crate::shared::FrameBlend,
    /// XR_VARJO_quad_views: the newest frame's focus views, if it sent them.
    #[serde(default)]
    pub focus: Option<FocusSlot>,
    /// When the newest frame started (its xrWaitFrame, crate::time), and why
    /// it has no eyes to capture, if it has none.
    pub started: i64,
    pub no_picture: Option<String>,
}

/// The focus views of a quad-views frame (XR_VARJO_quad_views) as the window
/// sees them: their own ring of shared textures (same ring index and fence as
/// the eyes), the two focus views side by side, left then right, each
/// `eye_w` x `eye_h`; and their poses (STAGE) and fields of view.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FocusSlot {
    pub handles: Vec<usize>,
    pub generation: u64,
    pub eye_w: u32,
    pub eye_h: u32,
    pub views: Vec<(xrmimic_core::math::Pose, xrmimic_core::math::Fov)>,
}

/// One eye's depth buffer as the window sees it: a ring of shared textures
/// (typeless copies of the app's whole depth image), the format to read them
/// with, the eye's rectangle in them (x, y, w, h) and how to read the values.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DepthSlot {
    pub eye: usize,
    pub handles: Vec<usize>,
    pub generation: u64,
    pub srv_format: i32,
    pub rect: [i32; 4],
    pub info: crate::shared::DepthInfo,
}

/// The typeless format a depth format can be copied into, and the format a
/// shader reads its depth through.
fn depth_formats(f: DXGI_FORMAT) -> Option<(DXGI_FORMAT, DXGI_FORMAT)> {
    match f {
        DXGI_FORMAT_D24_UNORM_S8_UINT => Some((DXGI_FORMAT_R24G8_TYPELESS, DXGI_FORMAT_R24_UNORM_X8_TYPELESS)),
        DXGI_FORMAT_D32_FLOAT => Some((DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_FLOAT)),
        DXGI_FORMAT_D16_UNORM => Some((DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R16_UNORM)),
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT => {
            Some((DXGI_FORMAT_R32G8X24_TYPELESS, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS))
        }
        _ => None,
    }
}

/// Depth images the window cannot get a plain copy of: MSAA ones,
/// D32_FLOAT_S8X24_UINT (Unity's 24-bit depth on D3D11), whose typeless
/// format cannot be a shared texture, and upside-down ones (`flipped`). Their
/// depth is drawn into an R32_FLOAT ring instead (sample 0 for MSAA). So is
/// D16_UNORM and D24_UNORM_S8_UINT: the window opens no shared depth texture
/// (only R32_TYPELESS, as R32_FLOAT).
fn depth_drawn(format: DXGI_FORMAT, sample_count: u32, flipped: bool) -> bool {
    flipped
        || sample_count > 1
        || matches!(format, DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D24_UNORM_S8_UINT)
}

/// One quad layer as the window sees it: its own ring of shared textures
/// (same ring index and fence as the eyes) and where to draw it.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct QuadSlot {
    pub handles: Vec<usize>,
    pub generation: u64,
    pub meta: crate::shared::QuadMeta,
}

/// The runtime's side of a ring of textures (its handles close with it).
struct Ring {
    texs: Vec<ID3D11Texture2D>,
    /// None when the textures are not shared (the window cannot open them).
    handles: Vec<OwnedHandle>,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    generation: u64,
}

impl Ring {
    fn fits(&self, w: u32, h: u32, format: DXGI_FORMAT) -> bool {
        self.w == w && self.h == h && self.format == format
    }

    fn slot_handles(&self) -> Vec<usize> {
        self.handles.iter().map(|h| h.as_raw_handle() as usize).collect()
    }
}

/// Formats offered to apps, preferred first.
pub const COLOR_FORMATS: [DXGI_FORMAT; 5] = [
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT,
];
pub const DEPTH_FORMATS: [DXGI_FORMAT; 4] = [
    DXGI_FORMAT_D24_UNORM_S8_UINT,
    DXGI_FORMAT_D32_FLOAT,
    DXGI_FORMAT_D16_UNORM,
    // Unity's OpenXR plugin asks for this one in its 24-bit depth mode.
    DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
];

pub fn is_depth(f: DXGI_FORMAT) -> bool {
    DEPTH_FORMATS.contains(&f)
}

/// Adapter the runtime asks apps to use: the first hardware adapter, or
/// without one the first there is (Windows' software one).
pub fn default_adapter_luid() -> Option<LUID> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut i = 0;
        while let Ok(a) = factory.EnumAdapters1(i) {
            let d = a.GetDesc1().ok()?;
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
                return Some(d.AdapterLuid);
            }
            i += 1;
        }
        Some(factory.EnumAdapters1(0).ok()?.GetDesc1().ok()?.AdapterLuid)
    }
}

pub fn device_luid(device: &ID3D11Device) -> Option<LUID> {
    unsafe {
        let dxgi: IDXGIDevice = device.cast().ok()?;
        let adapter = dxgi.GetAdapter().ok()?;
        Some(adapter.GetDesc().ok()?.AdapterLuid)
    }
}

/// Frames go round a ring of shared textures. After each copy the app's
/// context signals a shared fence; the window's GPU waits on that fence
/// before reading. The app never waits for the window, so the window's
/// vsync'd presents cannot slow the app down.
pub const RING: usize = 3;

struct Compositor {
    /// The eyes, side by side.
    ring: Ring,
    /// None: textures or fences cannot be shared here. Frames are still
    /// copied and captured; the window does not see them.
    fence: Option<Fence>,
    next: usize,
}

/// The shared fence each copy signals, on the app's context.
struct Fence {
    fence: ID3D11Fence,
    handle: OwnedHandle,
    ctx4: ID3D11DeviceContext4,
}

pub struct SessionGfx {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub luid: LUID,
    pub shared: Arc<Shared>,
    /// sRGB colour swapchains are made as typed UNORM textures (Chromium).
    pub srgb_as_unorm: bool,
    compositor: Option<Compositor>,
    /// The last frame's number, which the fence is signalled with.
    value: u64,
    generation: u64,
    quad_rings: Vec<Option<Ring>>,
    /// The focus views' ring (XR_VARJO_quad_views), both side by side.
    focus_ring: Option<Ring>,
    depth_rings: Vec<Option<Ring>>,
    /// Rings replaced in this frame: the slot names them, and the window may
    /// open their handles, until the frame's end updates it.
    retired: Vec<Ring>,
    /// Rings that could not be made, not tried again: size, format, shared.
    failed_rings: std::collections::HashSet<(u32, u32, i32, bool)>,
    capture: Option<(std::path::PathBuf, u64)>,
    /// MSAA colour images resolve here first (one per eye or layer slot).
    resolves: Vec<Option<ID3D11Texture2D>>,
    /// MSAA depth images: a typeless copy each (the depth format itself
    /// cannot be read by a shader), and the pass that takes sample 0 of it.
    msaa_depth: Vec<Option<ID3D11Texture2D>>,
    depth_resolver: Option<DepthResolver>,
    /// A Vulkan app's session (this device is then the runtime's own).
    pub vk: Option<Box<crate::vkd3d::Bridge>>,
    /// A D3D12 app's session (this device is then the runtime's own).
    pub d12: Option<Box<crate::d3d12::Bridge>>,
    /// An OpenGL app's session (this device is then the runtime's own).
    pub gl: Option<Box<crate::opengl::Bridge>>,
}

// The app's device is free-threaded; its immediate context is only used from
// the app's own xrEndFrame calls, under the runtime lock.
unsafe impl Send for SessionGfx {}

#[allow(dead_code)]
pub struct SwapchainData {
    pub session: u64,
    pub images: Vec<ID3D11Texture2D>,
    pub width: u32,
    pub height: u32,
    pub array_size: u32,
    /// 1, or 6 for a cube map (array slices face-major: slice = index * 6 + face).
    pub faces: u32,
    pub mip_count: u32,
    pub sample_count: u32,
    pub format: DXGI_FORMAT,
    pub next_index: u32,
    pub acquired: std::collections::VecDeque<u32>,
    pub last_released: Option<u32>,
    /// A Vulkan app's swapchain: its images (`images` are their proxies).
    pub vk: Option<crate::vkd3d::Images>,
    /// A D3D12 app's swapchain: its images (`images` are their proxies).
    pub d12: Option<crate::d3d12::Images>,
    /// An OpenGL app's swapchain: its textures (`images` are their proxies).
    pub gl: Option<crate::opengl::Images>,
}

unsafe impl Send for SwapchainData {}

/// One eye's part of a projection layer.
pub struct EyeSource {
    pub texture: ID3D11Texture2D,
    pub subresource: u32,
    /// Mip levels per array slice (the subresource step from one slice to the next).
    pub mips: u32,
    pub rect: xr::Rect2Di,
    pub format: DXGI_FORMAT,
    pub sample_count: u32,
    /// A Vulkan app's image: copied into `texture` (its proxy) first.
    pub vk: Option<crate::vkd3d::VkCopy>,
    /// A D3D12 app's image: copied into `texture` (its proxy) first.
    pub d12: Option<crate::d3d12::D12Copy>,
    /// An OpenGL app's texture: copied into `texture` (its proxy) first.
    pub gl: Option<crate::opengl::GlCopy>,
    /// The rectangle is upside down (its view's angleUp < angleDown): copied
    /// row by row, each into its mirror.
    pub flip: bool,
}

/// Reads sample 0 of an MSAA depth image into an R32_FLOAT texture, on the
/// app's own context with a context state of its own, so the app's pipeline
/// state is left as it was.
struct DepthResolver {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    /// The same for a single-sample image (`ps1`).
    ps1: ID3D11PixelShader,
    /// Both again, reading the image upside down (`ps_flip`, `ps1_flip`).
    ps_flip: ID3D11PixelShader,
    ps1_flip: ID3D11PixelShader,
    state: ID3DDeviceContextState,
}

const DEPTH_RESOLVE: &str = r#"
Texture2DMSArray<float> d : register(t0);
Texture2DArray<float> d1 : register(t0);
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float ps(float4 p : SV_Position) : SV_Target { return d.Load(int3(p.xy, 0), 0); }
float ps1(float4 p : SV_Position) : SV_Target { return d1.Load(int4(p.xy, 0, 0)); }
float ps_flip(float4 p : SV_Position) : SV_Target {
    uint w, h, n, s;
    d.GetDimensions(w, h, n, s);
    int2 q = int2(p.xy);
    return d.Load(int3(q.x, h - 1 - q.y, 0), 0);
}
float ps1_flip(float4 p : SV_Position) : SV_Target {
    uint w, h, n, m;
    d1.GetDimensions(0, w, h, n, m);
    int2 q = int2(p.xy);
    return d1.Load(int4(q.x, h - 1 - q.y, 0, 0));
}
"#;

unsafe fn compile(src: &str, entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    let mut blob = None;
    let mut err = None;
    if D3DCompile(src.as_ptr() as *const _, src.len(), None, None, None, entry, target, 0, 0, &mut blob, Some(&mut err)).is_err() {
        if let Some(err) = err {
            let msg = std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize());
            xlog!("depth resolve shader: {}", String::from_utf8_lossy(msg));
        }
        return None;
    }
    let blob = blob?;
    Some(std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec())
}

impl DepthResolver {
    unsafe fn new(device: &ID3D11Device) -> Option<DepthResolver> {
        use windows::core::s;
        let vs_code = compile(DEPTH_RESOLVE, s!("vs"), s!("vs_5_0"))?;
        let ps_code = compile(DEPTH_RESOLVE, s!("ps"), s!("ps_5_0"))?;
        let ps1_code = compile(DEPTH_RESOLVE, s!("ps1"), s!("ps_5_0"))?;
        let ps_flip_code = compile(DEPTH_RESOLVE, s!("ps_flip"), s!("ps_5_0"))?;
        let ps1_flip_code = compile(DEPTH_RESOLVE, s!("ps1_flip"), s!("ps_5_0"))?;
        let (mut vs, mut ps, mut ps1, mut ps_flip, mut ps1_flip) = (None, None, None, None, None);
        device.CreatePixelShader(&ps_flip_code, None, Some(&mut ps_flip)).ok()?;
        device.CreatePixelShader(&ps1_flip_code, None, Some(&mut ps1_flip)).ok()?;
        device.CreateVertexShader(&vs_code, None, Some(&mut vs)).ok()?;
        device.CreatePixelShader(&ps_code, None, Some(&mut ps)).ok()?;
        device.CreatePixelShader(&ps1_code, None, Some(&mut ps1)).ok()?;
        let device1: ID3D11Device1 = device.cast().ok()?;
        let mut state = None;
        let level = device.GetFeatureLevel();
        if let Err(e) =
            device1.CreateDeviceContextState(0, &[level], D3D11_SDK_VERSION, &ID3D11Device::IID, None, Some(&mut state))
        {
            xlog!("CreateDeviceContextState failed: {e:?}");
            return None;
        }
        Some(DepthResolver { vs: vs?, ps: ps?, ps1: ps1?, ps_flip: ps_flip?, ps1_flip: ps1_flip?, state: state? })
    }
}

impl SessionGfx {
    /// The session's graphics binding from xrCreateSession's `next` chain.
    pub unsafe fn from_session_create(next: *const std::ffi::c_void, shared: Arc<Shared>) -> Result<SessionGfx, xr::Result> {
        if !crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_VULKAN_KHR).is_null() {
            return crate::vkd3d::session(next, shared);
        }
        if !crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_D3D12_KHR).is_null() {
            return crate::d3d12::session(next, shared);
        }
        if !crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_OPENGL_WIN32_KHR).is_null() {
            return crate::opengl::session(next, shared);
        }
        let b = crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_D3D11_KHR);
        if b.is_null() {
            xlog!("xrCreateSession: no D3D11 graphics binding");
            return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
        }
        let raw = (*(b as *const xr::GraphicsBindingD3D11KHR)).device;
        let Some(device) = ID3D11Device::from_raw_borrowed(&raw).cloned() else {
            return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
        };
        Ok(SessionGfx::new(device, shared))
    }

    pub fn new(device: ID3D11Device, shared: Arc<Shared>) -> SessionGfx {
        let context = unsafe { device.GetImmediateContext() }.expect("immediate context");
        let luid = device_luid(&device).unwrap_or_default();
        let capture = std::env::var_os("XRMIMIC_CAPTURE").map(|p| {
            let frame = std::env::var("XRMIMIC_CAPTURE_FRAME").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
            (std::path::PathBuf::from(p), frame)
        });
        SessionGfx {
            device,
            context,
            luid,
            shared,
            srgb_as_unorm: false,
            compositor: None,
            value: 0,
            generation: 0,
            quad_rings: Vec::new(),
            focus_ring: None,
            depth_rings: Vec::new(),
            retired: Vec::new(),
            failed_rings: Default::default(),
            capture,
            resolves: Vec::new(),
            msaa_depth: Vec::new(),
            depth_resolver: None,
            vk: None,
            d12: None,
            gl: None,
        }
    }

    /// The formats this session's swapchains may have (DXGI, or Vulkan).
    pub fn swapchain_formats(&self) -> Vec<i64> {
        if let Some(b) = &self.vk {
            b.swapchain_formats()
        } else if self.d12.is_some() {
            crate::d3d12::swapchain_formats()
        } else if self.gl.is_some() {
            crate::opengl::swapchain_formats()
        } else {
            swapchain_formats()
        }
    }

    pub fn create_swapchain(&self, session: u64, ci: &xr::SwapchainCreateInfo) -> Result<SwapchainData, xr::Result> {
        if let Some(b) = &self.vk {
            return b.create_swapchain(&self.device, session, ci);
        }
        if let Some(b) = &self.d12 {
            return b.create_swapchain(&self.device, session, ci);
        }
        if let Some(b) = &self.gl {
            return b.create_swapchain(&self.device, session, ci);
        }
        let format = DXGI_FORMAT(ci.format as i32);
        let depth = is_depth(format);
        if !depth && !COLOR_FORMATS.contains(&format) {
            return Err(xr::Result::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
        }
        // 6 faces: a cube map for XR_KHR_composition_layer_cube (square faces).
        let cube = ci.face_count == 6;
        if (ci.face_count != 1 && !cube) || ci.width == 0 || ci.height == 0 || (cube && ci.width != ci.height) {
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        // MSAA: the sample counts the device has for the format; no MSAA cube
        // maps or mip chains (D3D11 has neither).
        let samples = ci.sample_count.max(1);
        if samples > 1 {
            let levels = unsafe { self.device.CheckMultisampleQualityLevels(format, samples) }.unwrap_or(0);
            if cube || ci.mip_count > 1 || levels == 0 {
                xlog!("swapchain: {samples} samples unsupported (format {}, faces {}, mips {})", format.0, ci.face_count, ci.mip_count);
                return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
            }
        }
        let usage = ci.usage_flags;
        let mut bind = 0u32;
        if usage.contains(xr::SwapchainUsageFlags::COLOR_ATTACHMENT) || !depth {
            bind |= D3D11_BIND_RENDER_TARGET.0 as u32;
        }
        if usage.contains(xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT) || depth {
            bind = D3D11_BIND_DEPTH_STENCIL.0 as u32;
        }
        if !depth {
            bind |= D3D11_BIND_SHADER_RESOURCE.0 as u32;
        }
        if usage.contains(xr::SwapchainUsageFlags::UNORDERED_ACCESS) && !depth {
            bind |= D3D11_BIND_UNORDERED_ACCESS.0 as u32;
        }
        // A depth image the app samples (Unreal does) needs shader views, and
        // a depth texture takes one only when it is made typeless.
        let sampled_depth = depth
            && (usage.contains(xr::SwapchainUsageFlags::SAMPLED) || usage.contains(xr::SwapchainUsageFlags::MUTABLE_FORMAT));
        if sampled_depth && usage.contains(xr::SwapchainUsageFlags::SAMPLED) {
            bind |= D3D11_BIND_SHADER_RESOURCE.0 as u32;
        }
        let cube_flag = if cube { D3D11_RESOURCE_MISC_TEXTURECUBE.0 as u32 } else { 0 };
        // Chromium asks for sRGB but writes sRGB-encoded bytes through linear
        // views, and its WebGPU sessions wrap the image as plain RGBA8: its
        // shared-image code refuses a typed sRGB texture (the XR process dies)
        // and Dawn a typeless one (the page's device is lost). A typed UNORM
        // texture of the same family suits both, and the window still reads
        // the frame as sRGB. Other apps get the format they asked for.
        // An app that asks for MUTABLE_FORMAT views the image in more than one
        // format (Unreal: its sRGB swapchain through UNORM views too), so the
        // texture is made typeless, as the D3D11 binding asks of runtimes.
        let mutable = usage.contains(xr::SwapchainUsageFlags::MUTABLE_FORMAT);
        let texture_format = match format {
            DXGI_FORMAT_R8G8B8A8_UNORM_SRGB if self.srgb_as_unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_B8G8R8A8_UNORM_SRGB if self.srgb_as_unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_UNORM if mutable => DXGI_FORMAT_R8G8B8A8_TYPELESS,
            DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM if mutable => DXGI_FORMAT_B8G8R8A8_TYPELESS,
            DXGI_FORMAT_R16G16B16A16_FLOAT if mutable => DXGI_FORMAT_R16G16B16A16_TYPELESS,
            f if sampled_depth => depth_formats(f).map_or(f, |(typeless, _)| typeless),
            f => f,
        };
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: ci.width,
            Height: ci.height,
            MipLevels: ci.mip_count.max(1),
            ArraySize: ci.array_size.max(1) * ci.face_count,
            Format: texture_format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: ci.sample_count.max(1), Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind,
            CPUAccessFlags: 0,
            // Real runtimes hand out shareable textures (their compositor lives in
            // another process); apps such as Chrome may rely on that.
            // (MSAA textures cannot be shared.)
            MiscFlags: cube_flag
                | if depth || samples > 1 {
                    0
                } else {
                    (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32
                },
        };
        let mut images = Vec::new();
        for _ in 0..3 {
            let mut tex = None;
            let mut r = unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) };
            if r.is_err() && desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 as u32 != 0 {
                // Cube maps cannot have NT handles; a legacy shared handle still works.
                xlog!("NT-handle shared texture creation failed ({r:?}); retrying with a legacy shared handle");
                desc.MiscFlags = cube_flag | D3D11_RESOURCE_MISC_SHARED.0 as u32;
                r = unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) };
            }
            if r.is_err() && desc.MiscFlags != cube_flag {
                xlog!("shared texture creation failed ({r:?}); retrying unshared");
                desc.MiscFlags = cube_flag;
                r = unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) };
            }
            if let Err(e) = r {
                xlog!("CreateTexture2D failed: {e:?} for {desc:?}");
                return Err(xr::Result::ERROR_RUNTIME_FAILURE);
            }
            images.push(tex.unwrap());
        }
        xlog!(
            "swapchain {}x{} array {} mips {} samples {} format {} usage {:?} misc {:#x}",
            ci.width,
            ci.height,
            desc.ArraySize,
            desc.MipLevels,
            desc.SampleDesc.Count,
            format.0,
            usage,
            desc.MiscFlags
        );
        Ok(SwapchainData {
            session,
            images,
            width: ci.width,
            height: ci.height,
            array_size: ci.array_size.max(1),
            faces: ci.face_count,
            mip_count: desc.MipLevels,
            sample_count: desc.SampleDesc.Count,
            format,
            next_index: 0,
            acquired: Default::default(),
            last_released: None,
            vk: None,
            d12: None,
            gl: None,
        })
    }

    /// A Vulkan app's swapchain at its first xrAcquireSwapchainImage
    /// (crate::vk's `first_use`); nothing for the others.
    pub fn first_use(&self, sc: &mut SwapchainData) -> Result<(), xr::Result> {
        match (&self.vk, &mut sc.vk) {
            (Some(b), Some(images)) => b.first_use(images),
            _ => Ok(()),
        }
    }

    /// Wait for our own copies of a Vulkan app's images, so a swapchain can go
    /// (the other APIs count references to theirs).
    pub fn finish(&self) {
        if let Some(b) = &self.vk {
            b.finish();
        }
    }

    /// The eyes' ring, each eye `eye_w` x `eye_h`, and its fence.
    fn ensure_compositor(&mut self, eye_w: u32, eye_h: u32, format: DXGI_FORMAT) -> Result<(), String> {
        if self.compositor.as_ref().is_some_and(|c| c.ring.fits(eye_w * 2, eye_h, format)) {
            return Ok(());
        }
        // Not even an unshared one: nothing is tried (or logged) again.
        if self.failed_rings.contains(&(eye_w * 2, eye_h, format.0, false)) {
            return Err("the eyes' textures failed before".into());
        }
        let bind = D3D11_BIND_RENDER_TARGET.0 as u32;
        let shared = self.make_fence().and_then(|f| Ok((self.make_ring(eye_w * 2, eye_h, format, bind, true)?, f)));
        let (ring, fence) = match shared {
            Ok((ring, fence)) => (ring, Some(fence)),
            Err(e) => {
                let ring = self.make_ring(eye_w * 2, eye_h, format, bind, false).map_err(|own| format!("{own}; shared: {e}"))?;
                xlog!("the headset window gets no frames, captures still do: {e}");
                (ring, None)
            }
        };
        xlog!("compositor ring {RING} x {}x{eye_h} format {} (generation {})", eye_w * 2, format.0, ring.generation);
        {
            let mut slot = self.shared.slot.lock().unwrap();
            slot.handles = ring.slot_handles();
            slot.fence = fence.as_ref().map_or(0, |f| f.handle.as_raw_handle() as usize);
            slot.latest = 0;
            slot.latest_value = 0;
            // 0: nothing for the window to open.
            slot.generation = if fence.is_some() { ring.generation } else { 0 };
            slot.eye_w = eye_w;
            slot.eye_h = eye_h;
            slot.format = format.0;
        }
        // (The old one goes here: the slot no longer names its handles.)
        self.compositor = Some(Compositor { ring, fence, next: 0 });
        Ok(())
    }

    fn make_fence(&self) -> Result<Fence, String> {
        let device5: ID3D11Device5 = self.device.cast().map_err(|e| format!("the app's device has no D3D11.4 fences: {e:?}"))?;
        let ctx4: ID3D11DeviceContext4 = self.context.cast().map_err(|e| format!("ID3D11DeviceContext4: {e:?}"))?;
        let mut fence: Option<ID3D11Fence> = None;
        unsafe {
            device5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence).map_err(|e| format!("CreateFence: {e:?}"))?;
            let fence = fence.ok_or("no fence")?;
            let handle = fence.CreateSharedHandle(None, GENERIC_ALL.0, None).map_err(|e| format!("fence CreateSharedHandle: {e:?}"))?;
            Ok(Fence { fence, handle: OwnedHandle::from_raw_handle(handle.0), ctx4 })
        }
    }

    /// A ring of RING textures, bindable as shader resources and `bind`;
    /// `shared`: with NT handles, for the window. One that fails is not tried
    /// again.
    fn make_ring(&mut self, w: u32, h: u32, format: DXGI_FORMAT, bind: u32, shared: bool) -> Result<Ring, String> {
        if self.failed_rings.contains(&(w, h, format.0, shared)) {
            return Err(format!("{w}x{h} format {} failed before", format.0));
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32 | bind,
            CPUAccessFlags: 0,
            MiscFlags: if shared { (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32 } else { 0 },
        };
        let mut texs = Vec::new();
        let mut handles = Vec::new();
        let made = (|| -> windows::core::Result<()> {
            for _ in 0..RING {
                let mut tex = None;
                unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }?;
                let tex: ID3D11Texture2D = tex.unwrap();
                if shared {
                    let access = (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0;
                    let handle = unsafe { tex.cast::<IDXGIResource1>()?.CreateSharedHandle(None, access, None) }?;
                    handles.push(unsafe { OwnedHandle::from_raw_handle(handle.0) });
                }
                texs.push(tex);
            }
            Ok(())
        })();
        if let Err(e) = made {
            self.failed_rings.insert((w, h, format.0, shared));
            return Err(format!("textures {w}x{h} format {} bind {bind:#x} shared {shared}: {e:?}", format.0));
        }
        self.generation += 1;
        Ok(Ring { texs, handles, w, h, format, generation: self.generation })
    }

    /// `ring` if it fits, else a new one for the window (None: it cannot be made).
    fn window_ring(&mut self, ring: Option<Ring>, (w, h, format): (u32, u32, DXGI_FORMAT), bind: u32, what: &str) -> Option<Ring> {
        if ring.as_ref().is_some_and(|r| r.fits(w, h, format)) {
            return ring;
        }
        self.retired.extend(ring);
        let known = self.failed_rings.len();
        match self.make_ring(w, h, format, bind, true) {
            Ok(r) => {
                xlog!("{what} textures {w}x{h} format {} (generation {})", format.0, r.generation);
                Some(r)
            }
            Err(e) => {
                if self.failed_rings.len() > known {
                    xlog!("{what} not shown in the window: {e}");
                }
                None
            }
        }
    }

    /// An image to copy from: the source itself, or for MSAA its resolve into
    /// a single-sample texture kept for `slot` (subresource 0).
    fn single_sample(&mut self, slot: usize, src: &EyeSource) -> Option<(ID3D11Texture2D, u32)> {
        if src.sample_count <= 1 {
            return Some((src.texture.clone(), src.subresource));
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.texture.GetDesc(&mut desc) };
        if self.resolves.len() <= slot {
            self.resolves.resize_with(slot + 1, || None);
        }
        let fits = self.resolves[slot].as_ref().is_some_and(|t| {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.GetDesc(&mut d) };
            d.Width == desc.Width && d.Height == desc.Height && d.Format == desc.Format
        });
        if !fits {
            let rd = D3D11_TEXTURE2D_DESC {
                MipLevels: 1,
                ArraySize: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                ..desc
            };
            let mut t = None;
            if let Err(e) = unsafe { self.device.CreateTexture2D(&rd, None, Some(&mut t)) } {
                xlog!("MSAA resolve texture failed: {e:?}");
                return None;
            }
            self.resolves[slot] = t;
        }
        let dst = self.resolves[slot].clone()?;
        unsafe { self.context.ResolveSubresource(&dst, 0, &src.texture, src.subresource, src.format) };
        Some((dst, 0))
    }

    /// The depth of an image's slice (sample 0 if MSAA) into `dst`
    /// (R32_FLOAT, the whole image's size), through a typeless copy kept for
    /// `slot`; `copy`: made now (else it holds this frame's image already).
    fn resolve_depth(&mut self, slot: usize, copy: bool, src: &EyeSource, dst: &ID3D11Texture2D) -> Option<()> {
        let (typeless, read) = depth_formats(src.format)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.texture.GetDesc(&mut desc) };
        if self.msaa_depth.len() <= slot {
            self.msaa_depth.resize_with(slot + 1, || None);
        }
        let fits = self.msaa_depth[slot].as_ref().is_some_and(|t| {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.GetDesc(&mut d) };
            d.Width == desc.Width && d.Height == desc.Height && d.Format == typeless && d.ArraySize == desc.ArraySize
                && d.SampleDesc.Count == desc.SampleDesc.Count
        });
        if !fits {
            let cd = D3D11_TEXTURE2D_DESC {
                Format: typeless,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                ..desc
            };
            let mut t = None;
            if let Err(e) = unsafe { self.device.CreateTexture2D(&cd, None, Some(&mut t)) } {
                xlog!("MSAA depth copy texture failed: {e:?}");
                return None;
            }
            self.msaa_depth[slot] = t;
        }
        if self.depth_resolver.is_none() {
            self.depth_resolver = unsafe { DepthResolver::new(&self.device) };
            if self.depth_resolver.is_none() {
                return None;
            }
            xlog!("MSAA depth resolve pass ready");
        }
        let image = self.msaa_depth[slot].clone()?;
        let r = self.depth_resolver.as_ref()?;
        unsafe {
            if copy {
                self.context.CopyResource(&image, &src.texture);
            }
            let ms = desc.SampleDesc.Count > 1;
            let srv_desc = if ms {
                D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: read,
                    ViewDimension: windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2DMSARRAY,
                    Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DMSArray: D3D11_TEX2DMS_ARRAY_SRV { FirstArraySlice: src.subresource, ArraySize: 1 },
                    },
                }
            } else {
                // A single-sample subresource index is mip + slice * mips; depth has one mip.
                D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: read,
                    ViewDimension: windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                            MostDetailedMip: 0,
                            MipLevels: 1,
                            FirstArraySlice: src.subresource / desc.MipLevels.max(1),
                            ArraySize: 1,
                        },
                    },
                }
            };
            let mut srv = None;
            self.device.CreateShaderResourceView(&image, Some(&srv_desc), Some(&mut srv)).ok()?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(dst, None, Some(&mut rtv)).ok()?;
            let ctx1: ID3D11DeviceContext1 = self.context.cast().ok()?;
            let mut previous = None;
            ctx1.SwapDeviceContextState(&r.state, Some(&mut previous));
            let c = &self.context;
            c.OMSetRenderTargets(Some(&[rtv]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: desc.Width as f32,
                Height: desc.Height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            c.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&r.vs, None);
            let shader = match (ms, self.depth_flipped() ^ src.flip) {
                (true, false) => &r.ps,
                (false, false) => &r.ps1,
                (true, true) => &r.ps_flip,
                (false, true) => &r.ps1_flip,
            };
            c.PSSetShader(shader, None);
            c.PSSetShaderResources(0, Some(&[srv]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
            if let Some(p) = previous {
                ctx1.SwapDeviceContextState(&p, None);
            }
        }
        Some(())
    }

    /// The app's graphics adapter (LUID low, high part).
    pub fn adapter(&self) -> (u32, i32) {
        (self.luid.LowPart, self.luid.HighPart)
    }

    /// The app's depth images are upside down relative to its colour: they
    /// are read flipped, so the views that use depth line up. Set at session
    /// start and turned over by the window's check (crate::depthcheck).
    fn depth_flipped(&self) -> bool {
        self.shared.depth_flip.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Copy the eyes of the projection layer and each quad layer's image into
    /// the shared textures, signal the fence, and tell the window where things are.
    /// `eyes` and `views`: the projection layer's views, 2, or 4 with quad
    /// views (the two context views, then the two focus views). Without eyes
    /// the window shows the other layers over nothing.
    /// `started`: when the frame did (xrWaitFrame); it answers the captures
    /// asked for before that, or all of them while frames are held.
    #[allow(clippy::too_many_arguments)]
    pub fn submit(
        &mut self,
        eyes: &[EyeSource],
        views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)],
        quads: &[(EyeSource, crate::shared::QuadMeta)],
        depths: &[(usize, EyeSource, crate::shared::DepthInfo)],
        blend: crate::shared::FrameBlend,
        frame: u64,
        started: i64,
    ) {
        // Captures while frames are held come between frames: keep this
        // frame's picture unless the window has it (crate::headset answers).
        let keep = !self.shared.window_sees.load(std::sync::atomic::Ordering::SeqCst) && self.shared.may_hold();
        let wanted = keep || self.shared.eye_requests.any(self.shared.answers_until(started));
        let shown = self.show(eyes, views, quads, depths, blend, frame, started, wanted);
        let picture = shown.unwrap_or_else(|why| {
            self.shared.slot.lock().unwrap().blank(started, &why);
            Some(Err(why))
        });
        self.shared.frame_ended(started, picture.map(|p| (p.clone(), p)), true, false);
    }

    /// The frame into the shared textures; the eyes' picture if it is `wanted`.
    #[allow(clippy::too_many_arguments)]
    fn show(
        &mut self,
        eyes: &[EyeSource],
        views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)],
        quads: &[(EyeSource, crate::shared::QuadMeta)],
        depths: &[(usize, EyeSource, crate::shared::DepthInfo)],
        blend: crate::shared::FrameBlend,
        frame: u64,
        started: i64,
        wanted: bool,
    ) -> Result<Option<Picture>, String> {
        // A Vulkan or D3D12 app: its images go into their proxies first (on
        // its queue; this context waits for that), and the proxies are free
        // again once the copies below are done. An OpenGL app's go in here,
        // in its context, under the interop lock.
        let all: Vec<&EyeSource> =
            eyes.iter().chain(quads.iter().map(|q| &q.0)).chain(depths.iter().map(|d| &d.1)).collect();
        let read = self.vk.as_mut().map_or(Ok(None), |b| b.copy(&all))?;
        let read12 = self.d12.as_mut().map_or(Ok(None), |b| b.copy(&all))?;
        if let Some(b) = self.gl.as_mut() {
            b.copy(&all, &self.context)?;
        }
        let shown = self.submit_frame(eyes, views, quads, depths, blend, frame, started, wanted);
        if let (Some(v), Some(b)) = (read, self.vk.as_mut()) {
            b.read_done(v);
        }
        if let (Some(v), Some(b)) = (read12, self.d12.as_mut()) {
            b.read_done(v);
        }
        shown
    }

    #[allow(clippy::too_many_arguments)]
    fn submit_frame(
        &mut self,
        eyes: &[EyeSource],
        views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)],
        quads: &[(EyeSource, crate::shared::QuadMeta)],
        depths: &[(usize, EyeSource, crate::shared::DepthInfo)],
        blend: crate::shared::FrameBlend,
        frame: u64,
        started: i64,
        wanted: bool,
    ) -> Result<Option<Picture>, String> {
        let blank = eyes.is_empty();
        // Quad views: the focus views go round a ring of their own.
        let (eyes, focus) = eyes.split_at(eyes.len().min(2));
        let (views, focus_views) = views.split_at(views.len().min(2));
        let (eye_w, eye_h, format) = match (eyes.first(), &self.compositor) {
            (Some(first), _) => (
                eyes.iter().map(|e| e.rect.extent.width.max(1) as u32).max().unwrap(),
                eyes.iter().map(|e| e.rect.extent.height.max(1) as u32).max().unwrap(),
                first.format,
            ),
            (None, Some(c)) => (c.ring.w / 2, c.ring.h, c.ring.format),
            // Nothing shown yet, and nothing to show.
            (None, None) if quads.is_empty() => return Err(NO_PROJECTION.into()),
            (None, None) => {
                let d = crate::headset::device();
                (d.eye_width, d.eye_height, COLOR_FORMATS[0])
            }
        };
        self.ensure_compositor(eye_w, eye_h, format)?;
        // Only the window reads the rest: nothing of it without sharing.
        let sharing = self.compositor.as_ref().is_some_and(|c| c.fence.is_some());
        let (focus, quads, depths) = if sharing { (focus, quads, depths) } else { (&[][..], &[][..], &[][..]) };
        let flipped = self.depth_flipped();
        let drawn = |src: &EyeSource| depth_drawn(src.format, src.sample_count, flipped ^ src.flip);
        // Depth rings: typeless textures the size of the app's whole depth
        // image (a depth copy must take the whole subresource).
        // MSAA depth images: sample 0 drawn into R32_FLOAT rings instead.
        self.depth_rings.resize_with(self.depth_rings.len().max(depths.len()), || None);
        for (i, (_, src, _)) in depths.iter().enumerate() {
            let Some((typeless, _)) = depth_formats(src.format) else { continue };
            let (ring_format, bind) =
                if drawn(src) { (DXGI_FORMAT_R32_FLOAT, D3D11_BIND_RENDER_TARGET.0 as u32) } else { (typeless, 0) };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.texture.GetDesc(&mut desc) };
            let ring = self.depth_rings[i].take();
            self.depth_rings[i] = self.window_ring(ring, (desc.Width, desc.Height, ring_format), bind, "depth buffer");
        }
        // Quad rings follow their layers' sizes and formats. A cube layer's
        // six faces go side by side in one texture, +X -X +Y -Y +Z -Z.
        let faces = |m: &crate::shared::QuadMeta| if matches!(m.shape, crate::shared::Shape::Cube) { 6 } else { 1 };
        self.quad_rings.resize_with(self.quad_rings.len().max(quads.len()), || None);
        for (i, (src, meta)) in quads.iter().enumerate() {
            let w = src.rect.extent.width.max(1) as u32 * faces(meta);
            let h = src.rect.extent.height.max(1) as u32;
            let ring = self.quad_rings[i].take();
            self.quad_rings[i] = self.window_ring(ring, (w, h, src.format), 0, "quad layer");
        }
        // The focus views' ring: both side by side, each as wide as the wider.
        let focus_size = (!focus.is_empty()).then(|| {
            let w = focus.iter().map(|e| e.rect.extent.width.max(1) as u32).max().unwrap();
            let h = focus.iter().map(|e| e.rect.extent.height.max(1) as u32).max().unwrap();
            (w, h)
        });
        if let Some((w, h)) = focus_size {
            let ring = self.focus_ring.take();
            self.focus_ring = self.window_ring(ring, (w * 2, h, focus[0].format), 0, "focus views");
        }
        // MSAA colour images resolve first; everything below copies from these.
        let eye_src: Vec<(ID3D11Texture2D, u32)> =
            eyes.iter().enumerate().map(|(i, e)| self.single_sample(i, e).ok_or("no texture to resolve an MSAA eye into")).collect::<Result<_, _>>()?;
        let quad_src: Vec<Option<(ID3D11Texture2D, u32)>> =
            quads.iter().enumerate().map(|(i, (e, _))| self.single_sample(2 + i, e)).collect();
        // (Quad layers take slots 2..10.)
        let focus_src: Vec<Option<(ID3D11Texture2D, u32)>> =
            focus.iter().enumerate().map(|(i, e)| self.single_sample(10 + i, e)).collect();
        let k = self.compositor.as_ref().unwrap().next;
        // MSAA depth: sample 0 into this frame's ring texture.
        let mut resolved_depth = vec![false; depths.len()];
        for (i, (_, src, _)) in depths.iter().enumerate() {
            if drawn(src) {
                if let Some(Some(r)) = self.depth_rings.get(i) {
                    let dst = r.texs[k].clone();
                    // Both eyes in one array image: copied once.
                    let first = depths.iter().position(|(_, s, _)| s.texture == src.texture && drawn(s)).unwrap_or(i);
                    resolved_depth[i] = self.resolve_depth(first, first == i || !resolved_depth[first], src, &dst).is_some();
                }
            }
        }
        let c = self.compositor.as_mut().unwrap();
        let mut picture = None;
        unsafe {
            // What the copies below do not cover is empty, not an older frame's.
            let covered = |e: &EyeSource| (e.rect.extent.width, e.rect.extent.height, e.format) == (eye_w as i32, eye_h as i32, format);
            if eyes.len() < 2 || !eyes.iter().all(covered) {
                let mut rtv = None;
                self.device.CreateRenderTargetView(&c.ring.texs[k], None, Some(&mut rtv)).map_err(|e| format!("clearing the eyes: {e:?}"))?;
                self.context.ClearRenderTargetView(&rtv.unwrap(), &[0.0; 4]);
            }
            for (i, (e, (tex, sub))) in eyes.iter().zip(&eye_src).enumerate() {
                if e.format == format {
                    copy_rect(&self.context, &c.ring.texs[k], i as u32 * eye_w, tex, *sub, e.rect, e.flip);
                }
            }
            if let (Some(ring), Some((fw, _))) = (&self.focus_ring, focus_size) {
                for (i, e) in focus.iter().enumerate() {
                    if e.format != ring.format {
                        continue;
                    }
                    let Some(Some((tex, sub))) = focus_src.get(i) else { continue };
                    copy_rect(&self.context, &ring.texs[k], i as u32 * fw, tex, *sub, e.rect, e.flip);
                }
            }
            for (i, (src, meta)) in quads.iter().enumerate() {
                let (Some(Some((tex, sub))), Some(ring)) = (quad_src.get(i), &self.quad_rings[i]) else { continue };
                for f in 0..faces(meta) {
                let r = src.rect;
                let b = D3D11_BOX {
                    left: r.offset.x.max(0) as u32,
                    top: r.offset.y.max(0) as u32,
                    front: 0,
                    right: (r.offset.x + r.extent.width) as u32,
                    bottom: (r.offset.y + r.extent.height) as u32,
                    back: 1,
                };
                self.context.CopySubresourceRegion(
                    &ring.texs[k],
                    0,
                    f * r.extent.width as u32,
                    0,
                    0,
                    tex,
                    sub + f * src.mips,
                    Some(&b),
                );
                }
            }
            for (i, (_, src, _)) in depths.iter().enumerate() {
                if let Some(Some(r)) = self.depth_rings.get(i) {
                    if !drawn(src) && depth_formats(src.format).is_some() {
                        // (MSAA and D32S8 ones were drawn in above.)
                        self.context.CopySubresourceRegion(&r.texs[k], 0, 0, 0, 0, &src.texture, src.subresource, None);
                    }
                }
            }
            if let Some((path, at)) = &self.capture {
                static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                // Once per process: the first session's frame is the one tests check.
                if frame == *at && !blank && !TAKEN.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let written = read_image(&self.device, &self.context, &c.ring.texs[k])
                        .and_then(|i| crate::log::write_bmp(path, i.width, i.height, &i.bgra).map_err(|e| e.to_string()));
                    match written {
                        Ok(()) => xlog!("captured frame {frame} to {}", path.display()),
                        Err(e) => xlog!("capture failed: {e}"),
                    }
                }
            }
            // The control API's captures: this frame's eyes, side by side.
            if wanted {
                picture = Some(if blank { Err(NO_PROJECTION.into()) } else { read_image(&self.device, &self.context, &c.ring.texs[k]) });
            }
            self.value += 1;
            if let Some(f) = &c.fence {
                let _ = f.ctx4.Signal(&f.fence, self.value);
            }
            // Submit now so the window's GPU wait on this value is not left
            // waiting for the app's next flush.
            self.context.Flush();
        }
        c.next = (k + 1) % RING;
        let mut slot = self.shared.slot.lock().unwrap();
        slot.latest = k;
        slot.latest_value = if sharing { self.value } else { 0 };
        slot.frames += !blank as u64;
        slot.started = started;
        slot.no_picture = blank.then(|| NO_PROJECTION.into());
        slot.views = views.to_vec();
        slot.blend = blend;
        slot.focus = match (&self.focus_ring, focus_size) {
            (Some(r), Some((w, h)))
                if focus.len() == 2 && focus_views.len() == 2 && focus_src.iter().all(Option::is_some) && focus[1].format == r.format =>
            {
                Some(FocusSlot {
                    handles: r.slot_handles(),
                    generation: r.generation,
                    eye_w: w,
                    eye_h: h,
                    views: focus_views.to_vec(),
                })
            }
            _ => None,
        };
        slot.quads = quads
            .iter()
            .enumerate()
            .filter_map(|(i, (_, meta))| {
                quad_src[i].as_ref()?;
                let r = self.quad_rings[i].as_ref()?;
                Some(QuadSlot { handles: r.slot_handles(), generation: r.generation, meta: *meta })
            })
            .collect();
        slot.depth = depths
            .iter()
            .enumerate()
            .filter_map(|(i, (eye, src, info))| {
                let r = self.depth_rings.get(i)?.as_ref()?;
                let (_, read) = depth_formats(src.format)?;
                let msaa = drawn(src);
                (!msaa || resolved_depth[i]).then(|| DepthSlot {
                    eye: *eye,
                    handles: r.slot_handles(),
                    generation: r.generation,
                    srv_format: if msaa { DXGI_FORMAT_R32_FLOAT.0 } else { read.0 },
                    // (Turned over: the whole image was, so the rectangle moved.)
                    rect: turned_rect(
                        [src.rect.offset.x, src.rect.offset.y, src.rect.extent.width, src.rect.extent.height],
                        r.h as i32,
                        flipped ^ src.flip,
                    ),
                    info: *info,
                })
            })
            .collect();
        drop(slot);
        self.retired.clear();
        Ok(picture)
    }
}

/// A texture (8-bit RGBA or BGRA, or half floats) read back, rows top down (B, G, R, 255).
unsafe fn read_image(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    tex: &ID3D11Texture2D,
) -> Result<crate::shared::Image, String> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    tex.GetDesc(&mut desc);
    let texels = match desc.Format {
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Texels::Bgra8,
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Texels::Rgba8,
        DXGI_FORMAT_R16G16B16A16_FLOAT => Texels::RgbaF16,
        f => return Err(format!("format {} not capturable", f.0)),
    };
    let sdesc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
        ..desc
    };
    let mut staging = None;
    device.CreateTexture2D(&sdesc, None, Some(&mut staging)).map_err(|e| e.to_string())?;
    let staging = staging.unwrap();
    context.CopyResource(&staging, tex);
    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
    context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).map_err(|e| e.to_string())?;
    let (w, h) = (desc.Width as usize, desc.Height as usize);
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * texels.size());
        px.extend(texels.bgra(row));
    }
    context.Unmap(&staging, 0);
    Ok(crate::shared::Image { width: w as u32, height: h as u32, bgra: px })
}
