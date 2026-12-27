//! Vulkan side: XR_KHR_vulkan_enable2, where the runtime creates the app's
//! VkInstance and VkDevice, and XR_KHR_vulkan_enable (v1), where the app
//! creates them with the extensions listed here. Swapchain images are made
//! on the app's device. On Linux this is the whole backend (it can read a
//! submitted frame back for tests, `XRMIMIC_CAPTURE`); on Windows
//! crate::vkd3d takes the frames on to the D3D11 hub.
#![cfg_attr(windows, allow(dead_code))]

use crate::shared::{Mutex, Shared};
use crate::xlog;
use ash::vk;
use ash::vk::Handle as _;
use openxr_sys as xr;
use std::ffi::{c_void, CStr};
use std::sync::Arc;

// The frame hub: frames into exportable images for the headset window.
#[cfg(target_os = "linux")]
pub mod hub;
#[cfg(all(test, target_os = "linux"))]
mod tests;

/// The extensions this backend adds (Linux; on Windows d3d.rs lists them).
pub const EXTENSIONS: &[(&str, u32)] = &[
    ("XR_KHR_vulkan_enable", 8),
    ("XR_KHR_vulkan_enable2", 2),
    // Formats a swapchain's images will be viewed as (mutable images).
    ("XR_KHR_vulkan_swapchain_format_list", 4),
    ("XR_KHR_convert_timespec_time", 1),
];

/// XR_KHR_vulkan_enable: what the app must enable on the instance and device
/// it creates (Windows: sharing frames with the D3D11 hub).
#[cfg(windows)]
const V1_INSTANCE_EXTENSIONS: &str =
    "VK_KHR_external_memory_capabilities VK_KHR_external_semaphore_capabilities VK_KHR_get_physical_device_properties2";
/// The one without which no frame can be shared.
#[cfg(windows)]
const SHARING_EXTENSION: &str = "VK_KHR_external_memory_win32";
#[cfg(windows)]
const V1_DEVICE_EXTENSIONS: &str = "VK_KHR_external_memory VK_KHR_external_memory_win32 VK_KHR_external_semaphore \
     VK_KHR_external_semaphore_win32 VK_KHR_dedicated_allocation VK_KHR_get_memory_requirements2";
// Linux: sharing frames with the window by file descriptor.
#[cfg(target_os = "linux")]
const V1_INSTANCE_EXTENSIONS: &str =
    "VK_KHR_external_memory_capabilities VK_KHR_external_semaphore_capabilities VK_KHR_get_physical_device_properties2";
#[cfg(target_os = "linux")]
const SHARING_EXTENSION: &str = "VK_KHR_external_memory_fd";
#[cfg(target_os = "linux")]
const V1_DEVICE_EXTENSIONS: &str = "VK_KHR_external_memory VK_KHR_external_memory_fd VK_KHR_external_semaphore \
     VK_KHR_external_semaphore_fd VK_KHR_dedicated_allocation VK_KHR_get_memory_requirements2";
#[cfg(not(any(windows, target_os = "linux")))]
const V1_INSTANCE_EXTENSIONS: &str = "";
#[cfg(not(any(windows, target_os = "linux")))]
const SHARING_EXTENSION: &str = "";
#[cfg(not(any(windows, target_os = "linux")))]
const V1_DEVICE_EXTENSIONS: &str = "";

/// Formats offered to apps, preferred first (Chrome takes the first of
/// BGRA sRGB, BGRA, RGBA sRGB, RGBA that it finds).
#[cfg(not(windows))]
const COLOR_FORMATS: &[vk::Format] = &[
    vk::Format::B8G8R8A8_SRGB,
    vk::Format::B8G8R8A8_UNORM,
    vk::Format::R8G8B8A8_SRGB,
    vk::Format::R8G8B8A8_UNORM,
];
#[cfg(not(windows))]
const DEPTH_FORMATS: &[vk::Format] =
    &[vk::Format::D24_UNORM_S8_UINT, vk::Format::D32_SFLOAT, vk::Format::D16_UNORM, vk::Format::D32_SFLOAT_S8_UINT];
// Windows: the formats crate::vkd3d has proxies for.
#[cfg(windows)]
const COLOR_FORMATS: &[vk::Format] = &[
    vk::Format::B8G8R8A8_SRGB,
    vk::Format::B8G8R8A8_UNORM,
    vk::Format::R8G8B8A8_SRGB,
    vk::Format::R8G8B8A8_UNORM,
    vk::Format::R16G16B16A16_SFLOAT,
];
#[cfg(windows)]
const DEPTH_FORMATS: &[vk::Format] = &[vk::Format::D32_SFLOAT, vk::Format::D16_UNORM, vk::Format::D32_SFLOAT_S8_UINT];

fn has_stencil(f: vk::Format) -> bool {
    matches!(f, vk::Format::D24_UNORM_S8_UINT | vk::Format::D32_SFLOAT_S8_UINT)
}

pub fn swapchain_formats() -> Vec<i64> {
    COLOR_FORMATS.iter().chain(DEPTH_FORMATS.iter()).map(|f| f.as_raw() as i64).collect()
}

fn is_depth(f: vk::Format) -> bool {
    DEPTH_FORMATS.contains(&f)
}

/// Bytes per texel of the colour formats a format list may name (views of
/// one size class are compatible); None for others.
fn texel_bytes(f: vk::Format) -> Option<u32> {
    use vk::Format as F;
    match f {
        F::R8G8B8A8_UNORM | F::R8G8B8A8_SRGB | F::R8G8B8A8_SNORM | F::R8G8B8A8_UINT | F::R8G8B8A8_SINT
        | F::B8G8R8A8_UNORM | F::B8G8R8A8_SRGB | F::B8G8R8A8_SNORM | F::B8G8R8A8_UINT | F::B8G8R8A8_SINT
        | F::A2B10G10R10_UNORM_PACK32 | F::R32_SFLOAT | F::R32_UINT | F::R32_SINT => Some(4),
        F::R16G16B16A16_SFLOAT | F::R16G16B16A16_UNORM | F::R16G16B16A16_UINT | F::R16G16B16A16_SINT
        | F::R32G32_SFLOAT | F::R32G32_UINT => Some(8),
        _ => None,
    }
}

/// XrVulkanSwapchainFormatListCreateInfoKHR on xrCreateSwapchain's chain.
unsafe fn format_list(next: *const c_void) -> Vec<vk::Format> {
    let l = crate::api::find_in_chain(next, xr::StructureType::VULKAN_SWAPCHAIN_FORMAT_LIST_CREATE_INFO_KHR)
        as *const xr::VulkanSwapchainFormatListCreateInfoKHR;
    if l.is_null() || (*l).view_format_count == 0 || (*l).view_formats.is_null() {
        return Vec::new();
    }
    std::slice::from_raw_parts((*l).view_formats, (*l).view_format_count as usize)
        .iter()
        .map(|f| vk::Format::from_raw(*f as i32))
        .collect()
}

/// One of the hub's shared images as the window sees it: a file descriptor
/// of its memory (the runtime's; an import takes a dup() of it) and what an
/// importer needs to make the image again.
#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Handle {
    pub fd: i32,
    pub width: u32,
    pub height: u32,
    /// The VkFormat.
    pub format: i32,
    /// Bytes of its dedicated allocation, and its memory type index.
    pub size: u64,
    pub memory_type: u32,
}

/// What the runtime and the window thread exchange about frames (the twin
/// of crate::d3d's): file descriptors instead of NT handles, Vulkan formats
/// instead of DXGI ones.
#[cfg(not(windows))]
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)] // what the window reads (crate::canvas)
pub struct Slot {
    /// The ring of side-by-side images, and the timeline semaphore signalled
    /// after each copy (-1: none, the copies were waited for on the CPU).
    pub handles: Vec<Handle>,
    pub fence: i32,
    /// Ring slot holding the newest frame, and the semaphore value that marks it done.
    pub latest: usize,
    pub latest_value: u64,
    pub generation: u64,
    pub eye_w: u32,
    pub eye_h: u32,
    /// The VkFormat of the eyes' ring.
    pub format: i32,
    /// Frames submitted so far.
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
    pub focus: Option<FocusSlot>,
    /// When the newest frame started (its xrWaitFrame, crate::time), and why
    /// it has no eyes to capture, if it has none.
    pub started: i64,
    pub no_picture: Option<String>,
    /// The app's GPU (VkPhysicalDeviceIDProperties::deviceUUID): the window
    /// opens its own device on it.
    pub uuid: [u8; 16],
    /// The queue families the images are shared across (CONCURRENT; empty:
    /// EXCLUSIVE), the ones a compushady device on that GPU uses.
    pub families: Vec<u32>,
}

