//! The frame hub on Linux (the twin of crate::d3d's compositor): at
//! xrEndFrame the projection layer's eyes are copied, on the app's queue,
//! into a ring of exportable images on the app's VkDevice (side by side,
//! MSAA resolved), quad layers and focus views into rings of their own and
//! depth into float images; then one exportable timeline semaphore is
//! signalled, and `Shared::slot` says where everything is. The window opens
//! the images and the semaphore by file descriptor on a compushady Vulkan
//! device of its own on the same GPU (crate::canvas::vulkan), and its queue
//! waits on the semaphore: the app never waits for the window.
//!
//! The images are made as compushady makes the image it imports them into
//! (OPAQUE_FD needs the same create parameters on both sides): the usage the
//! format allows, no flags, shared CONCURRENT across the queue families a
//! compushady device on this GPU uses. They rest in GENERAL, as compushady's
//! images do, and pass to and from the external queue family around each
//! copy. Without timeline semaphores (a v1 app's own device) the copies are
//! waited for on the CPU before the slot moves on.

use super::{has_stencil, EyeSource, Fence, Handle, FRAME_TIMEOUT};
use crate::shared::{turned_rect, DepthInfo, FrameBlend, QuadMeta, Shared, Shape, NO_PROJECTION};
use crate::xlog;
use ash::vk;
use std::cell::Cell;
use std::ffi::CStr;
use std::sync::Arc;
use xrmimic_core::math::{Fov, Pose};

/// Frames go round a ring of this many images (and command buffers).
pub const RING: usize = 3;
const MEMORY: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
const SEMAPHORE: vk::ExternalSemaphoreHandleTypeFlags = vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD;
/// Retired rings stay this many frames, so a window opening them meanwhile
/// does not get a closed (or reused) file descriptor.
const LINGER: u64 = 30;

/// A window could show the frames: there is a display and the headset is not
/// hidden or without a window (XRMIMIC_WINDOW=off), or the headset is
/// xrmimic-server's (XRMIMIC_SERVER: its window or its control API reads
/// them). XRMIMIC_HUB=1 turns the hub on anyway, =0 off.
pub fn wanted() -> bool {
    match std::env::var("XRMIMIC_HUB").as_deref() {
        Ok("1") => return true,
        Ok("0") => return false,
        _ => {}
    }
    if crate::remote::wanted() {
        return true;
    }
    let set = |v: &str| std::env::var_os(v).is_some_and(|d| !d.is_empty() && d != "0");
    (set("WAYLAND_DISPLAY") || set("DISPLAY")) && !set("XRMIMIC_HIDDEN") && !crate::ui::off()
}

/// The app's device, as the hub needs it.
pub struct AppDevice<'a> {
    pub instance: &'a ash::Instance,
    pub device: &'a ash::Device,
    pub physical: vk::PhysicalDevice,
    pub queue: vk::Queue,
    pub family: u32,
    /// The device has timeline semaphores (the runtime created it).
    pub timeline: bool,
}

/// RING exportable images of one size and format, and their descriptors.
struct Ring {
    device: ash::Device,
    images: Vec<vk::Image>,
    memories: Vec<vk::DeviceMemory>,
    handles: Vec<Handle>,
    w: u32,
    h: u32,
    format: vk::Format,
    generation: u64,
    /// Written before (else its contents are undefined, UNDEFINED layout).
    used: [Cell<bool>; RING],
}

impl Drop for Ring {
    fn drop(&mut self) {
        unsafe {
            for i in &self.images {
                self.device.destroy_image(*i, None);
            }
            for m in &self.memories {
                self.device.free_memory(*m, None);
            }
            for h in &self.handles {
                libc::close(h.fd);
            }
        }
    }
}

pub struct Hub {
    instance: ash::Instance,
    device: ash::Device,
    physical: vk::PhysicalDevice,
    queue: vk::Queue,
    family: u32,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    mem_fd: ash::khr::external_memory_fd::Device,
    pool: vk::CommandPool,
    cmds: Vec<vk::CommandBuffer>,
    done: Vec<Fence>,
    /// The shared timeline semaphore and its descriptor (null and -1: the
    /// copies are waited for on the CPU).
    semaphore: vk::Semaphore,
    semaphore_fd: i32,
    /// The queue families the images are shared across (empty: EXCLUSIVE).
    families: Vec<u32>,
    uuid: [u8; 16],
    shared: Arc<Shared>,
    eyes: Option<Ring>,
    focus: Option<Ring>,
    quads: Vec<Ring>,
    depth: Vec<Option<Ring>>,
    retired: Vec<(u64, Ring)>,
    generation: u64,
    /// The ring slot (and command buffer) of the next frame.
    next: usize,
    value: u64,
    frames: u64,
    /// Depth goes image -> buffer -> float image; this buffer grows as needed.
    staging: Option<(vk::Buffer, vk::DeviceMemory, u64)>,
}

// The app's queue is used only from its own xrEndFrame calls, under the
// runtime lock (as crate::vk's run_once does).
unsafe impl Send for Hub {}

impl Drop for Hub {
    fn drop(&mut self) {
        unsafe {
            let d = &self.device;
            for f in &self.done {
                f.destroy(d);
            }
            d.destroy_command_pool(self.pool, None);
            if let Some((b, m, _)) = self.staging.take() {
                d.destroy_buffer(b, None);
                d.free_memory(m, None);
            }
            // The descriptors go with the rings; the slot forgets them first.
            {
                let mut slot = self.shared.slot.lock().unwrap();
                slot.handles.clear();
                slot.fence = -1;
                slot.quads.clear();
                slot.depth.clear();
                slot.focus = None;
            }
            self.eyes = None;
            self.focus = None;
            self.quads.clear();
            self.depth.clear();
            self.retired.clear();
            if self.semaphore != vk::Semaphore::null() {
                d.destroy_semaphore(self.semaphore, None);
                libc::close(self.semaphore_fd);
            }
        }
    }
}

/// A device-level function the device has (its extension enabled).
unsafe fn has_fn(instance: &ash::Instance, device: &ash::Device, name: &CStr) -> bool {
    (instance.fp_v1_0().get_device_proc_addr)(device.handle(), name.as_ptr()).is_some()
}

