//! The Vulkan side on a fake driver: no GPU, and every call counted.
//! A function without a fake of its own answers VK_SUCCESS and does nothing.
use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// What the fake driver saw, and what it is told to do (each test runs on its
/// own thread, and so has its own).
#[derive(Default)]
struct Driver {
    /// Uses of a queue: vkQueueSubmit, vkQueueWaitIdle, vkDeviceWaitIdle.
    queue_uses: Vec<&'static str>,
    /// Images, buffers, memory, pools and fences made and not destroyed.
    alive: HashSet<u64>,
    /// Fences: signalled?
    fences: HashMap<u64, bool>,
    /// A wait without end on a fence nothing will signal.
    hung: bool,
    next: u64,
    fail_submits: u32,
    /// Allocations that work before they fail.
    allocations_left: Option<u32>,
    limits: vk::ImageFormatProperties,
    no_image: bool,
    /// Image copies to a buffer from an image with samples: undefined.
    samples: HashMap<u64, u32>,
    resolves: u32,
    msaa_buffer_copies: u32,
    /// Images that barriers moved out of UNDEFINED.
    from_undefined: Vec<u64>,
    extensions: Vec<&'static CStr>,
    timeline: bool,
}

thread_local!(static DRIVER: RefCell<Driver> = RefCell::default());

fn driver<R>(f: impl FnOnce(&mut Driver) -> R) -> R {
    DRIVER.with(|d| f(&mut d.borrow_mut()))
}

fn made() -> u64 {
    driver(|d| {
        d.next += 1;
        d.alive.insert(d.next);
        d.next
    })
}

fn gone(h: u64) {
    driver(|d| assert!(h == 0 || d.alive.remove(&h), "destroyed twice, or never made: {h}"))
}

unsafe extern "system" fn nothing() -> vk::Result {
    vk::Result::SUCCESS
}

unsafe extern "system" fn gipa(_: vk::Instance, name: *const std::ffi::c_char) -> vk::PFN_vkVoidFunction {
    fake(name)
}
unsafe extern "system" fn gdpa(_: vk::Device, name: *const std::ffi::c_char) -> vk::PFN_vkVoidFunction {
    fake(name)
}

type Alloc = *const vk::AllocationCallbacks<'static>;