/// The focus views of a quad-views frame: their own ring (same ring index
/// and semaphore as the eyes), left then right side by side, each `eye_w` x
/// `eye_h`, with their poses (STAGE) and fields of view.
#[cfg(not(windows))]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)] // what the window reads (crate::canvas)
pub struct FocusSlot {
    pub handles: Vec<Handle>,
    pub generation: u64,
    pub eye_w: u32,
    pub eye_h: u32,
    pub views: Vec<(xrmimic_core::math::Pose, xrmimic_core::math::Fov)>,
}

/// One eye's depth buffer: a ring of float (or unorm) images of the app's
/// whole depth image, the VkFormat to read them as, the eye's rectangle in
/// them (x, y, w, h) and how to read the values.
#[cfg(not(windows))]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DepthSlot {
    pub eye: usize,
    pub handles: Vec<Handle>,
    pub generation: u64,
    pub srv_format: i32,
    pub rect: [i32; 4],
    pub info: crate::shared::DepthInfo,
}

/// One quad layer: its own ring (same ring index and semaphore as the eyes)
/// and where to draw it.
#[cfg(not(windows))]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct QuadSlot {
    pub handles: Vec<Handle>,
    pub generation: u64,
    pub meta: crate::shared::QuadMeta,
}

#[cfg(not(windows))]
impl Slot {
    /// Each file descriptor the slot names, with the generation of the ring
    /// it belongs to (the semaphore's goes with the eyes'), always in the
    /// same order: what xrmimic-server is sent (crate::pipe::unix).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn each_fd(&mut self, mut f: impl FnMut(u64, &mut i32)) {
        let ring = |generation: u64, handles: &mut [Handle], f: &mut dyn FnMut(u64, &mut i32)| {
            if generation != 0 {
                for h in handles.iter_mut().filter(|h| h.fd >= 0) {
                    f(generation, &mut h.fd);
                }
            }
        };
        ring(self.generation, &mut self.handles, &mut f);
        if self.generation != 0 && self.fence >= 0 {
            f(self.generation, &mut self.fence);
        }
        for q in self.quads.iter_mut() {
            ring(q.generation, &mut q.handles, &mut f);
        }
        for d in self.depth.iter_mut() {
            ring(d.generation, &mut d.handles, &mut f);
        }
        if let Some(fs) = self.focus.as_mut() {
            ring(fs.generation, &mut fs.handles, &mut f);
        }
    }
}

/// The app's vkGetInstanceProcAddr and the instance created for it, and the
/// device the runtime created (xrCreateVulkanDeviceKHR; null for v1 apps,
/// which create their own).
struct Globals {
    gipa: Option<vk::PFN_vkGetInstanceProcAddr>,
    instance: vk::Instance,
    device: vk::Device,
    /// Timeline semaphores were asked for in `device`.
    timeline: bool,
}

static GLOBALS: Mutex<Globals> =
    Mutex::new(Globals { gipa: None, instance: vk::Instance::null(), device: vk::Device::null(), timeline: false });

/// Tests: sessions made while the guard lives go through `f` (every test of
/// this process shares GLOBALS).
#[cfg(all(test, target_os = "linux"))]
pub fn test_gipa(f: vk::PFN_vkGetInstanceProcAddr) -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    GLOBALS.lock().unwrap().gipa = Some(f);
    one
}

/// `device` came from xrCreateVulkanDeviceKHR with timeline semaphores asked
/// for. It has them only if the app's vkCreateDevice used the create info
/// (Unity's may not): crate::vkd3d looks for the extensions too.
pub(crate) fn asked_timeline(device: vk::Device) -> bool {
    let g = GLOBALS.lock().unwrap();
    !device.is_null() && g.device == device && g.timeline
}

fn entry(gipa: Option<vk::PFN_vkGetInstanceProcAddr>) -> Option<ash::Entry> {
    match gipa {
        Some(f) => Some(unsafe { ash::Entry::from_static_fn(ash::StaticFn { get_instance_proc_addr: f }) }),
        None => unsafe { ash::Entry::load().ok() },
    }
}

fn xr_gipa(f: Option<xr::platform::VkGetInstanceProcAddr>) -> Option<vk::PFN_vkGetInstanceProcAddr> {
    f.map(|f| unsafe { std::mem::transmute::<xr::platform::VkGetInstanceProcAddr, vk::PFN_vkGetInstanceProcAddr>(f) })
}

/// Entry points of this backend's extensions.
pub fn lookup(name: &str) -> Option<xr::pfn::VoidFunction> {
    use std::mem::transmute as t;
    unsafe {
        Some(match name {
            "xrGetVulkanGraphicsRequirements2KHR" | "xrGetVulkanGraphicsRequirementsKHR" => {
                t(requirements as xr::pfn::GetVulkanGraphicsRequirements2KHR)
            }
            "xrCreateVulkanInstanceKHR" => t(create_instance as xr::pfn::CreateVulkanInstanceKHR),
            "xrGetVulkanGraphicsDevice2KHR" => t(graphics_device as xr::pfn::GetVulkanGraphicsDevice2KHR),
            "xrCreateVulkanDeviceKHR" => t(create_device as xr::pfn::CreateVulkanDeviceKHR),
            "xrGetVulkanInstanceExtensionsKHR" => t(instance_extensions as xr::pfn::GetVulkanInstanceExtensionsKHR),
            "xrGetVulkanDeviceExtensionsKHR" => t(device_extensions as xr::pfn::GetVulkanDeviceExtensionsKHR),
            "xrGetVulkanGraphicsDeviceKHR" => t(graphics_device_v1 as xr::pfn::GetVulkanGraphicsDeviceKHR),
            #[cfg(unix)]
            "xrConvertTimespecTimeToTimeKHR" => t(timespec_to_time as xr::pfn::ConvertTimespecTimeToTimeKHR),
            #[cfg(unix)]
            "xrConvertTimeToTimespecTimeKHR" => t(time_to_timespec as xr::pfn::ConvertTimeToTimespecTimeKHR),
            _ => return None,
        })
    }
}

// XR_KHR_convert_timespec_time: CLOCK_MONOTONIC and XrTime (see crate::time).
#[cfg(unix)]
unsafe extern "system" fn timespec_to_time(
    _instance: xr::Instance,
    ts: *const libc::timespec,
    out: *mut xr::Time,
) -> xr::Result {
    crate::traced!("xrConvertTimespecTimeToTimeKHR", [_instance], || {
        crate::needs!(ts, out);
        let ts = &*ts;
        *out = xr::Time::from_nanos(crate::time::to_xr(ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64));
        xr::Result::SUCCESS
    })
}

#[cfg(unix)]
unsafe extern "system" fn time_to_timespec(
    _instance: xr::Instance,
    t: xr::Time,
    out: *mut libc::timespec,
) -> xr::Result {
    crate::traced!("xrConvertTimeToTimespecTimeKHR", [_instance, t], || {
        crate::needs!(out);
        if t.as_nanos() <= 0 {
            return xr::Result::ERROR_TIME_INVALID;
        }
        let ns = crate::time::to_clock(t.as_nanos());
        (*out).tv_sec = ns.div_euclid(1_000_000_000) as _;
        (*out).tv_nsec = ns.rem_euclid(1_000_000_000) as _;
        xr::Result::SUCCESS
    })
}

