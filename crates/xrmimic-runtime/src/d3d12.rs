//! D3D12 apps on Windows (XR_KHR_D3D12_enable): the app renders into D3D12
//! committed resources on its own device; each image has a proxy, a shared
//! D3D11 texture on the runtime's own D3D11 device (on the same adapter),
//! opened in the app's device. At xrEndFrame the runtime copies the used
//! layers into the proxies on the app's queue (resolving MSAA colour, moving
//! depth through a buffer into a float or unorm texture) and signals a shared
//! fence; the D3D11 side waits for it and then takes the proxies through the
//! D3D11 path as if a D3D11 app had drawn them. The same design as
//! crate::vkd3d, which does this for Vulkan apps.

use crate::d3d::{EyeSource, SessionGfx, SwapchainData, COLOR_FORMATS};
use crate::shared::Shared;
use crate::xlog;
use openxr_sys as xr;
use std::mem::{transmute_copy, ManuallyDrop};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Command lists in flight (one per frame).
const IN_FLIGHT: usize = 3;

/// Depth formats offered: (the app's format, its typeless twin for sampled or
/// mutable images, the proxy's format, the format the D3D11 path is told).
/// D24_UNORM_S8_UINT is not offered: its depth plane would need unpacking.
const DEPTH: [(DXGI_FORMAT, DXGI_FORMAT, DXGI_FORMAT, DXGI_FORMAT); 3] = [
    (DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_D32_FLOAT),
    (DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_D16_UNORM),
    (
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
        DXGI_FORMAT_R32G8X24_TYPELESS,
        DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_D32_FLOAT,
    ),
];

fn depth_entry(f: DXGI_FORMAT) -> Option<(DXGI_FORMAT, DXGI_FORMAT, DXGI_FORMAT, DXGI_FORMAT)> {
    DEPTH.iter().copied().find(|d| d.0 == f)
}

/// The formats a D3D12 session's swapchains may have.
pub fn swapchain_formats() -> Vec<i64> {
    COLOR_FORMATS.iter().chain(DEPTH.iter().map(|d| &d.0)).map(|f| f.0 as i64).collect()
}

/// Block until `fence` reaches `value`.
unsafe fn wait(fence: &ID3D12Fence, value: u64) {
    if fence.GetCompletedValue() < value {
        // No event: returns once the value is reached (or the device is lost).
        let _ = fence.SetEventOnCompletion(value, HANDLE::default());
    }
}

/// A session's D3D12 side: the app's device and queue, and the shared fence.
pub struct Bridge {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence12: ID3D12Fence,
    _fence: ID3D11Fence,
    ctx4: ID3D11DeviceContext4,
    allocators: Vec<ID3D12CommandAllocator>,
    lists: Vec<ID3D12GraphicsCommandList>,
    /// The fence value each command list was last submitted with.
    in_flight: [u64; IN_FLIGHT],
    next: usize,
    /// The fence value of the last D3D12 copy, and the one at which the
    /// D3D11 side last finished reading the proxies.
    value: u64,
    read: u64,
    /// `value`, shared with the swapchains (they wait for it when destroyed).
    last: Arc<AtomicU64>,
    /// Depth goes image -> buffer -> proxy; this buffer grows as needed.
    staging: Option<(ID3D12Resource, u64)>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        unsafe { wait(&self.fence12, self.value) };
    }
}

/// A swapchain's D3D12 images and the proxies opened in the app's device
/// (the proxies' D3D11 textures are the swapchain's `images`).
pub struct Images {
    app: Vec<ID3D12Resource>,
    proxies: Vec<ID3D12Resource>,
    format: DXGI_FORMAT,
    proxy_format: DXGI_FORMAT,
    samples: u32,
    mips: u32,
    layers: u32,
    faces: u32,
    fence: ID3D12Fence,
    last: Arc<AtomicU64>,
}

impl Drop for Images {
    fn drop(&mut self) {
        // The app's queue may still be copying out of these.
        unsafe { wait(&self.fence, self.last.load(Ordering::SeqCst)) };
    }
}