unsafe fn fake(name: *const std::ffi::c_char) -> vk::PFN_vkVoidFunction {
    macro_rules! f {
        (|$($a:ident: $t:ty),*| $body:expr) => { f!(|$($a: $t),*| -> () { $body }) };
        (|$($a:ident: $t:ty),*| -> $r:ty $body:block) => {{
            unsafe extern "system" fn it($($a: $t),*) -> $r { $body }
            std::mem::transmute::<unsafe extern "system" fn($($t),*) -> $r, vk::PFN_vkVoidFunction>(it)
        }};
    }
    use vk::Result as R;
    match CStr::from_ptr(name).to_str().unwrap() {
        "vkGetDeviceProcAddr" => std::mem::transmute::<vk::PFN_vkGetDeviceProcAddr, vk::PFN_vkVoidFunction>(gdpa),
        "vkGetPhysicalDeviceProperties" => f!(|_p: vk::PhysicalDevice, o: *mut vk::PhysicalDeviceProperties| {
            *o = vk::PhysicalDeviceProperties { api_version: vk::API_VERSION_1_2, ..Default::default() }
        }),
        "vkGetPhysicalDeviceFormatProperties" => f!(|_p: vk::PhysicalDevice, _f: vk::Format, o: *mut vk::FormatProperties| {
            *o = vk::FormatProperties { optimal_tiling_features: vk::FormatFeatureFlags::from_raw(!0), ..Default::default() }
        }),
        "vkGetPhysicalDeviceMemoryProperties" => f!(|_p: vk::PhysicalDevice, o: *mut vk::PhysicalDeviceMemoryProperties| {
            let mut m = vk::PhysicalDeviceMemoryProperties { memory_type_count: 1, ..Default::default() };
            m.memory_types[0].property_flags = vk::MemoryPropertyFlags::from_raw(!0);
            *o = m
        }),
        "vkGetPhysicalDeviceImageFormatProperties" => f!(|_p: vk::PhysicalDevice, _f: vk::Format, _t: vk::ImageType, _l: vk::ImageTiling, _u: vk::ImageUsageFlags, _c: vk::ImageCreateFlags, o: *mut vk::ImageFormatProperties| -> R {
            *o = driver(|d| d.limits);
            if driver(|d| d.no_image) { R::ERROR_FORMAT_NOT_SUPPORTED } else { R::SUCCESS }
        }),
        "vkGetPhysicalDeviceFeatures2" => f!(|_p: vk::PhysicalDevice, o: *mut vk::PhysicalDeviceFeatures2| {
            let tl = (*o).p_next as *mut vk::PhysicalDeviceTimelineSemaphoreFeatures;
            (*tl).timeline_semaphore = driver(|d| d.timeline).into();
        }),
        "vkEnumerateDeviceExtensionProperties" => f!(|_p: vk::PhysicalDevice, _l: *const std::ffi::c_char, n: *mut u32, o: *mut vk::ExtensionProperties| -> R {
            let have = driver(|d| d.extensions.clone());
            *n = have.len() as u32;
            for (i, e) in have.iter().enumerate().filter(|_| !o.is_null()) {
                *o.add(i) = vk::ExtensionProperties::default().extension_name(e).unwrap();
            }
            R::SUCCESS
        }),
        "vkGetPhysicalDeviceQueueFamilyProperties" => f!(|_p: vk::PhysicalDevice, n: *mut u32, o: *mut vk::QueueFamilyProperties| {
            *n = 1;
            if !o.is_null() {
                *o = vk::QueueFamilyProperties { queue_flags: vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE, queue_count: 1, ..Default::default() };
            }
        }),
        "vkGetDeviceQueue" => f!(|_d: vk::Device, _f: u32, _i: u32, o: *mut vk::Queue| *o = vk::Queue::from_raw(1)),
        "vkCreateCommandPool" => f!(|_d: vk::Device, _i: *const vk::CommandPoolCreateInfo<'static>, _a: Alloc, o: *mut vk::CommandPool| -> R {
            *o = vk::CommandPool::from_raw(made());
            R::SUCCESS
        }),
        "vkDestroyCommandPool" => f!(|_d: vk::Device, p: vk::CommandPool, _a: Alloc| gone(p.as_raw())),
        "vkAllocateCommandBuffers" => f!(|_d: vk::Device, i: *const vk::CommandBufferAllocateInfo<'static>, o: *mut vk::CommandBuffer| -> R {
            for k in 0..(*i).command_buffer_count as usize {
                *o.add(k) = vk::CommandBuffer::from_raw(1);
            }
            R::SUCCESS
        }),
        "vkCreateFence" => f!(|_d: vk::Device, i: *const vk::FenceCreateInfo<'static>, _a: Alloc, o: *mut vk::Fence| -> R {
            let f = made();
            driver(|d| d.fences.insert(f, (*i).flags.contains(vk::FenceCreateFlags::SIGNALED)));
            *o = vk::Fence::from_raw(f);
            R::SUCCESS
        }),
        "vkDestroyFence" => f!(|_d: vk::Device, x: vk::Fence, _a: Alloc| gone(x.as_raw())),
        "vkResetFences" => f!(|_d: vk::Device, n: u32, x: *const vk::Fence| -> R {
            for i in 0..n as usize {
                driver(|d| d.fences.insert((*x.add(i)).as_raw(), false));
            }
            R::SUCCESS
        }),
        "vkWaitForFences" => f!(|_d: vk::Device, n: u32, x: *const vk::Fence, _all: vk::Bool32, _t: u64| -> R {
            for i in 0..n as usize {
                if !driver(|d| d.fences[&(*x.add(i)).as_raw()]) {
                    driver(|d| d.hung = true);
                    return R::TIMEOUT;
                }
            }
            R::SUCCESS
        }),
        "vkQueueSubmit" => f!(|_q: vk::Queue, _n: u32, _i: *const vk::SubmitInfo<'static>, x: vk::Fence| -> R {
            driver(|d| {
                d.queue_uses.push("vkQueueSubmit");
                if d.fail_submits > 0 {
                    d.fail_submits -= 1;
                    return R::ERROR_OUT_OF_HOST_MEMORY;
                }
                d.fences.insert(x.as_raw(), true);
                R::SUCCESS
            })
        }),
        "vkQueueWaitIdle" => f!(|_q: vk::Queue| -> R { driver(|d| d.queue_uses.push("vkQueueWaitIdle")); R::SUCCESS }),
        "vkDeviceWaitIdle" => f!(|_d: vk::Device| -> R { driver(|d| d.queue_uses.push("vkDeviceWaitIdle")); R::SUCCESS }),
        "vkCreateImage" => f!(|_d: vk::Device, i: *const vk::ImageCreateInfo<'static>, _a: Alloc, o: *mut vk::Image| -> R {
            let h = made();
            driver(|d| d.samples.insert(h, (*i).samples.as_raw()));
            *o = vk::Image::from_raw(h);
            R::SUCCESS
        }),
        "vkDestroyImage" => f!(|_d: vk::Device, x: vk::Image, _a: Alloc| gone(x.as_raw())),
        "vkCreateBuffer" => f!(|_d: vk::Device, _i: *const c_void, _a: Alloc, o: *mut vk::Buffer| -> R {
            *o = vk::Buffer::from_raw(made());
            R::SUCCESS
        }),
        "vkDestroyBuffer" => f!(|_d: vk::Device, x: vk::Buffer, _a: Alloc| gone(x.as_raw())),
        "vkGetImageMemoryRequirements" | "vkGetBufferMemoryRequirements" => f!(|_d: vk::Device, _x: u64, o: *mut vk::MemoryRequirements| {
            *o = vk::MemoryRequirements { size: 1 << 16, alignment: 1, memory_type_bits: 1 }
        }),
        "vkAllocateMemory" => f!(|_d: vk::Device, _i: *const c_void, _a: Alloc, o: *mut vk::DeviceMemory| -> R {
            let full = driver(|d| match &mut d.allocations_left {
                Some(0) => true,
                Some(n) => { *n -= 1; false }
                None => false,
            });
            if full {
                return R::ERROR_OUT_OF_DEVICE_MEMORY;
            }
            *o = vk::DeviceMemory::from_raw(made());
            R::SUCCESS
        }),
        "vkFreeMemory" => f!(|_d: vk::Device, x: vk::DeviceMemory, _a: Alloc| gone(x.as_raw())),
        "vkMapMemory" => f!(|_d: vk::Device, _m: vk::DeviceMemory, _o: u64, _s: u64, _f: u32, o: *mut *mut c_void| -> R {
            thread_local!(static TEXELS: RefCell<Vec<u8>> = RefCell::new(vec![7; 1 << 16]));
            *o = TEXELS.with(|t| t.borrow_mut().as_mut_ptr()) as *mut c_void;
            R::SUCCESS
        }),
        "vkCmdResolveImage" => f!(|_c: vk::CommandBuffer, _s: vk::Image, _sl: vk::ImageLayout, _d: vk::Image, _dl: vk::ImageLayout, _n: u32, _r: *const vk::ImageResolve| driver(|d| d.resolves += 1)),
        "vkCmdCopyImageToBuffer" => f!(|_c: vk::CommandBuffer, i: vk::Image, _l: vk::ImageLayout, _b: vk::Buffer, _n: u32, _r: *const vk::BufferImageCopy| {
            driver(|d| d.msaa_buffer_copies += (d.samples[&i.as_raw()] > 1) as u32)
        }),
        "vkCmdPipelineBarrier" => f!(|_c: vk::CommandBuffer, _s: vk::PipelineStageFlags, _d: vk::PipelineStageFlags, _f: vk::DependencyFlags, _mn: u32, _m: *const vk::MemoryBarrier<'static>, _bn: u32, _b: *const vk::BufferMemoryBarrier<'static>, n: u32, i: *const vk::ImageMemoryBarrier<'static>| {
            for b in (0..n as usize).map(|k| &*i.add(k)).filter(|b| b.old_layout == vk::ImageLayout::UNDEFINED) {
                driver(|d| d.from_undefined.push(b.image.as_raw()));
            }
        }),
        "vkGetMemoryFdKHR" => f!(|_d: vk::Device, _i: *const c_void, o: *mut i32| -> R { *o = -1; R::SUCCESS }),
        _ => Some(std::mem::transmute::<unsafe extern "system" fn() -> vk::Result, unsafe extern "system" fn()>(nothing)),
    }
}