unsafe extern "system" fn requirements(
    instance: xr::Instance,
    system: xr::SystemId,
    req: *mut xr::GraphicsRequirementsVulkanKHR,
) -> xr::Result {
    crate::traced!("xrGetVulkanGraphicsRequirements2KHR", [instance, system, req], || {
        crate::needs!(req);
        if let Some(e) = crate::api::check_requirements(instance, system) {
            return e;
        }
        // XR_TYPE_GRAPHICS_REQUIREMENTS_VULKAN_KHR (v1) and ..._VULKAN2_KHR are one value.
        if (*req).ty != xr::StructureType::GRAPHICS_REQUIREMENTS_VULKAN_KHR {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        (*req).min_api_version_supported = xr::Version::new(1, 1, 0);
        (*req).max_api_version_supported = xr::Version::new(1, 4, 0);
        xr::Result::SUCCESS
    })
}

/// A space-separated extension list, two-call idiom (the count includes the NUL).
unsafe fn write_list(list: &str, capacity: u32, count: *mut u32, buffer: *mut std::ffi::c_char) -> xr::Result {
    let bytes: Vec<std::ffi::c_char> = list.bytes().chain(std::iter::once(0)).map(|b| b as std::ffi::c_char).collect();
    crate::api::fill(capacity, count, buffer, &bytes)
}

unsafe extern "system" fn instance_extensions(
    instance: xr::Instance,
    system: xr::SystemId,
    capacity: u32,
    count: *mut u32,
    buffer: *mut std::ffi::c_char,
) -> xr::Result {
    crate::traced!("xrGetVulkanInstanceExtensionsKHR", [instance, system, capacity, count, buffer], || {
        if let Some(e) = crate::api::check_system(instance, system) {
            return e;
        }
        write_list(V1_INSTANCE_EXTENSIONS, capacity, count, buffer)
    })
}

unsafe extern "system" fn device_extensions(
    instance: xr::Instance,
    system: xr::SystemId,
    capacity: u32,
    count: *mut u32,
    buffer: *mut std::ffi::c_char,
) -> xr::Result {
    crate::traced!("xrGetVulkanDeviceExtensionsKHR", [instance, system, capacity, count, buffer], || {
        if let Some(e) = crate::api::check_system(instance, system) {
            return e;
        }
        write_list(V1_DEVICE_EXTENSIONS, capacity, count, buffer)
    })
}

unsafe extern "system" fn create_instance(
    instance: xr::Instance,
    info: *const xr::VulkanInstanceCreateInfoKHR,
    out: *mut xr::platform::VkInstance,
    vk_result: *mut xr::platform::VkResult,
) -> xr::Result {
    crate::traced!("xrCreateVulkanInstanceKHR", [instance, info, out, vk_result], || {
        crate::needs!(info, out, vk_result, (*info).vulkan_create_info);
        if let Some(e) = crate::api::check_system(instance, (*info).system_id) {
            return e;
        }
        let info = &*info;
        let Some(gipa) = xr_gipa(info.pfn_get_instance_proc_addr) else {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        };
        let Some(f) = gipa(vk::Instance::null(), c"vkCreateInstance".as_ptr()) else {
            return xr::Result::ERROR_RUNTIME_FAILURE;
        };
        let create: vk::PFN_vkCreateInstance = std::mem::transmute(f);
        let ci = &*(info.vulkan_create_info as *const vk::InstanceCreateInfo);
        let exts: Vec<String> = (0..ci.enabled_extension_count as usize)
            .map(|i| CStr::from_ptr(*ci.pp_enabled_extension_names.add(i)).to_string_lossy().into_owned())
            .collect();
        let api = if ci.p_application_info.is_null() { 0 } else { (*ci.p_application_info).api_version };
        let mut inst = vk::Instance::null();
        let r = create(ci, info.vulkan_allocator as *const vk::AllocationCallbacks, &mut inst);
        xlog!(
            "vkCreateInstance for the app: api {}.{}, extensions {exts:?} -> {r:?}",
            vk::api_version_major(api),
            vk::api_version_minor(api)
        );
        *vk_result = r.as_raw();
        *out = inst.as_raw() as *const c_void;
        let mut g = GLOBALS.lock().unwrap();
        g.gipa = Some(gipa);
        g.instance = inst;
        xr::Result::SUCCESS
    })
}

/// The GPU to run on: `XRMIMIC_VK_DEVICE` (part of its name) or the first
/// discrete one, never a CPU device if a GPU exists.
unsafe fn pick_physical_device(inst: &ash::Instance) -> Option<vk::PhysicalDevice> {
    let devices = inst.enumerate_physical_devices().ok()?;
    let want = std::env::var("XRMIMIC_VK_DEVICE").ok();
    let rank = |t: vk::PhysicalDeviceType| match t {
        vk::PhysicalDeviceType::DISCRETE_GPU => 0,
        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
        vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
        vk::PhysicalDeviceType::CPU => 4,
        _ => 3,
    };
    // Windows: the adapter D3D11 apps are told to use, so the window and the
    // app share a GPU.
    #[cfg(windows)]
    if want.is_none() {
        if let Some(luid) = crate::d3d::default_adapter_luid() {
            for &d in &devices {
                let mut id = vk::PhysicalDeviceIDProperties::default();
                let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
                inst.get_physical_device_properties2(d, &mut p2);
                let l = id.device_luid;
                if id.device_luid_valid != 0
                    && u32::from_le_bytes(l[0..4].try_into().unwrap()) == luid.LowPart
                    && i32::from_le_bytes(l[4..8].try_into().unwrap()) == luid.HighPart
                {
                    let p = inst.get_physical_device_properties(d);
                    xlog!("Vulkan device for the app: {} (the D3D11 adapter)", CStr::from_ptr(p.device_name.as_ptr()).to_string_lossy());
                    return Some(d);
                }
            }
        }
    }
    let mut best: Option<(i32, vk::PhysicalDevice, String)> = None;
    for d in devices {
        let p = inst.get_physical_device_properties(d);
        let name = CStr::from_ptr(p.device_name.as_ptr()).to_string_lossy().into_owned();
        let r = if want.as_ref().is_some_and(|w| name.contains(w.as_str())) { -1 } else { rank(p.device_type) };
        if best.as_ref().is_none_or(|(br, _, _)| r < *br) {
            best = Some((r, d, name));
        }
    }
    let (_, d, name) = best?;
    xlog!("Vulkan device for the app: {name}");
    Some(d)
}

unsafe extern "system" fn graphics_device(
    instance: xr::Instance,
    info: *const xr::VulkanGraphicsDeviceGetInfoKHR,
    out: *mut xr::platform::VkPhysicalDevice,
) -> xr::Result {
    crate::traced!("xrGetVulkanGraphicsDevice2KHR", [instance, info, out], || {
        crate::needs!(info, out);
        if let Some(e) = crate::api::check_system(instance, (*info).system_id) {
            return e;
        }
        physical_device_for(vk::Instance::from_raw((*info).vulkan_instance as u64), out)
    })
}

/// XR_KHR_vulkan_enable: the GPU for the app's own VkInstance.
unsafe extern "system" fn graphics_device_v1(
    instance: xr::Instance,
    system: xr::SystemId,
    vk_instance: xr::platform::VkInstance,
    out: *mut xr::platform::VkPhysicalDevice,
) -> xr::Result {
    crate::traced!("xrGetVulkanGraphicsDeviceKHR", [instance, system, out], || {
        if let Some(e) = crate::api::check_system(instance, system) {
            return e;
        }
        if vk_instance.is_null() || out.is_null() {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        physical_device_for(vk::Instance::from_raw(vk_instance as u64), out)
    })
}

unsafe fn physical_device_for(vk_instance: vk::Instance, out: *mut xr::platform::VkPhysicalDevice) -> xr::Result {
    // v1 apps make their instance themselves: no gipa of theirs is known,
    // so the Vulkan loader's is used.
    let gipa = GLOBALS.lock().unwrap().gipa;
    let Some(entry) = entry(gipa) else {
        return xr::Result::ERROR_RUNTIME_FAILURE;
    };
    let inst = ash::Instance::load(entry.static_fn(), vk_instance);
    match pick_physical_device(&inst) {
        Some(d) => {
            *out = d.as_raw() as *const c_void;
            xr::Result::SUCCESS
        }
        None => xr::Result::ERROR_RUNTIME_FAILURE,
    }
}

unsafe extern "system" fn create_device(
    instance: xr::Instance,
    info: *const xr::VulkanDeviceCreateInfoKHR,
    out: *mut xr::platform::VkDevice,
    vk_result: *mut xr::platform::VkResult,
) -> xr::Result {
    crate::traced!("xrCreateVulkanDeviceKHR", [instance, info, out, vk_result], || {
        crate::needs!(info, out, vk_result, (*info).vulkan_create_info);
        if let Some(e) = crate::api::check_system(instance, (*info).system_id) {
            return e;
        }
        let info = &*info;
        let (gipa, vk_instance) = {
            let g = GLOBALS.lock().unwrap();
            (xr_gipa(info.pfn_get_instance_proc_addr).or(g.gipa), g.instance)
        };
        let Some(gipa) = gipa else {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        };
        let Some(f) = gipa(vk_instance, c"vkCreateDevice".as_ptr()) else {
            return xr::Result::ERROR_RUNTIME_FAILURE;
        };
        let create: vk::PFN_vkCreateDevice = std::mem::transmute(f);
        let ci = &*(info.vulkan_create_info as *const vk::DeviceCreateInfo);
        let exts: Vec<String> = (0..ci.enabled_extension_count as usize)
            .map(|i| CStr::from_ptr(*ci.pp_enabled_extension_names.add(i)).to_string_lossy().into_owned())
            .collect();
        // What sharing frames takes (with the D3D11 hub; on Linux with the
        // window, when there may be one), where the GPU has it.
        #[cfg(target_os = "linux")]
        let share = hub::wanted();
        #[cfg(not(target_os = "linux"))]
        let share = true;
        let physical = vk::PhysicalDevice::from_raw(info.vulkan_physical_device as u64);
        let mut own = if share { device_needs(gipa, vk_instance, physical, ci, &exts) } else { None };
        let timeline = own.as_ref().is_some_and(|o| o.timeline);
        let ci = &own.as_mut().map_or(*ci, |o| o.info());
        let mut dev = vk::Device::null();
        let r = create(physical, ci, info.vulkan_allocator as *const vk::AllocationCallbacks, &mut dev);
        let added = own.as_ref().map_or(&[][..], |o| &o.names[exts.len()..]);
        xlog!("vkCreateDevice for the app: extensions {exts:?}, and XRMimic's {added:?} -> {r:?}");
        if r == vk::Result::SUCCESS {
            let mut g = GLOBALS.lock().unwrap();
            g.device = dev;
            g.timeline = timeline;
        }
        *vk_result = r.as_raw();
        *out = dev.as_raw() as *const c_void;
        xr::Result::SUCCESS
    })
}

/// The app's device extensions plus the ones sharing frames takes, and
/// timeline semaphores turned on: in one of our own structs put first or,
/// where the app chains a struct with that field, in a copy of it.
struct DeviceNeeds {
    base: vk::DeviceCreateInfo<'static>,
    names: Vec<std::ffi::CString>,
    ptrs: Vec<*const std::ffi::c_char>,
    /// Structs of ours ahead of what is left of the app's chain.
    chain: Vec<Box<[u64]>>,
    timeline: bool,
}

impl DeviceNeeds {
    fn info(&mut self) -> vk::DeviceCreateInfo<'static> {
        self.ptrs = self.names.iter().map(|n| n.as_ptr()).collect();
        let mut ci = self.base;
        ci.enabled_extension_count = self.ptrs.len() as u32;
        ci.pp_enabled_extension_names = self.ptrs.as_ptr();
        if let Some(first) = self.chain.first() {
            ci.p_next = first.as_ptr() as *const c_void;
        }
        ci
    }
}

/// The extensions of ours the GPU has, and timeline semaphores if it has
/// them. None: it cannot share memory, and the device is made as the app asks.
unsafe fn device_needs(
    gipa: vk::PFN_vkGetInstanceProcAddr,
    instance: vk::Instance,
    physical: vk::PhysicalDevice,
    ci: &vk::DeviceCreateInfo,
    exts: &[String],
) -> Option<DeviceNeeds> {
    let entry = entry(Some(gipa))?;
    let inst = ash::Instance::load(entry.static_fn(), instance);
    let api = inst.get_physical_device_properties(physical).api_version;
    // Vulkan 1.1 (its instance too: calling a function it lacks aborts).
    if api < vk::API_VERSION_1_1 || gipa(instance, c"vkGetPhysicalDeviceFeatures2".as_ptr()).is_none() {
        return None;
    }
    let props = inst.enumerate_device_extension_properties(physical).ok()?;
    let has = |name: &str| props.iter().any(|e| CStr::from_ptr(e.extension_name.as_ptr()).to_bytes() == name.as_bytes());
    if !has(SHARING_EXTENSION) {
        xlog!("the app's GPU has no {SHARING_EXTENSION}: XRMimic adds nothing to the app's device");
        return None;
    }
    let mut tl = vk::PhysicalDeviceTimelineSemaphoreFeatures::default();
    let mut f2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut tl);
    inst.get_physical_device_features2(physical, &mut f2);
    let has_timeline = tl.timeline_semaphore == vk::TRUE && (api >= vk::API_VERSION_1_2 || has("VK_KHR_timeline_semaphore"));
    let chain = if has_timeline { with_timeline(ci.p_next) } else { None };
    let timeline = chain.is_some();
    let wants = V1_DEVICE_EXTENSIONS.split_whitespace().chain(timeline.then_some("VK_KHR_timeline_semaphore"));
    let names = exts.iter().map(|e| e.as_str()).chain(wants.filter(|w| has(w) && !exts.iter().any(|e| e == w)));
    Some(DeviceNeeds {
        base: std::mem::transmute::<vk::DeviceCreateInfo<'_>, vk::DeviceCreateInfo<'static>>(*ci),
        names: names.map(|n| std::ffi::CString::new(n).unwrap()).collect(),
        ptrs: Vec::new(),
        chain: chain.unwrap_or_default(),
        timeline,
    })
}

