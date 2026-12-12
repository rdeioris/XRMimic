//! The hub's Vulkan images and timeline semaphore, shared by file
//! descriptor, opened on the window's compushady Vulkan device (Linux).

use super::{Canvas, Slot};
use compushady::*;

/// What opens the hub's images here.
pub struct Native;
/// One of the hub's images.
pub type Handle = crate::vk::Handle;

fn unsupported<T>() -> Result<T> {
    Err(Error::Unsupported("the hub's frames are not opened on Linux".into()))
}

/// The compushady Vulkan device on the GPU of `uuid`.
pub fn device_on(_uuid: [u8; 16]) -> Result<Device> {
    unsupported()
}

/// The compushady format of a Vulkan one.
pub fn format_of(_vk: i32) -> Format {
    Format(0)
}

pub unsafe fn import(_device: &Device, _native: &Native, _handle: &Handle, _format: Option<Format>, _typeless: bool) -> Result<Texture> {
    unsupported()
}

pub fn depth_format(_srv_format: i32) -> Option<Format> {
    None
}

pub unsafe fn import_fence(_device: &Device, _slot: &Slot) -> Result<Option<SharedTimeline>> {
    unsupported()
}

pub fn srgb(_format: i32) -> bool {
    false
}

impl Canvas {
    /// # Safety
    /// The window of `display` and `window` must outlive the canvas.
    pub unsafe fn new(device: &Device, display: raw_window_handle::RawDisplayHandle, window: raw_window_handle::RawWindowHandle) -> Result<Canvas> {
        Canvas::make(device, Native, display, window)
    }
}