/// A session on the fake driver (its hub off).
fn session() -> SessionGfx {
    driver(|d| {
        d.limits = vk::ImageFormatProperties {
            max_extent: vk::Extent3D { width: 4096, height: 4096, depth: 1 },
            max_mip_levels: 13,
            max_array_layers: 2048,
            sample_counts: vk::SampleCountFlags::TYPE_1 | vk::SampleCountFlags::TYPE_2 | vk::SampleCountFlags::TYPE_4,
            max_resource_size: u64::MAX,
        }
    });
    GLOBALS.lock().unwrap().gipa = Some(gipa);
    let binding = xr::GraphicsBindingVulkanKHR {
        ty: xr::GraphicsBindingVulkanKHR::TYPE,
        next: std::ptr::null(),
        instance: 1 as _,
        physical_device: 1 as _,
        device: 1 as _,
        queue_family_index: 0,
        queue_index: 0,
    };
    let mut s = unsafe { SessionGfx::from_session_create(&binding as *const _ as *const c_void, Default::default()) }.unwrap();
    s.hub = None;
    s
}

fn info(samples: u32, usage: xr::SwapchainUsageFlags) -> xr::SwapchainCreateInfo {
    xr::SwapchainCreateInfo {
        ty: xr::SwapchainCreateInfo::TYPE,
        next: std::ptr::null(),
        create_flags: xr::SwapchainCreateFlags::EMPTY,
        usage_flags: usage,
        format: vk::Format::R8G8B8A8_SRGB.as_raw() as i64,
        sample_count: samples,
        width: 64,
        height: 32,
        face_count: 1,
        array_size: 2,
        mip_count: 1,
    }
}