/// What to put ahead of the app's feature chain so that timeline semaphores
/// are on: nothing where the app turned them on, one struct of ours where it
/// chains none with that field, else a copy of the one it has and of those
/// before it (its own are not ours to write to). None: one of these is
/// not known here, and timeline semaphores stay as the app has them.
unsafe fn with_timeline(app: *const c_void) -> Option<Vec<Box<[u64]>>> {
    use std::mem::{offset_of, size_of};
    use vk::StructureType as S;
    let copy = |from: *const c_void, size: usize| {
        let mut words = vec![0u64; size.div_ceil(8)].into_boxed_slice();
        std::ptr::copy_nonoverlapping(from as *const u8, words.as_mut_ptr() as *mut u8, size);
        words
    };
    let mut chain: Vec<Box<[u64]>> = Vec::new();
    let mut unknown = false;
    let mut p = app as *const vk::BaseInStructure;
    while !p.is_null() {
        // Its size, and where its timelineSemaphore is.
        let (size, field) = match (*p).s_type {
            S::PHYSICAL_DEVICE_FEATURES_2 => (size_of::<vk::PhysicalDeviceFeatures2>(), None),
            S::PHYSICAL_DEVICE_VULKAN_1_1_FEATURES => (size_of::<vk::PhysicalDeviceVulkan11Features>(), None),
            S::PHYSICAL_DEVICE_VULKAN_1_2_FEATURES => {
                (size_of::<vk::PhysicalDeviceVulkan12Features>(), Some(offset_of!(vk::PhysicalDeviceVulkan12Features, timeline_semaphore)))
            }
            S::PHYSICAL_DEVICE_VULKAN_1_3_FEATURES => (size_of::<vk::PhysicalDeviceVulkan13Features>(), None),
            S::PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES => (
                size_of::<vk::PhysicalDeviceTimelineSemaphoreFeatures>(),
                Some(offset_of!(vk::PhysicalDeviceTimelineSemaphoreFeatures, timeline_semaphore)),
            ),
            _ => (0, None),
        };
        if field.is_some_and(|at| *(p.byte_add(at) as *const vk::Bool32) == vk::TRUE) {
            return Some(Vec::new());
        }
        unknown |= size == 0;
        if !unknown {
            let mut words = copy(p as *const c_void, size);
            if let Some(at) = field {
                *(words.as_mut_ptr().byte_add(at) as *mut vk::Bool32) = vk::TRUE;
            }
            if let Some(before) = chain.last_mut() {
                (*(before.as_mut_ptr() as *mut vk::BaseOutStructure)).p_next = words.as_mut_ptr() as *mut _;
            }
            chain.push(words);
        }
        if field.is_some() {
            return (!unknown).then_some(chain);
        }
        p = (*p).p_next;
    }
    let mut ours = vk::PhysicalDeviceTimelineSemaphoreFeatures::default().timeline_semaphore(true);
    ours.p_next = app as *mut c_void;
    Some(vec![copy(&ours as *const _ as *const c_void, size_of::<vk::PhysicalDeviceTimelineSemaphoreFeatures>())])
}

