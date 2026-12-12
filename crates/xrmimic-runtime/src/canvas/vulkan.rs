//! The hub's Vulkan images and timeline semaphore (crate::vk::hub), shared
//! by file descriptor, opened on the window's compushady Vulkan device on
//! the app's GPU (Linux).

use super::{Canvas, Slot};
use crate::xlog;
use ash::vk;
use ash::vk::Handle as _;
use compushady::*;

/// What opens the hub's images here: nothing beyond the device (Vulkan
/// imports by file descriptor need no native object).
pub struct Native;
/// One of the hub's images.
pub type Handle = crate::vk::Handle;

/// An instance of the system's Vulkan loader, asking for nothing.
unsafe fn instance() -> Result<(ash::Entry, ash::Instance)> {
    let entry = ash::Entry::load().map_err(|e| Error::Backend(format!("no Vulkan loader: {e}")))?;
    let ai = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
    let instance = entry
        .create_instance(&vk::InstanceCreateInfo::default().application_info(&ai), None)
        .map_err(|e| Error::Backend(format!("vkCreateInstance: {e}")))?;
    Ok((entry, instance))
}

unsafe fn uuid_of(instance: &ash::Instance, physical: vk::PhysicalDevice) -> [u8; 16] {
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    instance.get_physical_device_properties2(physical, &mut p2);
    id.device_uuid
}

/// The GPU of a compushady Vulkan device (deviceUUID), asked through its
/// own instance.
unsafe fn device_uuid(device: &Device) -> Result<[u8; 16]> {
    let native = device.export_native()?;
    let gipa: vk::PFN_vkGetInstanceProcAddr = std::mem::transmute(native.handles[3] as usize);
    let entry = ash::Entry::from_static_fn(ash::StaticFn { get_instance_proc_addr: gipa });
    let instance = ash::Instance::load(entry.static_fn(), vk::Instance::from_raw(native.handles[0]));
    Ok(uuid_of(&instance, vk::PhysicalDevice::from_raw(native.handles[1])))
}

/// The compushady Vulkan device on the GPU of `uuid` (the app's: the hub's
/// images open only there). compushady picks adapters by index, in the
/// loader's order: the index is found here and the device's GPU checked.
pub fn device_on(uuid: [u8; 16]) -> Result<Device> {
    let index = unsafe {
        let (_entry, instance) = instance()?;
        let found = instance
            .enumerate_physical_devices()
            .map_err(|e| Error::Backend(format!("vkEnumeratePhysicalDevices: {e}")))
            .map(|all| all.iter().position(|&p| uuid_of(&instance, p) == uuid));
        instance.destroy_instance(None);
        found?.ok_or_else(|| Error::Unsupported("the app's GPU is not one this Vulkan loader lists".into()))?
    };
    let device = Device::open_with(BackendKind::Vulkan, AdapterSelector::Index(index as u32), BackendOptions::default())?;
    if unsafe { device_uuid(&device)? } != uuid {
        return Err(Error::Unsupported(format!("Vulkan adapter {index} is not the app's GPU")));
    }
    Ok(device)
}

/// The compushady format of a Vulkan one (Format(0): none here).
pub fn format_of(format: i32) -> Format {
    match vk::Format::from_raw(format) {
        vk::Format::R8G8B8A8_UNORM => Format::R8G8B8A8_UNORM,
        vk::Format::R8G8B8A8_SRGB => Format::R8G8B8A8_UNORM_SRGB,
        vk::Format::B8G8R8A8_UNORM => Format::B8G8R8A8_UNORM,
        vk::Format::B8G8R8A8_SRGB => Format::B8G8R8A8_UNORM_SRGB,
        vk::Format::R16G16B16A16_SFLOAT => Format::R16G16B16A16_FLOAT,
        vk::Format::R32_SFLOAT => Format::R32_FLOAT,
        vk::Format::R16_UNORM => Format::R16_UNORM,
        _ => Format(0),
    }
}

/// An image of the hub's, opened here as `format` (as made, when None).
/// The descriptor stays the hub's: a dup() of it is given to Vulkan, which
/// takes that over. `typeless` means nothing here (depth rings are float
/// or unorm images already).
pub unsafe fn import(device: &Device, _native: &Native, handle: &Handle, format: Option<Format>, _typeless: bool) -> Result<Texture> {
    let made = format_of(handle.format);
    let format = format.unwrap_or(made);
    if format.0 == 0 || made.0 == 0 {
        return Err(Error::Unsupported(format!("Vulkan format {} images", handle.format)));
    }
    if format != made {
        return Err(Error::Value(format!("a Vulkan format {} image opened as {format:?}", handle.format)));
    }
    let fd = libc::dup(handle.fd);
    if fd < 0 {
        return Err(Error::Backend(format!("dup: {}", std::io::Error::last_os_error())));
    }
    let shared = SharedMemory {
        version: SHARED_VERSION,
        handle_type: SHARED_HANDLE_OPAQUE_FD,
        handle: fd as u64,
        size: handle.size,
        offset: 0,
        dedicated: 1,
        memory_type: handle.memory_type,
        dimension: 2,
        format: format.0,
        width: handle.width,
        height: handle.height,
        depth: 1,
        slices: 1,
        mips: 1,
        ..Default::default()
    };
    let r = device.import_texture(&shared, TextureDesc::d2(handle.width, handle.height, format));
    if r.is_err() {
        // Not taken over.
        libc::close(fd);
    }
    r
}