/// The queue families a compushady Vulkan device on `physical` uses, in its
/// order (compushady's plan_queues): the main family, then those of its
/// compute and copy queues. With one family its resources are EXCLUSIVE.
pub(crate) unsafe fn compushady_families(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Vec<u32> {
    use vk::QueueFlags as F;
    let fams = instance.get_physical_device_queue_family_properties(physical);
    let Some(main) = fams
        .iter()
        .position(|f| f.queue_flags.contains(F::GRAPHICS | F::COMPUTE))
        .or_else(|| fams.iter().position(|f| f.queue_flags.contains(F::COMPUTE)))
        .map(|f| f as u32)
    else {
        return Vec::new();
    };
    // Extra queues need timeline semaphores (Vulkan 1.2, which has them all).
    let api = instance.get_physical_device_properties(physical).api_version;
    if vk::api_version_major(api) == 1 && vk::api_version_minor(api) < 2 {
        return Vec::new();
    }
    let flags = |f: u32| fams[f as usize].queue_flags;
    let count = |f: u32| fams[f as usize].queue_count;
    let transfer_only = |f: u32| {
        flags(f).contains(F::TRANSFER)
            && !flags(f).intersects(F::GRAPHICS | F::COMPUTE | F::VIDEO_DECODE_KHR | F::VIDEO_ENCODE_KHR | F::OPTICAL_FLOW_NV)
    };
    let granular = |f: u32| {
        let g = fams[f as usize].min_image_transfer_granularity;
        (g.width, g.height, g.depth) == (1, 1, 1)
    };
    let all = || (0..fams.len() as u32).filter(|&f| count(f) > 0);
    let mut queues: Vec<(u32, u32)> = vec![(main, 0)];
    let next = |queues: &[(u32, u32)], f: u32| {
        let used = queues.iter().filter(|q| q.0 == f).count() as u32;
        (used < count(f)).then_some((f, used))
    };
    let compute = all()
        .find(|&f| flags(f).contains(F::COMPUTE) && !flags(f).contains(F::GRAPHICS))
        .map(|f| (f, 0))
        .or_else(|| next(&queues, main))
        .or_else(|| all().find(|&f| f != main && flags(f).contains(F::COMPUTE)).map(|f| (f, 0)));
    if let Some(q) = compute {
        queues.push(q);
    }
    let copy = all()
        .find(|&f| transfer_only(f) && granular(f))
        .map(|f| (f, 0))
        .or_else(|| compute.and_then(|(f, _)| next(&queues, f)))
        .or_else(|| next(&queues, main))
        .or_else(|| all().find(|&f| flags(f).intersects(F::GRAPHICS | F::COMPUTE) && !queues.iter().any(|q| q.0 == f)).map(|f| (f, 0)));
    if let Some(q) = copy {
        queues.push(q);
    }
    let mut out: Vec<u32> = Vec::new();
    for (f, _) in queues {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    if out.len() > 1 {
        out
    } else {
        Vec::new()
    }
}

/// The usage compushady gives a texture of a format with these optimal-tiling
/// features (not depth, not mutable, one sample: its texture_usage).
pub(crate) fn compushady_usage(f: vk::FormatFeatureFlags) -> vk::ImageUsageFlags {
    use vk::FormatFeatureFlags as F;
    let mut usage = vk::ImageUsageFlags::empty();
    if f.contains(F::TRANSFER_SRC | F::TRANSFER_DST) {
        usage |= vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
    }
    if f.contains(F::SAMPLED_IMAGE) {
        usage |= vk::ImageUsageFlags::SAMPLED;
    }
    if f.contains(F::STORAGE_IMAGE) {
        usage |= vk::ImageUsageFlags::STORAGE;
    }
    if f.contains(F::COLOR_ATTACHMENT) {
        usage |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
    }
    usage
}

/// The format a depth image's values go into (the window reads them as it);
/// None for those it cannot have (D24's depth copies out packed).
fn depth_ring_format(f: vk::Format) -> Option<vk::Format> {
    match f {
        vk::Format::D32_SFLOAT | vk::Format::D32_SFLOAT_S8_UINT => Some(vk::Format::R32_SFLOAT),
        vk::Format::D16_UNORM => Some(vk::Format::R16_UNORM),
        _ => None,
    }
}

/// The app's image layers one copy reads.
#[derive(Clone, Copy, PartialEq)]
struct Src {
    image: vk::Image,
    first: u32,
    layers: u32,
    depth: bool,
    stencil: bool,
}

impl Hub {
    pub unsafe fn new(app: &AppDevice, shared: Arc<Shared>) -> Result<Hub, String> {
        let (instance, device) = (app.instance, app.device);
        if !has_fn(instance, device, c"vkGetMemoryFdKHR") {
            return Err("the app's device has no VK_KHR_external_memory_fd".into());
        }
        let families = compushady_families(instance, app.physical);
        if !families.is_empty() && !families.contains(&app.family) {
            return Err(format!("the app's queue family {} is not one the window shares images across ({families:?})", app.family));
        }
        let mut id = vk::PhysicalDeviceIDProperties::default();
        let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
        instance.get_physical_device_properties2(app.physical, &mut p2);
        let uuid = id.device_uuid;
        let (mut semaphore, mut semaphore_fd) = (vk::Semaphore::null(), -1);
        if app.timeline && has_fn(instance, device, c"vkGetSemaphoreFdKHR") {
            let mut ty = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            let info = vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(SEMAPHORE).push_next(&mut ty);
            let mut props = vk::ExternalSemaphoreProperties::default();
            instance.get_physical_device_external_semaphore_properties(app.physical, &info, &mut props);
            if props.external_semaphore_features.contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE) {
                let mut ty = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE).initial_value(0);
                let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(SEMAPHORE);
                let made = device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut ty).push_next(&mut export), None)
                    .map_err(|e| format!("timeline semaphore: {e}"))?;
                let sem_fd = ash::khr::external_semaphore_fd::Device::new(instance, device);
                match sem_fd.get_semaphore_fd(&vk::SemaphoreGetFdInfoKHR::default().semaphore(made).handle_type(SEMAPHORE)) {
                    Ok(fd) => (semaphore, semaphore_fd) = (made, fd),
                    Err(e) => {
                        device.destroy_semaphore(made, None);
                        xlog!("headset window frames: exporting the timeline semaphore failed ({e}): CPU waits");
                    }
                }
            }
        }
        let pool = device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(app.family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
            .map_err(|e| format!("command pool: {e}"))?;
        let mut hub = Hub {
            instance: instance.clone(),
            device: device.clone(),
            physical: app.physical,
            queue: app.queue,
            family: app.family,
            mem_props: instance.get_physical_device_memory_properties(app.physical),
            mem_fd: ash::khr::external_memory_fd::Device::new(instance, device),
            pool,
            cmds: Vec::new(),
            done: Vec::new(),
            semaphore,
            semaphore_fd,
            families,
            uuid,
            shared,
            eyes: None,
            focus: None,
            quads: Vec::new(),
            depth: Vec::new(),
            retired: Vec::new(),
            generation: 0,
            next: 0,
            value: 0,
            frames: 0,
            staging: None,
        };
        hub.cmds = device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(RING as u32),
            )
            .map_err(|e| format!("command buffers: {e}"))?;
        for _ in 0..RING {
            hub.done.push(Fence::new(device).map_err(|e| format!("fence: {e}"))?);
        }
        xlog!(
            "headset window frames: exportable images on the app's device (families {:?}; {})",
            hub.families,
            if hub.timeline() { "a shared timeline semaphore" } else { "no timeline semaphores: CPU waits" }
        );
        // The window opens its device on the app's GPU now, before any frame.
        {
            let mut slot = hub.shared.slot.lock().unwrap();
            slot.uuid = hub.uuid;
            slot.families = hub.families.clone();
        }
        Ok(hub)
    }

    /// Wait until no copy of ours reads the app's images any more.
    pub fn finish(&self) {
        for f in &self.done {
            let _ = unsafe { f.wait(&self.device, u64::MAX) };
        }
    }

    /// The copies are signalled on a shared timeline semaphore.
    fn timeline(&self) -> bool {
        self.semaphore != vk::Semaphore::null()
    }

    fn memory_type(&self, bits: u32, want: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem_props.memory_type_count)
            .find(|&i| bits & (1 << i) != 0 && self.mem_props.memory_types[i as usize].property_flags.contains(want))
    }

    /// The queue family ownership the images are written under: the app's
    /// family when they are EXCLUSIVE, none when CONCURRENT.
    fn own_family(&self) -> u32 {
        if self.families.is_empty() {
            self.family
        } else {
            vk::QUEUE_FAMILY_IGNORED
        }
    }

    /// A ring of RING exportable `format` images, `w` x `h`.
    unsafe fn make_ring(&mut self, w: u32, h: u32, format: vk::Format) -> Result<Ring, String> {
        let d = self.device.clone();
        let features = self.instance.get_physical_device_format_properties(self.physical, format).optimal_tiling_features;
        let usage = compushady_usage(features);
        if !usage.contains(vk::ImageUsageFlags::TRANSFER_DST) {
            return Err(format!("{format:?} images cannot be copied into"));
        }
        let mut ring = Ring {
            device: d.clone(),
            images: Vec::new(),
            memories: Vec::new(),
            handles: Vec::new(),
            w,
            h,
            format,
            generation: 0,
            used: Default::default(),
        };
        let sharing = if self.families.is_empty() { vk::SharingMode::EXCLUSIVE } else { vk::SharingMode::CONCURRENT };
        for _ in 0..RING {
            let mut ext = vk::ExternalMemoryImageCreateInfo::default().handle_types(MEMORY);
            let info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(format)
                .extent(vk::Extent3D { width: w, height: h, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(usage)
                .sharing_mode(sharing)
                .queue_family_indices(&self.families)
                .initial_layout(vk::ImageLayout::UNDEFINED)
                .push_next(&mut ext);
            let image = d.create_image(&info, None).map_err(|e| format!("vkCreateImage: {e}"))?;
            let req = d.get_image_memory_requirements(image);
            let Some(ty) = self.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL) else {
                d.destroy_image(image, None);
                return Err("no device-local memory type".into());
            };
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(MEMORY);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(ty)
                .push_next(&mut export)
                .push_next(&mut dedicated);
            let memory = match d.allocate_memory(&alloc, None) {
                Ok(m) => m,
                Err(e) => {
                    d.destroy_image(image, None);
                    return Err(format!("exportable memory: {e}"));
                }
            };
            ring.images.push(image);
            ring.memories.push(memory);
            d.bind_image_memory(image, memory, 0).map_err(|e| format!("vkBindImageMemory: {e}"))?;
            let fd = self
                .mem_fd
                .get_memory_fd(&vk::MemoryGetFdInfoKHR::default().memory(memory).handle_type(MEMORY))
                .map_err(|e| format!("vkGetMemoryFdKHR: {e}"))?;
            ring.handles.push(Handle { fd, width: w, height: h, format: format.as_raw(), size: req.size, memory_type: ty });
        }
        self.generation += 1;
        ring.generation = self.generation;
        xlog!("headset window ring {RING} x {w}x{h} {format:?} (generation {})", self.generation);
        Ok(ring)
    }

    /// Keep `ring` a while (the window may be opening it), then let it go.
    fn retire(&mut self, ring: Option<Ring>) {
        if let Some(r) = ring {
            self.retired.push((self.frames, r));
        }
    }

    /// Room for `size` bytes of depth on the way to the float images.
    unsafe fn staging(&mut self, size: u64) -> Result<vk::Buffer, vk::Result> {
        if let Some((b, _, s)) = self.staging {
            if s >= size {
                return Ok(b);
            }
        }
        let d = &self.device;
        for f in &self.done {
            f.wait(d, FRAME_TIMEOUT)?;
        }
        if let Some((b, m, _)) = self.staging.take() {
            d.destroy_buffer(b, None);
            d.free_memory(m, None);
        }
        let size = size.next_power_of_two();
        let buf = d.create_buffer(
            &vk::BufferCreateInfo::default()
                .size(size)
                .usage(vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST),
            None,
        )?;
        // Kept from here on (room for nothing yet), so a failure leaks nothing.
        self.staging = Some((buf, vk::DeviceMemory::null(), 0));
        let req = d.get_buffer_memory_requirements(buf);
        let ty = self
            .memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .ok_or(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)?;
        let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None)?;
        self.staging = Some((buf, mem, 0));
        d.bind_buffer_memory(buf, mem, 0)?;
        self.staging = Some((buf, mem, size));
        Ok(buf)
    }

    /// Copy the frame's eyes, layers and depth into the rings, signal the
    /// semaphore and tell the window where things are. `eyes` and `views`:
    /// the projection layer's, 2, or 4 with quad views (the context views,
    /// then the focus views). `flipped`: depth is read upside down.
    /// `started`: when the frame did. Without eyes the window shows the
    /// other layers over nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn submit(
        &mut self,
        eyes: &[EyeSource],
        views: &[(Pose, Fov)],
        quads: &[(EyeSource, QuadMeta)],
        depths: &[(usize, EyeSource, DepthInfo)],
        blend: FrameBlend,
        flipped: bool,
        started: i64,
    ) {
        self.frames += 1;
        let frames = self.frames;
        self.retired.retain(|(at, _)| frames - at < LINGER);
        let done = if eyes.is_empty() && quads.is_empty() && self.eyes.is_none() {
            Err(NO_PROJECTION.into())
        } else {
            unsafe { self.submit_frame(eyes, views, quads, depths, blend, flipped, started) }
        };
        if let Err(e) = done {
            self.shared.slot.lock().unwrap().blank(started, &e);
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn submit_frame(
        &mut self,
        eyes: &[EyeSource],
        views: &[(Pose, Fov)],
        quads: &[(EyeSource, QuadMeta)],
        depths: &[(usize, EyeSource, DepthInfo)],
        blend: FrameBlend,
        flipped: bool,
        started: i64,
    ) -> Result<(), String> {
        let (eyes, focus) = eyes.split_at(eyes.len().min(2));
        let (views, focus_views) = views.split_at(views.len().min(2));
        // Depth: float images the size of the app's whole depth image (MSAA
        // and D24 depth are not taken).
        for (i, (_, src, _)) in depths.iter().enumerate() {
            let Some(format) = depth_ring_format(src.format).filter(|_| src.samples <= 1) else { continue };
            let fits = self.depth.get(i).and_then(|r| r.as_ref()).is_some_and(|r| r.w == src.width && r.h == src.height && r.format == format);
            if !fits {
                let ring = match self.make_ring(src.width, src.height, format) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        xlog!("depth ring {i} ({}x{} {format:?}): {e}", src.width, src.height);
                        None
                    }
                };
                if self.depth.len() <= i {
                    self.depth.resize_with(i + 1, || None);
                }
                let old = std::mem::replace(&mut self.depth[i], ring);
                self.retire(old);
            }
        }
        // Quad rings follow their layers; a cube's six faces side by side.
        let faces = |m: &QuadMeta| if matches!(m.shape, Shape::Cube) { 6 } else { 1 };
        for (i, (src, meta)) in quads.iter().enumerate() {
            let w = src.rect.extent.width.max(1) as u32 * faces(meta);
            let h = src.rect.extent.height.max(1) as u32;
            if self.quads.get(i).is_some_and(|r| r.w == w && r.h == h && r.format == src.format) {
                continue;
            }
            let ring = self.make_ring(w, h, src.format).map_err(|e| format!("quad layer {i} ring: {e}"))?;
            if i < self.quads.len() {
                let old = std::mem::replace(&mut self.quads[i], ring);
                self.retire(Some(old));
            } else {
                self.quads.push(ring);
            }
        }
        // The focus views' ring: both side by side, each as wide as the wider.
        let focus_size = (!focus.is_empty()).then(|| {
            let w = focus.iter().map(|e| e.rect.extent.width.max(1) as u32).max().unwrap();
            let h = focus.iter().map(|e| e.rect.extent.height.max(1) as u32).max().unwrap();
            (w, h)
        });
        if let Some((w, h)) = focus_size {
            if !self.focus.as_ref().is_some_and(|r| r.w == w * 2 && r.h == h && r.format == focus[0].format) {
                let ring = self.make_ring(w * 2, h, focus[0].format).map_err(|e| format!("focus views ring: {e}"))?;
                let old = self.focus.replace(ring);
                self.retire(old);
            }
        }
        // The eyes' ring, side by side.
        let (eye_w, eye_h, format) = match (eyes.first(), &self.eyes) {
            (Some(first), _) => (
                eyes.iter().map(|e| e.rect.extent.width.max(1) as u32).max().unwrap(),
                eyes.iter().map(|e| e.rect.extent.height.max(1) as u32).max().unwrap(),
                first.format,
            ),
            (None, Some(r)) => (r.w / 2, r.h, r.format),
            (None, None) => {
                let d = crate::headset::device();
                (d.eye_width, d.eye_height, vk::Format::R8G8B8A8_SRGB)
            }
        };
        // What the copies below do not cover is empty, not an older frame's.
        let covered = |e: &EyeSource| (e.rect.extent.width, e.rect.extent.height, e.format) == (eye_w as i32, eye_h as i32, format);
        let clear = eyes.len() < 2 || !eyes.iter().all(covered);
        if !self.eyes.as_ref().is_some_and(|r| r.w == eye_w * 2 && r.h == eye_h && r.format == format) {
            let ring = self.make_ring(eye_w * 2, eye_h, format).map_err(|e| format!("eyes ring: {e}"))?;
            {
                let mut slot = self.shared.slot.lock().unwrap();
                slot.handles = ring.handles.clone();
                slot.fence = self.semaphore_fd;
                slot.latest = 0;
                slot.latest_value = 0;
                slot.generation = ring.generation;
                slot.eye_w = eye_w;
                slot.eye_h = eye_h;
                slot.format = format.as_raw();
                slot.uuid = self.uuid;
                slot.families = self.families.clone();
            }
            let old = self.eyes.replace(ring);
            self.retire(old);
        }

        let k = self.next;
        let d = self.device.clone();
        // Depth goes through the staging buffer, one image after another.
        let mut depth_bytes = 0u64;
        let mut depth_at = Vec::new();
        for (i, (_, src, _)) in depths.iter().enumerate() {
            match self.depth.get(i).and_then(|r| r.as_ref()) {
                Some(r) if depth_ring_format(src.format) == Some(r.format) && src.samples <= 1 => {
                    depth_at.push(Some(depth_bytes));
                    let texel = if r.format == vk::Format::R16_UNORM { 2 } else { 4 };
                    depth_bytes += (r.w as u64 * r.h as u64 * texel + 255) & !255;
                }
                _ => depth_at.push(None),
            }
        }
        let staging = if depth_bytes > 0 { Some(self.staging(depth_bytes).map_err(|e| format!("depth staging: {e}"))?) } else { None };
        self.done[k].wait(&d, FRAME_TIMEOUT).map_err(|e| format!("the copy {RING} frames ago: {e}"))?;
        let cmd = self.cmds[k];
        d.reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty()).map_err(|e| e.to_string())?;
        d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))
            .map_err(|e| e.to_string())?;

        // What is read: the app's images, each layer range once.
        let mut srcs: Vec<Src> = Vec::new();
        let mut add = |s: Src| {
            if !srcs.contains(&s) {
                srcs.push(s);
            }
        };
        let colour = |e: &EyeSource, first: u32, layers: u32| Src { image: e.image, first, layers, depth: false, stencil: false };
        for e in eyes.iter().chain(focus) {
            add(colour(e, e.layer, 1));
        }
        for (e, m) in quads {
            let n = faces(m);
            add(colour(e, e.layer, n));
        }
        for ((_, e, _), at) in depths.iter().zip(&depth_at) {
            if at.is_some() {
                add(Src { image: e.image, first: e.layer, layers: 1, depth: true, stencil: has_stencil(e.format) });
            }
        }
        // What is written: this frame's image of each ring.
        let own = self.own_family();
        let mut rings: Vec<&Ring> = Vec::new();
        rings.extend(&self.eyes);
        if focus_size.is_some() {
            rings.extend(&self.focus);
        }
        rings.extend(self.quads.iter().take(quads.len()));
        for (r, at) in self.depth.iter().zip(&depth_at) {
            if at.is_some() {
                rings.extend(r);
            }
        }
        let src_range = |s: &Src| vk::ImageSubresourceRange {
            aspect_mask: if s.depth {
                vk::ImageAspectFlags::DEPTH | if s.stencil { vk::ImageAspectFlags::STENCIL } else { vk::ImageAspectFlags::empty() }
            } else {
                vk::ImageAspectFlags::COLOR
            },
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: s.first,
            layer_count: s.layers,
        };
        let src_layout = |s: &Src| {
            if s.depth {
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL
            } else {
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL
            }
        };
        let whole = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let barrier = |image, range, from, to, src_access, dst_access, src_q, dst_q| {
            vk::ImageMemoryBarrier::default()
                .src_access_mask(src_access)
                .dst_access_mask(dst_access)
                .old_layout(from)
                .new_layout(to)
                .src_queue_family_index(src_q)
                .dst_queue_family_index(dst_q)
                .image(image)
                .subresource_range(range)
        };
        let ignored = vk::QUEUE_FAMILY_IGNORED;
        let mut before = Vec::new();
        let mut after = Vec::new();
        for s in &srcs {
            let (r, l) = (src_range(s), src_layout(s));
            before.push(barrier(s.image, r, l, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::AccessFlags::MEMORY_WRITE, vk::AccessFlags::TRANSFER_READ, ignored, ignored));
            after.push(barrier(
                s.image,
                r,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                l,
                vk::AccessFlags::TRANSFER_READ,
                vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE,
                ignored,
                ignored,
            ));
        }
        for r in &rings {
            let image = r.images[k];
            // Back from the window (its contents kept), or new.
            before.push(if r.used[k].get() {
                barrier(image, whole, vk::ImageLayout::GENERAL, vk::ImageLayout::GENERAL, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE, vk::QUEUE_FAMILY_EXTERNAL, own)
            } else {
                barrier(image, whole, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE, ignored, ignored)
            });
            // To the window, in GENERAL, where compushady's images rest.
            after.push(barrier(image, whole, vk::ImageLayout::GENERAL, vk::ImageLayout::GENERAL, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::empty(), own, vk::QUEUE_FAMILY_EXTERNAL));
        }
        // Everything earlier on the queue (the app's drawing, the last
        // frames' use of the staging buffer) before these copies.
        let all = [vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ | vk::AccessFlags::TRANSFER_WRITE)];
        d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &all, &[], &before);

        let layers = |aspect, layer| vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: 0, base_array_layer: layer, layer_count: 1 };
        let colour_aspect = vk::ImageAspectFlags::COLOR;
        // One rectangle of a layer into (x, 0) of `dst`: copied, or resolved.
        let put = |e: &EyeSource, layer: u32, dst: vk::Image, x: u32| {
            let r = e.rect;
            let src_offset = vk::Offset3D { x: r.offset.x.max(0), y: r.offset.y.max(0), z: 0 };
            let extent = vk::Extent3D {
                width: (r.extent.width.max(0) as u32).min(e.width.saturating_sub(src_offset.x as u32)),
                height: (r.extent.height.max(0) as u32).min(e.height.saturating_sub(src_offset.y as u32)),
                depth: 1,
            };
            if extent.width == 0 || extent.height == 0 {
                return;
            }
            // (src offset, dst offset, extent) pieces: the whole rectangle,
            // or an upside-down one row by row, each into its mirror.
            let pieces: Vec<(vk::Offset3D, vk::Offset3D, vk::Extent3D)> = if e.flip {
                (0..extent.height)
                    .map(|y| {
                        (
                            vk::Offset3D { y: src_offset.y + y as i32, ..src_offset },
                            vk::Offset3D { x: x as i32, y: (extent.height - 1 - y) as i32, z: 0 },
                            vk::Extent3D { height: 1, ..extent },
                        )
                    })
                    .collect()
            } else {
                vec![(src_offset, vk::Offset3D { x: x as i32, y: 0, z: 0 }, extent)]
            };
            if e.samples > 1 {
                let regions: Vec<vk::ImageResolve> = pieces
                    .iter()
                    .map(|&(src_offset, dst_offset, extent)| vk::ImageResolve {
                        src_subresource: layers(colour_aspect, layer),
                        src_offset,
                        dst_subresource: layers(colour_aspect, 0),
                        dst_offset,
                        extent,
                    })
                    .collect();
                d.cmd_resolve_image(cmd, e.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, dst, vk::ImageLayout::GENERAL, &regions);
            } else {
                let regions: Vec<vk::ImageCopy> = pieces
                    .iter()
                    .map(|&(src_offset, dst_offset, extent)| vk::ImageCopy {
                        src_subresource: layers(colour_aspect, layer),
                        src_offset,
                        dst_subresource: layers(colour_aspect, 0),
                        dst_offset,
                        extent,
                    })
                    .collect();
                d.cmd_copy_image(cmd, e.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, dst, vk::ImageLayout::GENERAL, &regions);
            }
        };
        if let Some(ring) = &self.eyes {
            if clear {
                let written = [vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)];
                d.cmd_clear_color_image(cmd, ring.images[k], vk::ImageLayout::GENERAL, &vk::ClearColorValue::default(), &[whole]);
                d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &written, &[], &[]);
            }
            for (i, e) in eyes.iter().enumerate() {
                if e.format == ring.format {
                    put(e, e.layer, ring.images[k], i as u32 * eye_w);
                }
            }
        }
        if let (Some(ring), Some((fw, _))) = (&self.focus, focus_size) {
            for (i, e) in focus.iter().enumerate() {
                if e.format == ring.format {
                    put(e, e.layer, ring.images[k], i as u32 * fw);
                }
            }
        }
        for (i, (e, m)) in quads.iter().enumerate() {
            let ring = &self.quads[i];
            let n = faces(m);
            for f in 0..n {
                put(e, e.layer + f, ring.images[k], f * e.rect.extent.width.max(0) as u32);
            }
        }
        if let Some(staging) = staging {
            let mut back = Vec::new();
            for (i, ((_, e, _), at)) in depths.iter().zip(&depth_at).enumerate() {
                let (Some(offset), Some(Some(ring))) = (at, self.depth.get(i)) else { continue };
                let region = vk::BufferImageCopy {
                    buffer_offset: *offset,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: layers(vk::ImageAspectFlags::DEPTH, e.layer),
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D { width: ring.w, height: ring.h, depth: 1 },
                };
                d.cmd_copy_image_to_buffer(cmd, e.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, staging, &[region]);
                back.push((ring.images[k], ring.w, ring.h, ring.format, *offset, e.flip));
            }
            let b = [vk::BufferMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                .src_queue_family_index(ignored)
                .dst_queue_family_index(ignored)
                .buffer(staging)
                .offset(0)
                .size(vk::WHOLE_SIZE)];
            d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &b, &[]);
            for (image, w, h, format, offset, upside_down) in back {
                let texel = if format == vk::Format::R16_UNORM { 2 } else { 4 };
                let row = |y: u32, to: u32| vk::BufferImageCopy {
                    buffer_offset: offset + y as u64 * w as u64 * texel,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: layers(colour_aspect, 0),
                    image_offset: vk::Offset3D { x: 0, y: to as i32, z: 0 },
                    image_extent: vk::Extent3D { width: w, height: 1, depth: 1 },
                };
                let regions: Vec<vk::BufferImageCopy> = if flipped ^ upside_down {
                    // Upside down (all depth, or this view's: not both): each row into its mirror.
                    (0..h).map(|y| row(y, h - 1 - y)).collect()
                } else {
                    vec![vk::BufferImageCopy { image_extent: vk::Extent3D { width: w, height: h, depth: 1 }, ..row(0, 0) }]
                };
                d.cmd_copy_buffer_to_image(cmd, staging, image, vk::ImageLayout::GENERAL, &regions);
            }
        }
        d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[], &after);
        d.end_command_buffer(cmd).map_err(|e| e.to_string())?;

        self.value += 1;
        let cmds = [cmd];
        // Only once submitted: a failed submit leaves the images as they were.
        let written = || rings.iter().for_each(|r| r.used[k].set(true));
        if self.timeline() {
            let signals = [self.value];
            let mut timeline = vk::TimelineSemaphoreSubmitInfo::default().signal_semaphore_values(&signals);
            let sems = [self.semaphore];
            let submit = vk::SubmitInfo::default().push_next(&mut timeline).command_buffers(&cmds).signal_semaphores(&sems);
            self.done[k].submit(&d, self.queue, submit).map_err(|e| format!("vkQueueSubmit: {e}"))?;
            written();
        } else {
            let submit = vk::SubmitInfo::default().command_buffers(&cmds);
            self.done[k].submit(&d, self.queue, submit).map_err(|e| format!("vkQueueSubmit: {e}"))?;
            written();
            self.done[k].wait(&d, FRAME_TIMEOUT).map_err(|e| format!("the copy: {e}"))?;
        }
        self.next = (k + 1) % RING;

        let mut slot = self.shared.slot.lock().unwrap();
        slot.latest = k;
        slot.latest_value = self.value;
        slot.started = started;
        slot.no_picture = eyes.is_empty().then(|| NO_PROJECTION.into());
        slot.views = views.to_vec();
        slot.blend = blend;
        slot.focus = match (&self.focus, focus_size) {
            (Some(r), Some((w, h))) if focus.len() == 2 && focus_views.len() == 2 => Some(super::FocusSlot {
                handles: r.handles.clone(),
                generation: r.generation,
                eye_w: w,
                eye_h: h,
                views: focus_views.to_vec(),
            }),
            _ => None,
        };
        slot.quads = quads
            .iter()
            .enumerate()
            .map(|(i, (_, meta))| super::QuadSlot { handles: self.quads[i].handles.clone(), generation: self.quads[i].generation, meta: *meta })
            .collect();
        slot.depth = depths
            .iter()
            .zip(&depth_at)
            .enumerate()
            .filter_map(|(i, ((eye, src, info), at))| {
                at.as_ref()?;
                let r = self.depth.get(i)?.as_ref()?;
                Some(super::DepthSlot {
                    eye: *eye,
                    handles: r.handles.clone(),
                    generation: r.generation,
                    srv_format: r.format.as_raw(),
                    rect: turned_rect(
                        [src.rect.offset.x, src.rect.offset.y, src.rect.extent.width, src.rect.extent.height],
                        r.h as i32,
                        flipped ^ src.flip,
                    ),
                    info: *info,
                })
            })
            .collect();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! The hub on a Vulkan device of the test's own, its images and semaphore
    //! opened on a compushady Vulkan device as the window opens them.
    use super::*;

    struct App {
        _entry: ash::Entry,
        instance: ash::Instance,
        physical: vk::PhysicalDevice,
        device: ash::Device,
        family: u32,
        queue: vk::Queue,
        pool: vk::CommandPool,
    }

    /// A device as xrCreateVulkanDeviceKHR makes it, on the first GPU (None:
    /// no Vulkan GPU here).
    unsafe fn app() -> Option<App> {
        let entry = ash::Entry::load().ok()?;
        let ai = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_2);
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&ai), None).ok()?;
        let all = instance.enumerate_physical_devices().ok()?;
        let physical = all.iter().find(|&&p| instance.get_physical_device_properties(p).device_type != vk::PhysicalDeviceType::CPU)?;
        let family = instance
            .get_physical_device_queue_family_properties(*physical)
            .iter()
            .position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))? as u32;
        let names = [c"VK_KHR_external_memory_fd".as_ptr(), c"VK_KHR_external_semaphore_fd".as_ptr()];
        let prio = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&prio)];
        let mut f12 = vk::PhysicalDeviceVulkan12Features::default().timeline_semaphore(true);
        let device = instance
            .create_device(
                *physical,
                &vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&names).push_next(&mut f12),
                None,
            )
            .ok()?;
        let queue = device.get_device_queue(family, 0);
        let pool = device
            .create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family), None)
            .ok()?;
        Some(App { _entry: entry, instance, physical: *physical, device, family, queue, pool })
    }

    impl App {
        fn memory(&self, bits: u32) -> u32 {
            let props = unsafe { self.instance.get_physical_device_memory_properties(self.physical) };
            (0..props.memory_type_count)
                .find(|&i| bits & (1 << i) != 0 && props.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL))
                .unwrap()
        }

        /// A swapchain-like image (`layers` layers), left in `layout`.
        unsafe fn image(&self, w: u32, h: u32, layers: u32, format: vk::Format, usage: vk::ImageUsageFlags) -> vk::Image {
            let d = &self.device;
            let image = d
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(format)
                        .extent(vk::Extent3D { width: w, height: h, depth: 1 })
                        .mip_levels(1)
                        .array_layers(layers)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .usage(usage | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST),
                    None,
                )
                .unwrap();
            let req = d.get_image_memory_requirements(image);
            let mem = d
                .allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(self.memory(req.memory_type_bits)), None)
                .unwrap();
            d.bind_image_memory(image, mem, 0).unwrap();
            image
        }

        /// Clear the layers of `image` and leave it as the app leaves a
        /// swapchain image (attachment layout).
        unsafe fn clear(&self, image: vk::Image, colours: &[[f32; 4]], depth: Option<f32>) {
            let d = &self.device;
            let cmd = d
                .allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1))
                .unwrap()[0];
            d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
            let (aspect, layout, n) = match depth {
                Some(_) => (vk::ImageAspectFlags::DEPTH, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL, 1),
                None => (vk::ImageAspectFlags::COLOR, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, colours.len() as u32),
            };
            let range = |layer, count| vk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: 1, base_array_layer: layer, layer_count: count };
            let b = |from, to| {
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
                    .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)
                    .old_layout(from)
                    .new_layout(to)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range(0, n))
            };
            let all = vk::PipelineStageFlags::ALL_COMMANDS;
            d.cmd_pipeline_barrier(cmd, all, all, vk::DependencyFlags::empty(), &[], &[], &[b(vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL)]);
            match depth {
                Some(z) => d.cmd_clear_depth_stencil_image(
                    cmd,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &vk::ClearDepthStencilValue { depth: z, stencil: 0 },
                    &[range(0, 1)],
                ),
                None => {
                    for (i, c) in colours.iter().enumerate() {
                        d.cmd_clear_color_image(cmd, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &vk::ClearColorValue { float32: *c }, &[range(i as u32, 1)]);
                    }
                }
            }
            d.cmd_pipeline_barrier(cmd, all, all, vk::DependencyFlags::empty(), &[], &[], &[b(vk::ImageLayout::TRANSFER_DST_OPTIMAL, layout)]);
            d.end_command_buffer(cmd).unwrap();
            let cmds = [cmd];
            d.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&cmds)], vk::Fence::null()).unwrap();
            d.queue_wait_idle(self.queue).unwrap();
            d.free_command_buffers(self.pool, &cmds);
        }
    }

    fn eye(image: vk::Image, layer: u32, w: u32, h: u32, format: vk::Format) -> EyeSource {
        EyeSource {
            image,
            layer,
            rect: xr_rect(w, h),
            format,
            samples: 1,
            width: w,
            height: h,
            flip: false,
        }
    }

    fn xr_rect(w: u32, h: u32) -> openxr_sys::Rect2Di {
        openxr_sys::Rect2Di {
            offset: openxr_sys::Offset2Di { x: 0, y: 0 },
            extent: openxr_sys::Extent2Di { width: w as i32, height: h as i32 },
        }
    }

    /// One of the hub's images opened on the window's device, as the window does.
    unsafe fn open(device: &compushady::Device, h: &Handle, format: compushady::Format) -> compushady::Texture {
        crate::canvas::vulkan::import(device, &crate::canvas::vulkan::Native, h, Some(format), false).unwrap()
    }

    fn pixels(device: &compushady::Device, t: &compushady::Texture, texel: u32) -> Vec<u8> {
        use compushady::*;
        let rb = device.create_buffer(BufferDesc { size: t.size(), heap_type: HeapType::Readback, ..Default::default() }).unwrap();
        t.copy_to(&rb, &CopyRegion::default()).unwrap();
        rb.readback2d(t.row_pitch(), t.info().width(), t.info().height(), texel).unwrap()
    }

    #[test]
    fn the_window_device_reads_the_eyes_and_depth() {
        let Some(app) = (unsafe { app() }) else {
            eprintln!("no Vulkan GPU: skipped");
            return;
        };
        let (w, h) = (64u32, 32u32);
        let rgba = vk::Format::R8G8B8A8_UNORM;
        let shared = Arc::new(Shared::default());
        unsafe {
            let colour = app.image(w, h, 2, rgba, vk::ImageUsageFlags::COLOR_ATTACHMENT);
            let depth = app.image(w, h, 1, vk::Format::D32_SFLOAT, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT);
            let ad = AppDevice { instance: &app.instance, device: &app.device, physical: app.physical, queue: app.queue, family: app.family, timeline: true };
            let mut hub = Hub::new(&ad, shared.clone()).unwrap();
            // The window's device, on the app's GPU.
            let window = crate::canvas::vulkan::device_on(hub.uuid).unwrap();
            let eyes = [eye(colour, 0, w, h, rgba), eye(colour, 1, w, h, rgba)];
            let depths = [(0usize, eye(depth, 0, w, h, vk::Format::D32_SFLOAT), DepthInfo { min: 0.0, max: 1.0, near: 0.1, far: 100.0 })];
            let frames: [([[f32; 4]; 2], f32); 4] = [
                ([[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]], 0.25),
                ([[0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]], 0.5),
                ([[1.0, 1.0, 0.0, 1.0], [0.0, 1.0, 1.0, 1.0]], 0.75),
                ([[0.0, 0.0, 0.0, 1.0], [1.0, 0.0, 1.0, 1.0]], 1.0),
            ];
            // The window's canvas (its swapchain someone else's) on the same device.
            let mut canvas = crate::canvas::Canvas::new(&window).unwrap();
            let mut opened: Option<(u64, Vec<compushady::Texture>, Vec<compushady::Texture>, compushady::SharedTimeline)> = None;
            for (n, (cs, z)) in frames.iter().enumerate() {
                app.clear(colour, cs, None);
                app.clear(depth, &[], Some(*z));
                hub.submit(&eyes, &[], &[], &depths, FrameBlend::default(), false, n as i64);
                let slot = shared.slot.lock().unwrap().clone();
                assert_eq!(slot.handles.len(), RING);
                assert_eq!((slot.eye_w, slot.eye_h, slot.format), (w, h, rgba.as_raw()));
                assert_eq!(slot.latest, n % RING, "frame {n} in ring slot");
                assert!(slot.fence >= 0, "a shared timeline semaphore");
                assert_eq!(slot.depth.len(), 1);
                assert_eq!(slot.depth[0].srv_format, vk::Format::R32_SFLOAT.as_raw());
                // The window's queue families are those the images are shared across.
                let native = window.export_native().unwrap();
                let mut fams: Vec<u32> = Vec::new();
                for q in &native.handles[4..7] {
                    if *q != u64::MAX && !fams.contains(&(*q as u32)) {
                        fams.push(*q as u32);
                    }
                }
                let want = if fams.len() > 1 { fams } else { Vec::new() };
                assert_eq!(slot.families, want, "the window device's queue families");
                if opened.as_ref().is_none_or(|o| o.0 != slot.generation) {
                    let eyes: Vec<_> = slot.handles.iter().map(|h| open(&window, h, compushady::Format::R8G8B8A8_UNORM)).collect();
                    let depth: Vec<_> = slot.depth[0].handles.iter().map(|h| open(&window, h, compushady::Format::R32_FLOAT)).collect();
                    let fence = crate::canvas::vulkan::import_fence(&window, &slot).unwrap().expect("a timeline semaphore");
                    opened = Some((slot.generation, eyes, depth, fence));
                }
                let (_, ring, depth_ring, fence) = opened.as_ref().unwrap();
                window.queue(compushady::QueueKind::Main).wait_shared(fence, slot.latest_value).unwrap();
                assert!(fence.wait(slot.latest_value, Some(std::time::Duration::from_secs(5))).unwrap(), "the copy is signalled");
                let px = pixels(&window, &ring[slot.latest], 4);
                let at = |x: u32, y: u32| &px[((y * w * 2 + x) * 4) as usize..((y * w * 2 + x) * 4 + 4) as usize];
                let byte = |c: [f32; 4]| c.map(|v| (v * 255.0).round() as u8);
                for (x, y) in [(0, 0), (w - 1, h - 1), (w / 2, h / 2)] {
                    assert_eq!(at(x, y), byte(cs[0]), "frame {n}: left eye at {x},{y}");
                    assert_eq!(at(w + x, y), byte(cs[1]), "frame {n}: right eye at {x},{y}");
                }
                // The canvas opens the same frame.
                canvas.open(&slot);
                let seen = canvas.read_eyes(&slot, &shared).unwrap().unwrap();
                assert_eq!((seen.width, seen.height), (w * 2, h));
                let b = byte(cs[1]);
                assert_eq!(&seen.bgra[((w + 1) * 4) as usize..((w + 1) * 4 + 4) as usize], [b[2], b[1], b[0], 255], "frame {n}: the canvas's right eye");
                let d = pixels(&window, &depth_ring[slot.latest], 4);
                let v = f32::from_le_bytes(d[0..4].try_into().unwrap());
                let last = f32::from_le_bytes(d[d.len() - 4..].try_into().unwrap());
                assert_eq!((v, last), (*z, *z), "frame {n}: depth");
            }
            // A frame without a projection layer: nothing of the last one stays.
            let last = shared.slot.lock().unwrap().clone();
            hub.submit(&[], &[], &[], &[], FrameBlend::default(), false, 9);
            let slot = shared.slot.lock().unwrap().clone();
            assert_eq!((slot.no_picture.as_deref(), slot.started, slot.depth.len()), (Some(NO_PROJECTION), 9, 0));
            canvas.open(&slot);
            assert!(canvas.read_eyes(&slot, &shared).unwrap().unwrap().bgra.chunks(4).all(|p| p == [0, 0, 0, 255]), "cleared");
            assert!(canvas.read_eyes(&last, &shared).unwrap().is_some(), "the frame before is still whole");
            hub.submit(&[], &[], &[], &[], FrameBlend::default(), false, 10);
            hub.submit(&[], &[], &[], &[], FrameBlend::default(), false, 11);
            app.device.device_wait_idle().unwrap();
            assert!(canvas.read_eyes(&last, &shared).unwrap().is_none(), "its image may be written again");
            // The canvas draws (no swapchain: nothing to show it in).
            assert!(canvas.ensure((40, 30)).unwrap());
            let mut list = canvas.begin().unwrap();
            canvas.clear(&mut list, [0.0, 0.0, 1.0, 1.0]).unwrap();
            canvas.submit_to(list, None).unwrap();
            canvas.present_to(None).unwrap();
            let drawn = canvas.read_canvas().unwrap();
            assert_eq!((drawn.width, drawn.height, &drawn.bgra[0..4]), (40, 30, &[255u8, 0, 0, 255][..]), "the canvas drew");
            drop(canvas);
            drop(opened);
            drop(hub);
            app.device.device_wait_idle().unwrap();
        }
    }
}
