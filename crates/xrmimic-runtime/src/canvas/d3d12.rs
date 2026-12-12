//! The hub's D3D11 textures and fence, shared by NT handle, opened on the
//! window's D3D12 device (Windows).

use super::{Canvas, Slot};
use compushady::*;
use windows::core::Interface;
use windows::Win32::Foundation::{HANDLE, LUID};
use windows::Win32::Graphics::Direct3D12::*;

/// The window's D3D12 device, which opens the shared handles.
pub type Native = ID3D12Device;
/// An NT handle of the hub's.
pub type Handle = usize;

/// The compushady D3D12 device on the adapter of `luid` (nothing is created
/// on the other adapters: a probe each costs the app's frames a stall).
pub fn device_on(luid: LUID) -> Result<Device> {
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
    bytes[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
    Device::open(BackendKind::D3D12, bytes)
}

/// The compushady format of a DXGI one (compushady's are DXGI's numbers).
pub fn format_of(dxgi: i32) -> Format {
    Format(dxgi as u32)
}

/// A shared texture of the hub, opened here as `format` (its size, format
/// and memory from the texture, when `size` is None).
/// `typeless`: the texture may be its format's typeless one (R32_TYPELESS).
pub unsafe fn import(device: &Device, d12: &ID3D12Device, handle: &usize, format: Option<Format>, typeless: bool) -> Result<Texture> {
    let handle = *handle;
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
pub fn depth_format(srv_format: i32) -> Option<Format> {
    (srv_format == 41).then_some(Format::R32_FLOAT)
}

/// The hub's fence (the handle stays the hub's: the import does not take it over).
pub unsafe fn import_fence(device: &Device, slot: &Slot) -> Result<Option<SharedTimeline>> {
    let shared = SharedFence { version: SHARED_FENCE_VERSION, handle_type: SHARED_FENCE_D3D12_FENCE, handle: slot.fence as u64 };
    device.import_fence(&shared).map(Some)
}

/// The eyes are sRGB (or linear half floats), in DXGI numbers.
pub fn srgb(format: i32) -> bool {
    matches!(format, 29 | 91 | 10)
}

impl Canvas {
    /// # Safety
    /// `hwnd` must stay valid as long as the canvas.
    pub unsafe fn new(device: &Device, hwnd: isize) -> Result<Canvas> {
        use raw_window_handle::*;
        let native = device.export_native()?;
        let raw = native.handles[0] as *mut std::ffi::c_void;
        let d12 = ID3D12Device::from_raw_borrowed(&raw).ok_or_else(|| Error::Value("no D3D12 device".into()))?.clone();
        let h = std::num::NonZeroIsize::new(hwnd).ok_or_else(|| Error::Value("no window".into()))?;
        Canvas::make(device, d12, Some((RawDisplayHandle::Windows(WindowsDisplayHandle::new()), RawWindowHandle::Win32(Win32WindowHandle::new(h)))))
    }
}