/// How a depth ring is opened (its Vulkan format): R32_FLOAT, or R16_UNORM
/// for D16 depth.
pub fn depth_format(srv_format: i32) -> Option<Format> {
    match vk::Format::from_raw(srv_format) {
        vk::Format::R32_SFLOAT => Some(Format::R32_FLOAT),
        vk::Format::R16_UNORM => Some(Format::R16_UNORM),
        _ => None,
    }
}

/// The queue families of a compushady Vulkan device, as the hub lists the
/// ones its images are shared across (empty: one family, EXCLUSIVE).
fn families(device: &Device) -> Result<Vec<u32>> {
    let native = device.export_native()?;
    let mut out: Vec<u32> = Vec::new();
    for q in &native.handles[4..7] {
        if *q != u64::MAX && !out.contains(&(*q as u32)) {
            out.push(*q as u32);
        }
    }
    Ok(if out.len() > 1 { out } else { Vec::new() })
}

/// The hub's timeline semaphore (None: it has none, its copies are done
/// before the slot names them). Also checks the images are shared with the
/// queue families this device uses.
pub unsafe fn import_fence(device: &Device, slot: &Slot) -> Result<Option<SharedTimeline>> {
    let mine = families(device)?;
    if mine != slot.families {
        return Err(Error::Value(format!("the hub shares its images across queue families {:?}, this device uses {mine:?}", slot.families)));
    }
    if slot.fence < 0 {
        xlog!("the hub has no timeline semaphore: its frames are done when named");
        return Ok(None);
    }
    let fd = libc::dup(slot.fence);
    if fd < 0 {
        return Err(Error::Backend(format!("dup: {}", std::io::Error::last_os_error())));
    }
    let shared = SharedFence { version: SHARED_FENCE_VERSION, handle_type: SHARED_FENCE_OPAQUE_FD, handle: fd as u64 };
    let r = device.import_fence(&shared);
    if r.is_err() {
        libc::close(fd);
    }
    r.map(Some)
}

/// The eyes are sRGB (or linear half floats), in Vulkan numbers.
pub fn srgb(format: i32) -> bool {
    matches!(vk::Format::from_raw(format), vk::Format::B8G8R8A8_SRGB | vk::Format::R8G8B8A8_SRGB | vk::Format::R16G16B16A16_SFLOAT)
}

impl Canvas {
    /// A canvas shown in a swapchain that is not its own (a compushady
    /// utils-window Window's): `submit_to` and `present_to` take it.
    pub fn new(device: &Device) -> Result<Canvas> {
        Canvas::make(device, Native, None)
    }

    /// The canvas of a window it makes its own swapchain on (Xlib, Xcb or
    /// Wayland handles, as winit gives them).
    ///
    /// # Safety
    /// The window of `display` and `window` must outlive the canvas.
    pub unsafe fn on_window(device: &Device, display: raw_window_handle::RawDisplayHandle, window: raw_window_handle::RawWindowHandle) -> Result<Canvas> {
        use raw_window_handle::{RawDisplayHandle as D, RawWindowHandle as W};
        match (display, window) {
            (D::Xlib(_), W::Xlib(_)) | (D::Xcb(_), W::Xcb(_)) | (D::Wayland(_), W::Wayland(_)) => {}
            _ => return Err(Error::Unsupported("the window is not an X11 or Wayland one".into())),
        }
        Canvas::make(device, Native, Some((display, window)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_vulkan_numbers() {
        assert_eq!(format_of(50), Format::B8G8R8A8_UNORM_SRGB);
        assert_eq!(format_of(37), Format::R8G8B8A8_UNORM);
        assert_eq!(format_of(97), Format::R16G16B16A16_FLOAT);
        assert_eq!(format_of(126), Format(0), "depth formats are not opened as such");
        assert_eq!(depth_format(100), Some(Format::R32_FLOAT));
        assert_eq!(depth_format(70), Some(Format::R16_UNORM));
        assert!(srgb(50) && srgb(43) && srgb(97) && !srgb(44) && !srgb(37));
    }

    /// The window's device is on the GPU it was asked for.
    #[test]
    fn the_device_is_on_the_gpu_asked_for() {
        let Ok((_entry, instance)) = (unsafe { instance() }) else {
            eprintln!("no Vulkan: skipped");
            return;
        };
        let gpus = unsafe { instance.enumerate_physical_devices() }.unwrap_or_default();
        let Some(&gpu) = gpus.iter().find(|&&p| unsafe { instance.get_physical_device_properties(p) }.device_type != vk::PhysicalDeviceType::CPU) else {
            eprintln!("no Vulkan GPU: skipped");
            return;
        };
        let uuid = unsafe { uuid_of(&instance, gpu) };
        let device = device_on(uuid).unwrap();
        assert_eq!(unsafe { device_uuid(&device) }.unwrap(), uuid);
        assert!(device_on([0xee; 16]).is_err(), "no such GPU");
    }
}