/// The first image's first layer, all of it.
fn whole(sc: &SwapchainData) -> EyeSource {
    let rect = xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 }, extent: xr::Extent2Di { width: 64, height: 32 } };
    eye_source(sc, 0, &xr::SwapchainSubImage { swapchain: xr::Handle::from_raw(1), image_rect: rect, image_array_index: 0 })
}

const COLOUR: xr::SwapchainUsageFlags = xr::SwapchainUsageFlags::COLOR_ATTACHMENT;

#[test]
fn the_apps_queue_is_left_alone_outside_the_calls_that_may_use_it() {
    let gfx = session();
    let mut sc = gfx.create_swapchain(1, &info(1, COLOUR)).unwrap();
    assert_eq!(driver(|d| std::mem::take(&mut d.queue_uses)), [""; 0], "xrCreateSwapchain");
    for want in [&["vkQueueSubmit"][..], &[]] {
        gfx.first_use(&mut sc).unwrap();
        assert_eq!(driver(|d| std::mem::take(&mut d.queue_uses)), want, "xrAcquireSwapchainImage");
    }
    drop(sc);
    assert_eq!(driver(|d| std::mem::take(&mut d.queue_uses)), [""; 0], "xrDestroySwapchain");
    drop(gfx);
    assert_eq!(driver(|d| std::mem::take(&mut d.queue_uses)), [""; 0], "xrDestroySession");
    assert_eq!(driver(|d| d.alive.len()), 0);
}

#[test]
fn a_swapchain_that_fails_leaves_nothing_behind() {
    let gfx = session();
    let before = driver(|d| d.alive.clone());
    for works in 0..3 {
        driver(|d| d.allocations_left = Some(works));
        assert_eq!(gfx.create_swapchain(1, &info(1, COLOUR)).err(), Some(xr::Result::ERROR_RUNTIME_FAILURE));
        assert_eq!(driver(|d| d.alive.clone()), before, "after {works} allocations");
    }
}