/// What to copy for one eye or layer: from the app's image into its proxy.
#[derive(Clone, PartialEq)]
pub struct D12Copy {
    app: ID3D12Resource,
    proxy: ID3D12Resource,
    format: DXGI_FORMAT,
    proxy_format: DXGI_FORMAT,
    samples: u32,
    mips: u32,
    first_layer: u32,
    layers: u32,
}

impl D12Copy {
    fn depth(&self) -> bool {
        depth_entry(self.format).is_some()
    }
}

/// The D3D12 images to hand to the app (xrEnumerateSwapchainImages).
pub unsafe fn write_images(images: &Images, out: *mut xr::SwapchainImageBaseHeader) -> xr::Result {
    let out = out as *mut xr::SwapchainImageD3D12KHR;
    for (i, img) in images.app.iter().enumerate() {
        let o = &mut *out.add(i);
        if o.ty != xr::StructureType::SWAPCHAIN_IMAGE_D3D12_KHR {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        o.texture = img.as_raw();
    }
    xr::Result::SUCCESS
}

/// The copy an eye or layer needs (all six faces of a cube map's image).
pub fn copy_for(images: &Images, idx: u32, array_index: u32) -> D12Copy {
    let (first_layer, layers) =
        if images.faces == 6 { (0, images.layers) } else { (array_index.min(images.layers - 1), 1) };
    D12Copy {
        app: images.app[idx as usize].clone(),
        proxy: images.proxies[idx as usize].clone(),
        format: images.format,
        proxy_format: images.proxy_format,
        samples: images.samples,
        mips: images.mips,
        first_layer,
        layers,
    }
}

/// A D3D12 session: the app's device and queue, a D3D11 device of the
/// runtime's own on the same adapter, and the fence shared between them.
pub unsafe fn session(next: *const std::ffi::c_void, shared: Arc<Shared>) -> Result<SessionGfx, xr::Result> {
    let fail = |what: &str, e: &dyn std::fmt::Debug| {
        xlog!("D3D12 session: {what}: {e:?}");
        xr::Result::ERROR_RUNTIME_FAILURE
    };
    let b = crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_D3D12_KHR)
        as *const xr::GraphicsBindingD3D12KHR;
    let (raw_device, raw_queue) = ((*b).device, (*b).queue);
    let (Some(device), Some(queue)) = (
        ID3D12Device::from_raw_borrowed(&raw_device).cloned(),
        ID3D12CommandQueue::from_raw_borrowed(&raw_queue).cloned(),
    ) else {
        xlog!("D3D12 session: no device or queue in the binding");
        return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
    };
    let luid = device.GetAdapterLuid();
    let (d11, fence, handle) = crate::vkd3d::runtime_device(luid).map_err(|e| fail("D3D11 side", &e))?;
    let mut fence12: Option<ID3D12Fence> = None;
    let opened = device.OpenSharedHandle(handle, &mut fence12);
    let _ = CloseHandle(handle);
    opened.map_err(|e| fail("opening the D3D11 fence", &e))?;
    let fence12 = fence12.ok_or_else(|| fail("opening the D3D11 fence", &()))?;
    let ty = queue.GetDesc().Type;
    let device4: ID3D12Device4 = device.cast().map_err(|e| fail("ID3D12Device4", &e))?;
    let mut allocators = Vec::new();
    let mut lists = Vec::new();
    for _ in 0..IN_FLIGHT {
        allocators.push(device.CreateCommandAllocator::<ID3D12CommandAllocator>(ty).map_err(|e| fail("command allocator", &e))?);
        lists.push(
            device4
                .CreateCommandList1::<ID3D12GraphicsCommandList>(0, ty, D3D12_COMMAND_LIST_FLAG_NONE)
                .map_err(|e| fail("command list", &e))?,
        );
    }
    let mut gfx = SessionGfx::new(d11, shared);
    let ctx4: ID3D11DeviceContext4 = gfx.context.cast().map_err(|e| fail("ID3D11DeviceContext4", &e))?;
    xlog!(
        "D3D12 session: frames go through D3D11 on adapter {:#x}:{:#x} (shared textures and fence)",
        luid.HighPart,
        luid.LowPart
    );
    gfx.d12 = Some(Box::new(Bridge {
        device,
        queue,
        fence12,
        _fence: fence,
        ctx4,
        allocators,
        lists,
        in_flight: [0; IN_FLIGHT],
        next: 0,
        value: 0,
        read: 0,
        last: Arc::new(AtomicU64::new(0)),
        staging: None,
    }));
    Ok(gfx)
}