/// A fence, waited for only when work was submitted with it: one that was
/// reset for a submit that failed never signals.
#[derive(Default)]
pub(crate) struct Fence {
    raw: vk::Fence,
    busy: std::cell::Cell<bool>,
}

/// How long a frame waits for a copy of ours before it goes without (ns).
pub(crate) const FRAME_TIMEOUT: u64 = 5_000_000_000;

impl Fence {
    pub(crate) unsafe fn new(d: &ash::Device) -> Result<Fence, vk::Result> {
        Ok(Fence { raw: d.create_fence(&vk::FenceCreateInfo::default(), None)?, busy: Default::default() })
    }

    /// Submit with this fence (its last work waited for).
    pub(crate) unsafe fn submit(&self, d: &ash::Device, queue: vk::Queue, work: vk::SubmitInfo) -> Result<(), vk::Result> {
        d.reset_fences(&[self.raw])?;
        d.queue_submit(queue, &[work], self.raw)?;
        self.busy.set(true);
        Ok(())
    }

    /// Wait for the work submitted last, if it may still run. A wait on the
    /// fence is not a use of the app's queue.
    pub(crate) unsafe fn wait(&self, d: &ash::Device, timeout: u64) -> Result<(), vk::Result> {
        if self.busy.get() {
            d.wait_for_fences(&[self.raw], true, timeout)?;
            self.busy.set(false);
        }
        Ok(())
    }

    /// Wait for its work, then destroy it.
    pub(crate) unsafe fn destroy(&self, d: &ash::Device) {
        let _ = self.wait(d, u64::MAX);
        d.destroy_fence(self.raw, None);
    }
}

pub struct SessionGfx {
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) pool: vk::CommandPool,
    pub(crate) instance: ash::Instance,
    pub(crate) physical: vk::PhysicalDevice,
    cmd: vk::CommandBuffer,
    fence: Fence,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    pub shared: Arc<Shared>,
    capture: Option<(std::path::PathBuf, u64)>,
    /// The control API's Depth view (`/v1/views`): window pictures show depth.
    #[cfg_attr(windows, allow(dead_code))]
    depth_view: bool,
    /// Linux: frames copied into exportable images for the headset window.
    #[cfg(target_os = "linux")]
    hub: Option<hub::Hub>,
}

impl Drop for SessionGfx {
    fn drop(&mut self) {
        unsafe {
            #[cfg(target_os = "linux")]
            {
                self.hub = None;
            }
            self.fence.destroy(&self.device);
            self.device.destroy_command_pool(self.pool, None);
        }
    }
}

#[allow(dead_code)] // mip/sample counts kept for parity with the D3D11 backend
pub struct SwapchainData {
    pub session: u64,
    device: ash::Device,
    pub images: Vec<vk::Image>,
    memories: Vec<vk::DeviceMemory>,
    pub width: u32,
    pub height: u32,
    pub array_size: u32,
    /// 1, or 6 for a cube map (array layers face-major: layer = index * 6 + face).
    pub faces: u32,
    pub mip_count: u32,
    pub sample_count: u32,
    format: vk::Format,
    /// The images are not in the layout the app gets them in yet (`first_use`).
    fresh: bool,
    pub next_index: u32,
    pub acquired: std::collections::VecDeque<u32>,
    pub last_released: Option<u32>,
}

// Its images are in no work of the app's (xrDestroySwapchain asks that of it)
// nor of ours (`SessionGfx::finish` comes first).
impl Drop for SwapchainData {
    fn drop(&mut self) {
        unsafe {
            for (i, m) in self.images.iter().zip(&self.memories) {
                self.device.destroy_image(*i, None);
                self.device.free_memory(*m, None);
            }
        }
    }
}

/// One eye's part of a projection layer.
pub struct EyeSource {
    image: vk::Image,
    layer: u32,
    pub rect: xr::Rect2Di,
    format: vk::Format,
    samples: u32,
    /// The whole image's size.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    width: u32,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    height: u32,
    /// The rectangle is upside down (its view's angleUp < angleDown): read
    /// its rows bottom first.
    pub flip: bool,
}