#[test]
fn what_the_gpu_cannot_make_is_refused_before_it_is_tried() {
    let gfx = session();
    let try_it = |ci: xr::SwapchainCreateInfo| gfx.create_swapchain(1, &ci).err();
    for samples in [3, 8] {
        assert_eq!(try_it(info(samples, COLOUR)), Some(xr::Result::ERROR_FEATURE_UNSUPPORTED), "{samples} samples");
    }
    assert_eq!(try_it(xr::SwapchainCreateInfo { width: 5000, ..info(1, COLOUR) }), Some(xr::Result::ERROR_VALIDATION_FAILURE));
    assert_eq!(try_it(xr::SwapchainCreateInfo { array_size: 4096, ..info(1, COLOUR) }), Some(xr::Result::ERROR_FEATURE_UNSUPPORTED));
    // 64x32 has 7 mips at most, whatever the GPU's largest image has.
    assert_eq!(try_it(xr::SwapchainCreateInfo { mip_count: 7, ..info(1, COLOUR) }), None);
    assert_eq!(try_it(xr::SwapchainCreateInfo { mip_count: 8, ..info(1, COLOUR) }), Some(xr::Result::ERROR_FEATURE_UNSUPPORTED));
    // 2^32 + 2 layers.
    assert_eq!(
        try_it(xr::SwapchainCreateInfo { width: 32, face_count: 6, array_size: 715_827_883, ..info(1, COLOUR) }),
        Some(xr::Result::ERROR_FEATURE_UNSUPPORTED)
    );
    driver(|d| d.no_image = true);
    assert_eq!(try_it(info(1, COLOUR | xr::SwapchainUsageFlags::UNORDERED_ACCESS)), Some(xr::Result::ERROR_FEATURE_UNSUPPORTED));
}

#[test]
fn a_failed_submit_does_not_hang_the_next() {
    let gfx = session();
    let app = hub::AppDevice { instance: &gfx.instance, device: &gfx.device, physical: gfx.physical, queue: gfx.queue, family: 0, timeline: false };
    let mut hub = unsafe { hub::Hub::new(&app, Default::default()) }.unwrap();
    let sc = gfx.create_swapchain(1, &info(1, COLOUR)).unwrap();
    let eyes = [whole(&sc), whole(&sc)];
    driver(|d| {
        d.hung = false;
        d.fail_submits = 1
    });
    let mut frame = || {
        hub.submit(&eyes, &[], &[], &[], Default::default(), false, 0);
        driver(|d| std::mem::take(&mut d.from_undefined))
    };
    // The failed frame's barriers never ran: the next one's start over.
    let failed = frame();
    assert_eq!((failed.len(), frame()), (1, failed));
    for _ in 1..hub::RING {
        assert_eq!(frame().len(), 1);
    }
    assert_eq!(frame(), [0; 0], "round the ring: its contents are kept");
    assert!(!driver(|d| d.hung), "waited for a fence that nothing will signal");
}

/// The needs of an app's device whose chain is `next`.
unsafe fn needs(next: *const c_void, exts: &[&str]) -> Option<DeviceNeeds> {
    let exts: Vec<String> = exts.iter().map(|e| e.to_string()).collect();
    let ci = vk::DeviceCreateInfo { p_next: next, ..Default::default() };
    device_needs(gipa, vk::Instance::from_raw(1), vk::PhysicalDevice::from_raw(1), &ci, &exts)
}

/// Is timelineSemaphore on in the chain the driver gets?
unsafe fn timeline_in(ci: &vk::DeviceCreateInfo) -> bool {
    let mut p = ci.p_next as *const vk::BaseInStructure;
    let mut on = Vec::new();
    while !p.is_null() {
        match (*p).s_type {
            vk::StructureType::PHYSICAL_DEVICE_VULKAN_1_2_FEATURES => on.push((*(p as *const vk::PhysicalDeviceVulkan12Features)).timeline_semaphore),
            vk::StructureType::PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES => {
                on.push((*(p as *const vk::PhysicalDeviceTimelineSemaphoreFeatures)).timeline_semaphore)
            }
            _ => {}
        }
        p = (*p).p_next;
    }
    assert!(on.len() <= 1, "one struct with the field at most");
    on == [vk::TRUE]
}