fn transition(r: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // Borrowed: no reference is taken (or released).
                pResource: unsafe { transmute_copy(r) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn subresource(r: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { transmute_copy(r) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: index },
    }
}

fn placed(r: &ID3D12Resource, fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { transmute_copy(r) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
    }
}

impl Bridge {
    /// The app's swapchain images, and a proxy for each.
    pub fn create_swapchain(
        &self,
        d11: &ID3D11Device,
        session: u64,
        ci: &xr::SwapchainCreateInfo,
    ) -> Result<SwapchainData, xr::Result> {
        let format = DXGI_FORMAT(ci.format as i32);
        let depth = depth_entry(format);
        if depth.is_none() && !COLOR_FORMATS.contains(&format) {
            return Err(xr::Result::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED);
        }
        let cube = ci.face_count == 6;
        if (ci.face_count != 1 && !cube) || ci.width == 0 || ci.height == 0 || (cube && ci.width != ci.height) {
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        let samples = ci.sample_count.max(1);
        if depth.is_some() && samples > 1 {
            // Sample 0 of an MSAA depth image needs a shader; not done for D3D12 yet.
            xlog!("MSAA depth swapchains are not supported for D3D12 apps");
            return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
        }
        if samples > 1 {
            let levels = unsafe { d11.CheckMultisampleQualityLevels(format, samples) }.unwrap_or(0);
            if cube || ci.mip_count > 1 || levels == 0 {
                xlog!("swapchain: {samples} samples unsupported (format {}, faces {}, mips {})", format.0, ci.face_count, ci.mip_count);
                return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
            }
        }
        let usage = ci.usage_flags;
        let mutable = usage.contains(xr::SwapchainUsageFlags::MUTABLE_FORMAT);
        // As for D3D11 (crate::d3d): typeless when the app views the image in
        // more than one format, or samples a depth image.
        let (resource_format, proxy_format, told) = match depth {
            Some((f, typeless, proxy, told)) => {
                let sampled = mutable || usage.contains(xr::SwapchainUsageFlags::SAMPLED);
                (if sampled { typeless } else { f }, proxy, told)
            }
            None => {
                let typeless = match format {
                    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_UNORM if mutable => DXGI_FORMAT_R8G8B8A8_TYPELESS,
                    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM if mutable => DXGI_FORMAT_B8G8R8A8_TYPELESS,
                    DXGI_FORMAT_R16G16B16A16_FLOAT if mutable => DXGI_FORMAT_R16G16B16A16_TYPELESS,
                    f => f,
                };
                (typeless, format, format)
            }
        };
        let mut flags = if depth.is_some() {
            D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
        } else {
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
        };
        if usage.contains(xr::SwapchainUsageFlags::UNORDERED_ACCESS) && depth.is_none() && samples == 1 {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
        let layers = ci.array_size.max(1) * ci.face_count;
        let mips = ci.mip_count.max(1);
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: ci.width as u64,
            Height: ci.height,
            DepthOrArraySize: layers as u16,
            MipLevels: mips as u16,
            Format: resource_format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        // The states the OpenXR D3D12 binding promises the app.
        let state = if depth.is_some() { D3D12_RESOURCE_STATE_DEPTH_WRITE } else { D3D12_RESOURCE_STATE_RENDER_TARGET };
        let mut app = Vec::new();
        let mut proxies = Vec::new();
        let mut textures = Vec::new();
        for _ in 0..3 {
            let mut r: Option<ID3D12Resource> = None;
            if let Err(e) = unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r) } {
                xlog!("CreateCommittedResource failed: {e:?} for {desc:?}");
                return Err(xr::Result::ERROR_RUNTIME_FAILURE);
            }
            app.push(r.ok_or(xr::Result::ERROR_RUNTIME_FAILURE)?);
            let (tex, proxy) = unsafe { self.proxy(d11, ci.width, ci.height, layers, proxy_format) }.map_err(|e| {
                xlog!("swapchain proxy ({}x{} x{layers}, format {}): {e}", ci.width, ci.height, proxy_format.0);
                xr::Result::ERROR_RUNTIME_FAILURE
            })?;
            textures.push(tex);
            proxies.push(proxy);
        }
        xlog!(
            "D3D12 swapchain {}x{} array {layers} mips {mips} samples {samples} format {} (resource {}) usage {:?}",
            ci.width,
            ci.height,
            format.0,
            resource_format.0,
            usage
        );
        Ok(SwapchainData {
            session,
            images: textures,
            width: ci.width,
            height: ci.height,
            array_size: ci.array_size.max(1),
            faces: ci.face_count,
            // The D3D11 path sees the proxies: one mip, one sample.
            mip_count: 1,
            sample_count: 1,
            format: told,
            next_index: 0,
            acquired: Default::default(),
            last_released: None,
            vk: None,
            d12: Some(Images {
                app,
                proxies,
                format,
                proxy_format,
                samples,
                mips,
                layers,
                faces: ci.face_count,
                fence: self.fence12.clone(),
                last: self.last.clone(),
            }),
            gl: None,
        })
    }

    /// A shared D3D11 texture and the same texture opened in the app's device.
    unsafe fn proxy(
        &self,
        d11: &ID3D11Device,
        w: u32,
        h: u32,
        layers: u32,
        dxgi: DXGI_FORMAT,
    ) -> Result<(ID3D11Texture2D, ID3D12Resource), String> {
        let (tex, handle) = crate::vkd3d::shared_texture(d11, w, h, layers, dxgi)?;
        let mut r: Option<ID3D12Resource> = None;
        let opened = self.device.OpenSharedHandle(handle, &mut r);
        let _ = CloseHandle(handle);
        opened.map_err(|e| format!("OpenSharedHandle: {e}"))?;
        Ok((tex, r.ok_or("no resource")?))
    }

    /// Room for `size` bytes of depth on the way to the proxies.
    unsafe fn staging(&mut self, size: u64) -> windows::core::Result<ID3D12Resource> {
        if let Some((b, s)) = &self.staging {
            if *s >= size {
                return Ok(b.clone());
            }
        }
        // The old buffer may still be in use.
        wait(&self.fence12, self.value);
        self.staging = None;
        let size = size.next_power_of_two();
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut r: Option<ID3D12Resource> = None;
        self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut r)?;
        let r = r.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        self.staging = Some((r.clone(), size));
        Ok(r)
    }

    /// Copy this frame's images into their proxies on the app's queue and
    /// make the D3D11 context wait for it. Returns the value to signal once
    /// the D3D11 side has read them.
    pub fn copy(&mut self, sources: &[&EyeSource]) -> Option<u64> {
        let mut copies: Vec<D12Copy> = Vec::new();
        for c in sources.iter().filter_map(|s| s.d12.as_ref()) {
            if !copies.contains(c) {
                copies.push(c.clone());
            }
        }
        if copies.is_empty() {
            return None;
        }
        match unsafe { self.record_and_submit(&copies) } {
            Ok(v) => {
                unsafe {
                    let _ = self.ctx4.Wait(&self._fence, v);
                }
                Some(v + 1)
            }
            Err(e) => {
                xlog!("D3D12 frame copy failed: {e:?}");
                None
            }
        }
    }

    /// The D3D11 side has read the proxies (its copies are queued): signal it.
    pub fn read_done(&mut self, value: u64) {
        unsafe {
            let _ = self.ctx4.Signal(&self._fence, value);
            if let Ok(ctx) = self.ctx4.cast::<ID3D11DeviceContext>() {
                ctx.Flush();
            }
        }
        self.read = value;
    }

    unsafe fn record_and_submit(&mut self, copies: &[D12Copy]) -> windows::core::Result<u64> {
        // Depth goes through the staging buffer: plane 0 of each slice's mip
        // 0, one placed footprint after another.
        let mut depth_bytes = 0u64;
        let mut footprints: Vec<Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>> = Vec::new();
        for c in copies {
            let mut fps = Vec::new();
            if c.depth() {
                let desc = c.app.GetDesc();
                for l in c.first_layer..c.first_layer + c.layers {
                    let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                    let mut total = 0u64;
                    self.device.GetCopyableFootprints(&desc, l * c.mips, 1, 0, Some(&mut fp), None, None, Some(&mut total));
                    fp.Offset = depth_bytes;
                    depth_bytes = (depth_bytes + total + 511) & !511;
                    fps.push(fp);
                }
            }
            footprints.push(fps);
        }
        let staging = if depth_bytes > 0 { Some(self.staging(depth_bytes)?) } else { None };

        let i = self.next;
        self.next = (self.next + 1) % IN_FLIGHT;
        wait(&self.fence12, self.in_flight[i]);
        let (alloc, list) = (&self.allocators[i], &self.lists[i]);
        alloc.Reset()?;
        list.Reset(alloc, None)?;

        // Each resource once, whichever eyes or layers use it.
        let mut before: Vec<D3D12_RESOURCE_BARRIER> = Vec::new();
        let mut after: Vec<D3D12_RESOURCE_BARRIER> = Vec::new();
        let mut seen: Vec<*mut std::ffi::c_void> = Vec::new();
        for c in copies {
            let msaa = c.samples > 1;
            let app_state =
                if c.depth() { D3D12_RESOURCE_STATE_DEPTH_WRITE } else { D3D12_RESOURCE_STATE_RENDER_TARGET };
            let src = if msaa { D3D12_RESOURCE_STATE_RESOLVE_SOURCE } else { D3D12_RESOURCE_STATE_COPY_SOURCE };
            let dst = if msaa { D3D12_RESOURCE_STATE_RESOLVE_DEST } else { D3D12_RESOURCE_STATE_COPY_DEST };
            for (r, from, to) in [(&c.app, app_state, src), (&c.proxy, D3D12_RESOURCE_STATE_COMMON, dst)] {
                if !seen.contains(&r.as_raw()) {
                    seen.push(r.as_raw());
                    before.push(transition(r, from, to));
                    after.push(transition(r, to, from));
                }
            }
        }
        if let Some(s) = &staging {
            before.push(transition(s, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST));
            after.push(transition(s, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON));
        }
        list.ResourceBarrier(&before);
        for (c, fps) in copies.iter().zip(&footprints) {
            if c.depth() {
                let s = staging.as_ref().unwrap();
                for (l, fp) in (c.first_layer..).zip(fps) {
                    list.CopyTextureRegion(&placed(s, *fp), 0, 0, 0, &subresource(&c.app, l * c.mips), None);
                }
            } else if c.samples > 1 {
                for l in c.first_layer..c.first_layer + c.layers {
                    list.ResolveSubresource(&c.proxy, l, &c.app, l * c.mips, c.proxy_format);
                }
            } else {
                for l in c.first_layer..c.first_layer + c.layers {
                    list.CopyTextureRegion(&subresource(&c.proxy, l), 0, 0, 0, &subresource(&c.app, l * c.mips), None);
                }
            }
        }
        if let Some(s) = &staging {
            list.ResourceBarrier(&[transition(s, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            for (c, fps) in copies.iter().zip(&footprints) {
                for (l, fp) in (c.first_layer..).zip(fps) {
                    // The same bytes, read as the proxy's format.
                    let mut fp = *fp;
                    fp.Footprint.Format = c.proxy_format;
                    list.CopyTextureRegion(&subresource(&c.proxy, l), 0, 0, 0, &placed(s, fp), None);
                }
            }
        }
        list.ResourceBarrier(&after);
        list.Close()?;

        // Wait until the D3D11 side has read the last copies; signal this one.
        if self.read > 0 {
            self.queue.Wait(&self.fence12, self.read)?;
        }
        self.queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>()?)]);
        self.value = self.value.max(self.read) + 1;
        self.queue.Signal(&self.fence12, self.value)?;
        self.in_flight[i] = self.value;
        self.last.store(self.value, Ordering::SeqCst);
        Ok(self.value)
    }
}