pub unsafe fn write_images(sc: &SwapchainData, out: *mut xr::SwapchainImageBaseHeader) -> xr::Result {
    let out = out as *mut xr::SwapchainImageVulkanKHR;
    for (i, img) in sc.images.iter().enumerate() {
        let o = &mut *out.add(i);
        if o.ty != xr::StructureType::SWAPCHAIN_IMAGE_VULKAN_KHR {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        o.image = img.as_raw();
    }
    xr::Result::SUCCESS
}

pub fn eye_source(sc: &SwapchainData, idx: u32, sub: &xr::SwapchainSubImage) -> EyeSource {
    EyeSource {
        image: sc.images[idx as usize],
        layer: sub.image_array_index,
        rect: sub.image_rect,
        format: sc.format,
        samples: sc.sample_count,
        width: sc.width,
        height: sc.height,
        flip: false,
    }
}

impl SessionGfx {
    /// The session's graphics binding from xrCreateSession's `next` chain.
    pub unsafe fn from_session_create(next: *const c_void, shared: Arc<Shared>) -> Result<SessionGfx, xr::Result> {
        let b = crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_VULKAN_KHR);
        if b.is_null() {
            xlog!("xrCreateSession: no Vulkan graphics binding");
            return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
        }
        let b = &*(b as *const xr::GraphicsBindingVulkanKHR);
        // v2: the gipa the app gave xrCreateVulkanInstanceKHR. v1 apps made
        // their instance and device themselves: the Vulkan loader's.
        let gipa = GLOBALS.lock().unwrap().gipa;
        if gipa.is_none() {
            xlog!("session: the app's own Vulkan instance and device (XR_KHR_vulkan_enable), through the Vulkan loader");
        }
        let entry = entry(gipa).ok_or(xr::Result::ERROR_RUNTIME_FAILURE)?;
        let inst = ash::Instance::load(entry.static_fn(), vk::Instance::from_raw(b.instance as u64));
        let device = ash::Device::load(inst.fp_v1_0(), vk::Device::from_raw(b.device as u64));
        let mem_props = inst.get_physical_device_memory_properties(vk::PhysicalDevice::from_raw(b.physical_device as u64));
        let queue = device.get_device_queue(b.queue_family_index, b.queue_index);
        let pool = device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(b.queue_family_index)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
            .map_err(|_| xr::Result::ERROR_RUNTIME_FAILURE)?;
        let capture = std::env::var_os("XRMIMIC_CAPTURE").map(|p| {
            let frame = std::env::var("XRMIMIC_CAPTURE_FRAME").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
            (std::path::PathBuf::from(p), frame)
        });
        xlog!("session on queue family {} index {}", b.queue_family_index, b.queue_index);
        let physical = vk::PhysicalDevice::from_raw(b.physical_device as u64);
        let depth_view = std::env::var_os("XRMIMIC_TEST_DEPTH_VIEW").is_some_and(|v| v != "0");
        // From here a failure drops what is made.
        let mut gfx = SessionGfx {
            device,
            queue,
            pool,
            instance: inst,
            physical,
            cmd: vk::CommandBuffer::null(),
            fence: Fence::default(),
            mem_props,
            shared,
            capture,
            depth_view,
            #[cfg(target_os = "linux")]
            hub: None,
        };
        gfx.cmd = gfx
            .device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
            .map_err(|_| xr::Result::ERROR_RUNTIME_FAILURE)?[0];
        gfx.fence = Fence::new(&gfx.device).map_err(|_| xr::Result::ERROR_RUNTIME_FAILURE)?;
        // Linux: the hub, when a window may show the frames.
        #[cfg(target_os = "linux")]
        if hub::wanted() {
            let app = hub::AppDevice {
                instance: &gfx.instance,
                device: &gfx.device,
                physical,
                queue,
                family: b.queue_family_index,
                timeline: asked_timeline(gfx.device.handle()),
            };
            match hub::Hub::new(&app, gfx.shared.clone()) {
                Ok(h) => gfx.hub = Some(h),
                Err(e) => xlog!("no frames for the headset window: {e}"),
            }
        }
        Ok(gfx)
    }

    /// Wait for our own copies of the app's images, so a swapchain can go.
    #[cfg(target_os = "linux")]
    pub fn finish(&self) {
        if let Some(h) = &self.hub {
            h.finish();
        }
    }

    /// Record commands with `f` and run them on the app's queue, waiting for
    /// them to finish (setup and test captures only, never per frame). Only
    /// from xrBeginFrame, xrEndFrame and a swapchain image's acquire or
    /// release: OpenXR keeps the runtime off the app's queue elsewhere.
    unsafe fn run_once(&self, f: impl FnOnce(&ash::Device, vk::CommandBuffer)) -> Result<(), vk::Result> {
        let d = &self.device;
        d.reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())?;
        d.begin_command_buffer(
            self.cmd,
            &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;
        f(d, self.cmd);
        d.end_command_buffer(self.cmd)?;
        let cmds = [self.cmd];
        self.fence.submit(d, self.queue, vk::SubmitInfo::default().command_buffers(&cmds))?;
        self.fence.wait(d, u64::MAX)
    }

    /// An image and device-local memory of its own.
    pub(crate) unsafe fn image(&self, info: &vk::ImageCreateInfo) -> Result<(vk::Image, vk::DeviceMemory), vk::Result> {
        let d = &self.device;
        let image = d.create_image(info, None)?;
        let req = d.get_image_memory_requirements(image);
        let mem = self
            .memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .ok_or(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)
            .and_then(|ty| d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None))
            .and_then(|m| d.bind_image_memory(image, m, 0).map(|()| m).inspect_err(|_| d.free_memory(m, None)));
        mem.map(|m| (image, m)).inspect_err(|_| d.destroy_image(image, None))
    }

    /// The formats offered: those of ours the app's GPU can render to (AMD
    /// GPUs, for one, have no D24_UNORM_S8_UINT).
    pub fn swapchain_formats(&self) -> Vec<i64> {
        swapchain_formats().into_iter().filter(|&f| self.renders_to(vk::Format::from_raw(f as i32))).collect()
    }

    /// The app's GPU can make an attachment (colour or depth) of this format.
    pub(crate) fn renders_to(&self, format: vk::Format) -> bool {
        let props = unsafe { self.instance.get_physical_device_format_properties(self.physical, format) };
        let want = if is_depth(format) {
            vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT
        } else {
            vk::FormatFeatureFlags::COLOR_ATTACHMENT
        };
        let ok = props.optimal_tiling_features.contains(want | vk::FormatFeatureFlags::TRANSFER_SRC);
        if !ok {
            static LOGGED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
            let mut l = LOGGED.lock().unwrap();
            if !l.contains(&format.as_raw()) {
                l.push(format.as_raw());
                xlog!("swapchain format {format:?} not offered: this GPU cannot render to it");
            }
        }
        ok
    }

    pub(crate) fn memory_type(&self, bits: u32, want: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem_props.memory_type_count).find(|&i| {
            bits & (1 << i) != 0 && self.mem_props.memory_types[i as usize].property_flags.contains(want)
        })
    }

    /// The app's graphics adapter: not known on Vulkan (there is no window to place).
    pub fn adapter(&self) -> (u32, i32) {
        (0, 0)
    }

    pub fn create_swapchain(&self, session: u64, ci: &xr::SwapchainCreateInfo) -> Result<SwapchainData, xr::Result> {
        let format = vk::Format::from_raw(ci.format as i32);
        let depth = is_depth(format);
        if (!depth && !COLOR_FORMATS.contains(&format)) || !self.renders_to(format) {
            return Err(xr::Result::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
        }
        // 6 faces: a cube map for XR_KHR_composition_layer_cube (square faces).
        let cube = ci.face_count == 6;
        if (ci.face_count != 1 && !cube) || ci.width == 0 || ci.height == 0 || (cube && ci.width != ci.height) {
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        let u = ci.usage_flags;
        let mut usage = vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        if depth {
            usage |= vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        } else {
            usage |= vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
        }
        if u.contains(xr::SwapchainUsageFlags::SAMPLED) {
            usage |= vk::ImageUsageFlags::SAMPLED;
        }
        if u.contains(xr::SwapchainUsageFlags::UNORDERED_ACCESS) {
            usage |= vk::ImageUsageFlags::STORAGE;
        }
        if u.contains(xr::SwapchainUsageFlags::INPUT_ATTACHMENT) {
            usage |= vk::ImageUsageFlags::INPUT_ATTACHMENT;
        }
        let mut flags = vk::ImageCreateFlags::empty();
        if u.contains(xr::SwapchainUsageFlags::MUTABLE_FORMAT) {
            flags |= vk::ImageCreateFlags::MUTABLE_FORMAT;
        }
        // XR_KHR_vulkan_swapchain_format_list: the formats the app will view
        // the images as. The images are made mutable, with that list.
        let view_formats = unsafe { format_list(ci.next) };
        if !view_formats.is_empty() {
            let size = texel_bytes(format);
            if view_formats.iter().any(|f| *f != format && (depth || size.is_none() || texel_bytes(*f) != size)) {
                xlog!("xrCreateSwapchain: view formats {view_formats:?} are not all compatible with {format:?}");
                return Err(xr::Result::ERROR_VALIDATION_FAILURE);
            }
            flags |= vk::ImageCreateFlags::MUTABLE_FORMAT;
        }
        // VkImageFormatListCreateInfo is Vulkan 1.2 (or VK_KHR_image_format_list).
        let core12 = unsafe { self.instance.get_physical_device_properties(self.physical) }.api_version >= vk::API_VERSION_1_2;
        let mut list_info = vk::ImageFormatListCreateInfo::default().view_formats(&view_formats);
        let mips = ci.mip_count.max(1);
        let layers = ci.array_size.max(1).saturating_mul(ci.face_count);
        if cube {
            flags |= vk::ImageCreateFlags::CUBE_COMPATIBLE;
        }
        let samples = vk::SampleCountFlags::from_raw(ci.sample_count.max(1));
        // MSAA: no cube maps or mip chains.
        if ci.sample_count > 1 && (cube || mips > 1) {
            xlog!("swapchain: {} samples with a cube map or {mips} mips unsupported", ci.sample_count);
            return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
        }
        // Storage views of an sRGB image are of a UNORM format: ask for the
        // usage of any format the image may be viewed as.
        if usage.contains(vk::ImageUsageFlags::STORAGE) && flags.contains(vk::ImageCreateFlags::MUTABLE_FORMAT) {
            flags |= vk::ImageCreateFlags::EXTENDED_USAGE;
        }
        // What the GPU can make of this format with that usage.
        let limits = unsafe {
            self.instance.get_physical_device_image_format_properties(self.physical, format, vk::ImageType::TYPE_2D, vk::ImageTiling::OPTIMAL, usage, flags)
        }
        .map_err(|e| {
            xlog!("swapchain: no {format:?} images with usage {usage:?}, flags {flags:?} on this GPU: {e:?}");
            xr::Result::ERROR_FEATURE_UNSUPPORTED
        })?;
        if ci.width > limits.max_extent.width || ci.height > limits.max_extent.height {
            xlog!("swapchain: {}x{} is over this GPU's {}x{}", ci.width, ci.height, limits.max_extent.width, limits.max_extent.height);
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        // max_mip_levels is for the GPU's largest image; this size has fewer.
        let max_mips = limits.max_mip_levels.min(ci.width.max(ci.height).ilog2() + 1);
        if !ci.sample_count.max(1).is_power_of_two() || !limits.sample_counts.contains(samples) || mips > max_mips || layers > limits.max_array_layers {
            xlog!("swapchain: {} samples, {mips} mips or {layers} layers unsupported ({format:?} on this GPU: {limits:?})", ci.sample_count);
            return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
        }
        let info = vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width: ci.width, height: ci.height, depth: 1 })
            .mip_levels(mips)
            .array_layers(layers)
            .samples(samples)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let info = if !view_formats.is_empty() && core12 { info.push_next(&mut list_info) } else { info };
        // From here a failure drops the images made.
        let mut sc = SwapchainData {
            session,
            device: self.device.clone(),
            images: Vec::new(),
            memories: Vec::new(),
            width: ci.width,
            height: ci.height,
            array_size: ci.array_size.max(1),
            faces: ci.face_count,
            mip_count: mips,
            sample_count: ci.sample_count.max(1),
            format,
            fresh: true,
            next_index: 0,
            acquired: Default::default(),
            last_released: None,
        };
        for _ in 0..3 {
            let (image, memory) = unsafe { self.image(&info) }.map_err(|e| {
                xlog!("swapchain image {}x{} x{layers} ({format:?}) failed: {e:?}", ci.width, ci.height);
                xr::Result::ERROR_RUNTIME_FAILURE
            })?;
            sc.images.push(image);
            sc.memories.push(memory);
        }
        xlog!(
            "swapchain {}x{} array {layers} mips {mips} samples {} format {} usage {:?}{}",
            ci.width,
            ci.height,
            ci.sample_count,
            format.as_raw(),
            u,
            if view_formats.is_empty() { String::new() } else { format!(", mutable, view formats {view_formats:?}") }
        );
        Ok(sc)
    }

    /// Swapchain images are handed to the app in the attachment layout: put
    /// there at the first xrAcquireSwapchainImage, which may use its queue
    /// (xrCreateSwapchain may not).
    pub fn first_use(&self, sc: &mut SwapchainData) -> Result<(), xr::Result> {
        if !sc.fresh {
            return Ok(());
        }
        let (aspect_mask, layout) = if !is_depth(sc.format) {
            (vk::ImageAspectFlags::COLOR, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        } else if has_stencil(sc.format) {
            (vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
        } else {
            (vk::ImageAspectFlags::DEPTH, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
        };
        let barriers: Vec<vk::ImageMemoryBarrier> = sc
            .images
            .iter()
            .map(|&image| {
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(layout)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask,
                        base_mip_level: 0,
                        level_count: vk::REMAINING_MIP_LEVELS,
                        base_array_layer: 0,
                        layer_count: vk::REMAINING_ARRAY_LAYERS,
                    })
            })
            .collect();
        unsafe {
            self.run_once(|d, cmd| {
                d.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &barriers,
                );
            })
        }
        .map_err(|e| {
            xlog!("swapchain layout transition failed: {e:?}");
            xr::Result::ERROR_RUNTIME_FAILURE
        })?;
        sc.fresh = false;
        Ok(())
    }

    /// A frame was submitted. Without a display there is nothing to show: the
    /// frame is counted, read back once for `XRMIMIC_CAPTURE`, and read back
    /// for the control API's pictures (`/v1/capture/eyes`; `/v1/capture/window`
    /// gives the same eyes, or their depth as greys while the Depth view is on).
    /// `started`: when the frame did (xrWaitFrame); it answers the captures
    /// asked for before that, or all of them while frames are held.
    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub fn submit(
        &mut self,
        eyes: &[EyeSource],
        _views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)],
        _quads: &[(EyeSource, crate::shared::QuadMeta)],
        depths: &[(usize, EyeSource, crate::shared::DepthInfo)],
        _blend: crate::shared::FrameBlend,
        frame: u64,
        started: i64,
    ) {
        #[cfg(target_os = "linux")]
        if let Some(hub) = self.hub.as_mut() {
            let flipped = self.shared.depth_flip.load(std::sync::atomic::Ordering::Relaxed);
            hub.submit(eyes, _views, _quads, depths, _blend, flipped, started);
        }
        {
            let mut slot = self.shared.slot.lock().unwrap();
            slot.frames += 1;
            slot.started = started; // also without a hub
        }
        // The headset window, when it is up, answers the control API (the
        // eyes only once it has them open).
        // (One still opening counts: the pictures wait for it.)
        let window = self.shared.window_up.load(std::sync::atomic::Ordering::SeqCst)
            || self.shared.window_coming.load(std::sync::atomic::Ordering::SeqCst);
        let eyes_shown = self.shared.window_sees.load(std::sync::atomic::Ordering::SeqCst);
        if !window {
            // No window: the Depth view is the only one, for window pictures.
            let ask = std::mem::take(&mut *self.shared.window_request.lock().unwrap());
            if let Some(on) = ask.depth {
                self.depth_view = on;
            }
            let mut state = self.shared.window_state.lock().unwrap();
            // Why there is none stays said.
            let error = state.take().and_then(|s| s.error);
            *state = Some(crate::shared::WindowState { window: false, hidden: true, depth: self.depth_view, error, ..Default::default() });
        }
        let until = self.shared.answers_until(started);
        let eyes_due = !eyes_shown && self.shared.eye_requests.any(until);
        let window_due = !window && self.shared.window_requests.any(until);
        // Captures while frames are held come between frames: keep this
        // frame's pictures (crate::headset answers from them).
        let keep = !eyes_shown && self.shared.may_hold();
        let pictures = (eyes_due || window_due || keep).then(|| {
            let colour = unsafe { self.read_eyes(eyes) };
            let picture = if self.depth_view { unsafe { self.read_depth_view(depths) } } else { colour.clone() };
            (colour, picture)
        });
        self.shared.frame_ended(started, pictures, !eyes_shown, !window);
        let Some((path, at)) = &self.capture else { return };
        static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if frame != *at || eyes.is_empty() || TAKEN.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let written = unsafe { self.read_eyes(eyes) }
            .and_then(|i| crate::log::write_bmp(path, i.width, i.height, &i.bgra).map_err(|e| e.to_string()));
        match written {
            Ok(()) => xlog!("captured frame {frame} to {}", path.display()),
            Err(e) => xlog!("capture failed: {e}"),
        }
    }

    /// One array layer's rectangle of an image, read back through a host
    /// buffer (`texel` bytes per texel of `aspect`), MSAA colour resolved
    /// first; the image is left in `layout`.
    unsafe fn read_region(
        &self,
        e: &EyeSource,
        layout: vk::ImageLayout,
        barrier_aspect: vk::ImageAspectFlags,
        aspect: vk::ImageAspectFlags,
        texel: u32,
    ) -> Result<Vec<u8>, String> {
        let rect = e.rect;
        let (w, h) = (rect.extent.width.max(0) as u32, rect.extent.height.max(0) as u32);
        if w == 0 || h == 0 {
            return Err("empty image rectangle".into());
        }
        let size = (w * h * texel) as u64;
        let d = &self.device;
        let buf = d
            .create_buffer(&vk::BufferCreateInfo::default().size(size).usage(vk::BufferUsageFlags::TRANSFER_DST), None)
            .map_err(|e| e.to_string())?;
        let req = d.get_buffer_memory_requirements(buf);
        let Some(ty) = self
            .memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)
        else {
            d.destroy_buffer(buf, None);
            return Err("no host-visible memory".into());
        };
        let mem = match d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None) {
            Ok(m) => m,
            Err(e) => {
                d.destroy_buffer(buf, None);
                return Err(e.to_string());
            }
        };
        let mut resolved = None;
        let result = (|| {
            d.bind_buffer_memory(buf, mem, 0).map_err(|e| e.to_string())?;
            let layers = |base_array_layer| vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: 0, base_array_layer, layer_count: 1 };
            let extent = vk::Extent3D { width: w, height: h, depth: 1 };
            if e.samples > 1 {
                let info = vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(e.format)
                    .extent(extent)
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .usage(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST);
                resolved = Some(self.image(&info).map_err(|e| format!("the resolved picture: {e}"))?);
            }
            let barrier = |image, aspect_mask, base_array_layer, from, to, src, dst| {
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(src)
                    .dst_access_mask(dst)
                    .old_layout(from)
                    .new_layout(to)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(vk::ImageSubresourceRange { aspect_mask, base_mip_level: 0, level_count: 1, base_array_layer, layer_count: 1 })
            };
            let to_src = [barrier(
                e.image,
                barrier_aspect,
                e.layer,
                layout,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::AccessFlags::MEMORY_WRITE,
                vk::AccessFlags::TRANSFER_READ,
            )];
            let back = [barrier(
                e.image,
                barrier_aspect,
                e.layer,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                layout,
                vk::AccessFlags::TRANSFER_READ,
                vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE,
            )];
            let offset = vk::Offset3D { x: rect.offset.x, y: rect.offset.y, z: 0 };
            let transfer = vk::PipelineStageFlags::TRANSFER;
            self.run_once(|d, cmd| {
                d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::ALL_COMMANDS, transfer, vk::DependencyFlags::empty(), &[], &[], &to_src);
                // Where the texels are read from: (image, layer, offset).
                let (from, from_layer, from_offset) = match resolved {
                    Some((image, _)) => {
                        let (src, dst) = (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                        let (read, write) = (vk::AccessFlags::TRANSFER_READ, vk::AccessFlags::TRANSFER_WRITE);
                        let new = [barrier(image, aspect, 0, vk::ImageLayout::UNDEFINED, dst, vk::AccessFlags::empty(), write)];
                        d.cmd_pipeline_barrier(cmd, transfer, transfer, vk::DependencyFlags::empty(), &[], &[], &new);
                        let whole = vk::ImageResolve {
                            src_subresource: layers(e.layer),
                            src_offset: offset,
                            dst_subresource: layers(0),
                            dst_offset: vk::Offset3D::default(),
                            extent,
                        };
                        d.cmd_resolve_image(cmd, e.image, src, image, dst, &[whole]);
                        let done = [barrier(image, aspect, 0, dst, src, write, read)];
                        d.cmd_pipeline_barrier(cmd, transfer, transfer, vk::DependencyFlags::empty(), &[], &[], &done);
                        (image, 0, vk::Offset3D::default())
                    }
                    None => (e.image, e.layer, offset),
                };
                let region = vk::BufferImageCopy { image_subresource: layers(from_layer), image_offset: from_offset, image_extent: extent, ..Default::default() };
                d.cmd_copy_image_to_buffer(cmd, from, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, buf, &[region]);
                d.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &back,
                );
            })
            .map_err(|e| e.to_string())?;
            let p = d.map_memory(mem, 0, size, vk::MemoryMapFlags::empty()).map_err(|e| e.to_string())?;
            let data = std::slice::from_raw_parts(p as *const u8, size as usize).to_vec();
            d.unmap_memory(mem);
            Ok(data)
        })();
        if let Some((i, m)) = resolved {
            d.destroy_image(i, None);
            d.free_memory(m, None);
        }
        d.destroy_buffer(buf, None);
        d.free_memory(mem, None);
        result
    }

    /// The projection layer's eyes side by side (BGRA, top row first).
    unsafe fn read_eyes(&self, eyes: &[EyeSource]) -> Result<crate::shared::Image, String> {
        if eyes.is_empty() {
            return Err(crate::shared::NO_PROJECTION.into());
        }
        // Quad views: only the context views (the first two) are pictured.
        let eyes = &eyes[..eyes.len().min(2)];
        let eye_w = eyes.iter().map(|e| e.rect.extent.width as usize).max().unwrap_or(1);
        let eye_h = eyes.iter().map(|e| e.rect.extent.height as usize).max().unwrap_or(1);
        let w = eye_w * 2;
        let mut px = vec![0u8; w * eye_h * 4];
        for (i, e) in eyes.iter().take(2).enumerate() {
            let data = self.read_region(
                e,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageAspectFlags::COLOR,
                vk::ImageAspectFlags::COLOR,
                4,
            )?;
            let bgra_in = matches!(e.format, vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM);
            let (ew, eh) = (e.rect.extent.width as usize, e.rect.extent.height as usize);
            for y in 0..eh {
                let row = if e.flip { eh - 1 - y } else { y };
                for x in 0..ew {
                    let s = &data[(y * ew + x) * 4..(y * ew + x) * 4 + 4];
                    let o = (row * w + i * eye_w + x) * 4;
                    let c = if bgra_in { [s[0], s[1], s[2], 255] } else { [s[2], s[1], s[0], 255] };
                    px[o..o + 4].copy_from_slice(&c);
                }
            }
        }
        Ok(crate::shared::Image { width: w as u32, height: eye_h as u32, bgra: px })
    }

    /// The Depth view as the Windows window draws it: each eye's depth as
    /// greys, nearer brighter (math::depth_distance, math::depth_shade).
    unsafe fn read_depth_view(
        &self,
        depths: &[(usize, EyeSource, crate::shared::DepthInfo)],
    ) -> Result<crate::shared::Image, String> {
        use xrmimic_core::math::{depth_distance, depth_shade};
        // Resolving MSAA depth would need a shader.
        let eyes: Vec<_> = depths.iter().filter(|(v, e, _)| *v < 2 && e.samples <= 1).collect();
        if eyes.is_empty() {
            return Err("the frame has no single-sample depth (XR_KHR_composition_layer_depth)".into());
        }
        let eye_w = eyes.iter().map(|(_, e, _)| e.rect.extent.width as usize).max().unwrap_or(1);
        let eye_h = eyes.iter().map(|(_, e, _)| e.rect.extent.height as usize).max().unwrap_or(1);
        let w = eye_w * 2;
        let mut px: Vec<u8> = [0u8, 0, 0, 255].repeat(w * eye_h);
        for (view, e, info) in eyes {
            let texel = if e.format == vk::Format::D16_UNORM { 2 } else { 4 };
            let barrier_aspect = if has_stencil(e.format) {
                vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
            } else {
                vk::ImageAspectFlags::DEPTH
            };
            let data = self.read_region(
                e,
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                barrier_aspect,
                vk::ImageAspectFlags::DEPTH,
                texel,
            )?;
            let (ew, eh) = (e.rect.extent.width as usize, e.rect.extent.height as usize);
            for y in 0..eh {
                for x in 0..ew {
                    let i = (y * ew + x) * texel as usize;
                    let d = match e.format {
                        vk::Format::D16_UNORM => u16::from_le_bytes([data[i], data[i + 1]]) as f32 / 65535.0,
                        // Copied out as 32 bits, the depth in the low 24.
                        vk::Format::D24_UNORM_S8_UINT => {
                            (u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) & 0xff_ffff) as f32 / 16_777_215.0
                        }
                        _ => f32::from_le_bytes(data[i..i + 4].try_into().unwrap()),
                    };
                    let g = (depth_shade(depth_distance(d, info.min, info.max, info.near, info.far)) * 255.0).round() as u8;
                    let row = if e.flip { eh - 1 - y } else { y };
                    let o = (row * w + view * eye_w + x) * 4;
                    px[o..o + 4].copy_from_slice(&[g, g, g, 255]);
                }
            }
        }
        Ok(crate::shared::Image { width: w as u32, height: eye_h as u32, bgra: px })
    }
}