#[test]
fn the_apps_feature_structs_are_not_written_to() {
    driver(|d| {
        d.extensions = vec![c"VK_KHR_external_memory_fd"];
        d.timeline = true;
    });
    let after = vk::PhysicalDeviceVulkan13Features::default();
    let mut app = vk::PhysicalDeviceVulkan12Features::default().shader_float16(true);
    app.p_next = &after as *const _ as *mut c_void;
    let mut features = vk::PhysicalDeviceFeatures2::default();
    features.p_next = &app as *const _ as *mut c_void;
    let mut other = vk::PhysicalDeviceMultiviewFeatures::default();
    other.p_next = &app as *const _ as *mut c_void;
    unsafe {
        // Copies of the structs up to the one with the field, then the app's.
        let mut n = needs(&features as *const _ as *const c_void, &[]).unwrap();
        assert!(n.timeline && timeline_in(&n.info()));
        let copy = &*(n.chain[1].as_ptr() as *const vk::PhysicalDeviceVulkan12Features);
        assert_eq!((copy.shader_float16, copy.p_next as *const c_void), (vk::TRUE, &after as *const _ as *const c_void));
        assert_eq!((app.timeline_semaphore, features.p_next as *const c_void), (vk::FALSE, &app as *const _ as *const c_void));
        // None of that kind: one of ours first.
        let mut n = needs(&after as *const _ as *const c_void, &[]).unwrap();
        assert!(n.timeline && timeline_in(&n.info()));
        // A struct not known here is before it: as the app has it.
        let mut n = needs(&other as *const _ as *const c_void, &[]).unwrap();
        assert!(!n.timeline && !timeline_in(&n.info()));
        // The app has it on: its own chain.
        let on = vk::PhysicalDeviceVulkan12Features { timeline_semaphore: vk::TRUE, ..app };
        other.p_next = &on as *const _ as *mut c_void;
        let mut n = needs(&other as *const _ as *const c_void, &[]).unwrap();
        assert!(n.timeline && std::ptr::eq(n.info().p_next, &other as *const _ as *const c_void));
        // The GPU has none.
        driver(|d| d.timeline = false);
        assert!(!needs(std::ptr::null(), &[]).unwrap().timeline);
    }
}

#[test]
fn only_extensions_the_gpu_has_are_added() {
    driver(|d| d.extensions = vec![c"VK_KHR_swapchain", c"VK_KHR_external_memory", c"VK_KHR_external_memory_fd"]);
    let n = unsafe { needs(std::ptr::null(), &["VK_KHR_swapchain", "VK_KHR_external_memory"]) }.unwrap();
    assert_eq!(n.names, [c"VK_KHR_swapchain", c"VK_KHR_external_memory", c"VK_KHR_external_memory_fd"].map(|n| n.to_owned()));
    driver(|d| d.extensions.pop());
    assert!(unsafe { needs(std::ptr::null(), &[]) }.is_none());
}

#[test]
fn msaa_eyes_are_resolved_without_a_window() {
    let gfx = session();
    let sc = gfx.create_swapchain(1, &info(4, COLOUR)).unwrap();
    let before = driver(|d| d.alive.clone());
    let picture = unsafe { gfx.read_eyes(&[whole(&sc), whole(&sc)]) };
    assert_eq!(picture.map(|p| (p.width, p.height)), Ok((128, 32)));
    assert_eq!(driver(|d| (d.resolves, d.msaa_buffer_copies)), (2, 0));
    assert_eq!(driver(|d| d.alive.clone()), before);
}

#[test]
fn msaa_depth_is_never_copied_to_a_buffer() {
    let gfx = session();
    let ci = xr::SwapchainCreateInfo { format: vk::Format::D32_SFLOAT.as_raw() as i64, ..info(4, xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT) };
    let sc = gfx.create_swapchain(1, &ci).unwrap();
    let info = crate::shared::DepthInfo { min: 0.0, max: 1.0, near: 0.1, far: 100.0 };
    assert!(unsafe { gfx.read_depth_view(&[(0, whole(&sc), info)]) }.is_err());
    assert_eq!(driver(|d| d.msaa_buffer_copies), 0);
}
