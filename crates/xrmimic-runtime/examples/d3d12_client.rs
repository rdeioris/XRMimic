//! A native D3D12 OpenXR client (XR_KHR_D3D12_enable) for checking that a
//! D3D12 app's frames reach the headset window. Windows only.
//!
//!   XRMIMIC_TEST_SNAPSHOT=<out.bmp> cargo run --release -p xrmimic-runtime --example d3d12_client
//!   ... -- msaa       (4x MSAA eye swapchains, cleared to one colour each)
//!   ... -- depth      (D32_FLOAT depth per eye; checks the window's depth view)
//!   ... -- depth16    (the same with D16_UNORM)
//!   ... -- depth32s8  (D32_FLOAT_S8X24_UINT, the right eye with finite reversed
//!                      Z: 4000 m at depth 0, 0.05 m at 1)
//!   ... -- depth-srgb (`depth` with sRGB eyes: the depth view's greys must
//!                      still be the plain values, not sRGB-encoded)
//!
//! The D3D12 twin of vk_client: it talks to the runtime directly (no loader)
//! and makes its device on the adapter xrGetD3D12GraphicsRequirementsKHR
//! names. Each eye is a 256 x 256 swapchain filled by copies from upload
//! buffers: the left eye red over yellow, the right eye green over cyan (so a
//! picture upside down or with the eyes swapped is caught), and a blue quad
//! layer 0.6 m wide, cleared with ClearRenderTargetView, sits 1.5 m straight
//! ahead. In `depth` modes each eye's depth runs from 1 m at the top row to
//! 8 m at the bottom (uploaded through a buffer), the left eye with ordinary
//! Z (0.1..100 m) and the right with reversed infinite Z.
//!
//! XRMIMIC_D3D12_DEBUG=1 turns on the D3D12 debug layer and prints its
//! messages (the runtime's copies run on this device, so they are checked too).

#[cfg(not(windows))]
fn main() {
    eprintln!("d3d12_client runs on Windows only");
}

#[cfg(windows)]
fn main() {
    let code = unsafe { run() };
    std::process::exit(code);
}

#[cfg(windows)]
unsafe fn run() -> i32 {
    use openxr_sys as xr;
    use std::ffi::{c_char, c_void};
    use std::mem::{transmute_copy, ManuallyDrop};
    use windows::core::Interface;
    use windows::Win32::Foundation::{HANDLE, LUID};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use xr::Handle as _;
    use xrmimic_core::math::{depth_shade, depth_value};

    let args: Vec<String> = std::env::args().collect();
    let msaa = args.iter().any(|a| a == "msaa");
    let depth16 = args.iter().any(|a| a == "depth16");
    let d32s8 = args.iter().any(|a| a == "depth32s8");
    let depth_srgb = args.iter().any(|a| a == "depth-srgb");
    let depth_mode = depth16 || d32s8 || depth_srgb || args.iter().any(|a| a == "depth");
    if depth_mode {
        std::env::set_var("XRMIMIC_TEST_DEPTH_VIEW", "1");
    }
    let debug = std::env::var("XRMIMIC_D3D12_DEBUG").is_ok_and(|v| v == "1");
    let snapshot = std::env::var_os("XRMIMIC_TEST_SNAPSHOT").map(std::path::PathBuf::from);
    if let Some(s) = &snapshot {
        let _ = std::fs::remove_file(s);
    }

    // ------------------------------------------------ loader negotiation
    let info = xr::NegotiateLoaderInfo {
        struct_type: xr::NegotiateLoaderInfo::TYPE,
        struct_version: xr::NegotiateLoaderInfo::VERSION,
        struct_size: std::mem::size_of::<xr::NegotiateLoaderInfo>(),
        min_interface_version: 1,
        max_interface_version: 1,
        min_api_version: xr::Version::new(1, 0, 0),
        max_api_version: xr::Version::new(1, 0x3ff, 0xfff),
    };
    let mut req = xr::NegotiateRuntimeRequest {
        struct_type: xr::NegotiateRuntimeRequest::TYPE,
        struct_version: xr::NegotiateRuntimeRequest::VERSION,
        struct_size: std::mem::size_of::<xr::NegotiateRuntimeRequest>(),
        runtime_interface_version: 0,
        runtime_api_version: xr::Version::new(0, 0, 0),
        get_instance_proc_addr: None,
    };
    assert_eq!(xrmimic_runtime::xrNegotiateLoaderRuntimeInterface(&info, &mut req), xr::Result::SUCCESS);
    let gipa = req.get_instance_proc_addr.unwrap();
    macro_rules! func {
        ($inst:expr, $name:literal, $ty:ty) => {{
            let mut p = None;
            let r = gipa($inst, concat!($name, "\0").as_ptr() as *const c_char, &mut p);
            assert_eq!(r, xr::Result::SUCCESS, $name);
            std::mem::transmute::<xr::pfn::VoidFunction, $ty>(p.unwrap())
        }};
    }
    macro_rules! check {
        ($e:expr) => {{
            let r = $e;
            assert!(r.into_raw() >= 0, "{} -> {:?}", stringify!($e), r);
            r
        }};
    }

    // ------------------------------------------------ instance and system
    let create_instance = func!(xr::Instance::NULL, "xrCreateInstance", xr::pfn::CreateInstance);
    let exts = [c"XR_KHR_D3D12_enable".as_ptr(), c"XR_KHR_composition_layer_depth".as_ptr()];
    let mut app = xr::ApplicationInfo {
        application_name: [0; xr::MAX_APPLICATION_NAME_SIZE],
        application_version: 1,
        engine_name: [0; xr::MAX_ENGINE_NAME_SIZE],
        engine_version: 0,
        api_version: xr::Version::new(1, 0, 0),
    };
    for (d, s) in app.application_name.iter_mut().zip(b"XRMimic d3d12_client") {
        *d = *s as c_char;
    }
    let ci = xr::InstanceCreateInfo {
        ty: xr::InstanceCreateInfo::TYPE,
        next: std::ptr::null(),
        create_flags: xr::InstanceCreateFlags::EMPTY,
        application_info: app,
        enabled_api_layer_count: 0,
        enabled_api_layer_names: std::ptr::null(),
        enabled_extension_count: exts.len() as u32,
        enabled_extension_names: exts.as_ptr(),
    };
    let mut inst = xr::Instance::NULL;
    check!(create_instance(&ci, &mut inst));
    let get_system = func!(inst, "xrGetSystem", xr::pfn::GetSystem);
    let d3d12_reqs = func!(inst, "xrGetD3D12GraphicsRequirementsKHR", xr::pfn::GetD3D12GraphicsRequirementsKHR);
    let create_session = func!(inst, "xrCreateSession", xr::pfn::CreateSession);
    let poll_event = func!(inst, "xrPollEvent", xr::pfn::PollEvent);
    let begin_session = func!(inst, "xrBeginSession", xr::pfn::BeginSession);
    let end_session = func!(inst, "xrEndSession", xr::pfn::EndSession);
    let request_exit = func!(inst, "xrRequestExitSession", xr::pfn::RequestExitSession);
    let destroy_session = func!(inst, "xrDestroySession", xr::pfn::DestroySession);
    let destroy_instance = func!(inst, "xrDestroyInstance", xr::pfn::DestroyInstance);
    let create_ref_space = func!(inst, "xrCreateReferenceSpace", xr::pfn::CreateReferenceSpace);
    let enum_formats = func!(inst, "xrEnumerateSwapchainFormats", xr::pfn::EnumerateSwapchainFormats);
    let create_swapchain = func!(inst, "xrCreateSwapchain", xr::pfn::CreateSwapchain);
    let enum_images = func!(inst, "xrEnumerateSwapchainImages", xr::pfn::EnumerateSwapchainImages);
    let acquire = func!(inst, "xrAcquireSwapchainImage", xr::pfn::AcquireSwapchainImage);
    let wait_image = func!(inst, "xrWaitSwapchainImage", xr::pfn::WaitSwapchainImage);
    let release = func!(inst, "xrReleaseSwapchainImage", xr::pfn::ReleaseSwapchainImage);
    let wait_frame = func!(inst, "xrWaitFrame", xr::pfn::WaitFrame);
    let begin_frame = func!(inst, "xrBeginFrame", xr::pfn::BeginFrame);
    let end_frame = func!(inst, "xrEndFrame", xr::pfn::EndFrame);
    let locate_views = func!(inst, "xrLocateViews", xr::pfn::LocateViews);

    let sgi = xr::SystemGetInfo {
        ty: xr::SystemGetInfo::TYPE,
        next: std::ptr::null(),
        form_factor: xr::FormFactor::HEAD_MOUNTED_DISPLAY,
    };
    let mut system = xr::SystemId::NULL;
    check!(get_system(inst, &sgi, &mut system));
    let mut gr: xr::GraphicsRequirementsD3D12KHR = std::mem::zeroed();
    gr.ty = xr::GraphicsRequirementsD3D12KHR::TYPE;
    check!(d3d12_reqs(inst, system, &mut gr));
    assert_eq!(gr.min_feature_level, D3D_FEATURE_LEVEL_11_0.0, "min feature level");

    // ------------------------------------------------ the D3D12 device
    if debug {
        let mut dbg: Option<ID3D12Debug> = None;
        if D3D12GetDebugInterface(&mut dbg).is_ok() {
            dbg.unwrap().EnableDebugLayer();
            println!("D3D12 debug layer on");
        }
    }
    let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("DXGI factory");
    let luid = LUID { LowPart: gr.adapter_luid.LowPart, HighPart: gr.adapter_luid.HighPart };
    let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).expect("the runtime's adapter");
    let mut device: Option<ID3D12Device> = None;
    D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("D3D12CreateDevice");
    let device = device.unwrap();
    let info_queue: Option<ID3D12InfoQueue> = if debug { device.cast().ok() } else { None };
    let dump_messages = || {
        let Some(q) = &info_queue else { return 0 };
        let n = q.GetNumStoredMessages();
        let mut errors = 0;
        for i in 0..n {
            let mut len = 0usize;
            let _ = q.GetMessage(i, None, &mut len);
            let mut buf = vec![0u8; len];
            let m = buf.as_mut_ptr() as *mut D3D12_MESSAGE;
            if q.GetMessage(i, Some(m), &mut len).is_ok() {
                let m = &*m;
                let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                println!("d3d12 [{:?}] {}", m.Severity, String::from_utf8_lossy(text));
                if m.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                    errors += 1;
                }
            }
        }
        q.ClearStoredMessages();
        errors
    };
    let queue: ID3D12CommandQueue = device
        .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
        .expect("command queue");
    let allocator: ID3D12CommandAllocator =
        device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("command allocator");
    let list: ID3D12GraphicsCommandList = device
        .cast::<ID3D12Device4>()
        .unwrap()
        .CreateCommandList1(0, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_FLAG_NONE)
        .expect("command list");
    let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
    let mut fence_value = 0u64;

    // ------------------------------------------------ session
    let binding = xr::GraphicsBindingD3D12KHR {
        ty: xr::GraphicsBindingD3D12KHR::TYPE,
        next: std::ptr::null(),
        device: device.as_raw(),
        queue: queue.as_raw(),
    };
    let sci = xr::SessionCreateInfo {
        ty: xr::SessionCreateInfo::TYPE,
        next: &binding as *const _ as *const _,
        create_flags: xr::SessionCreateFlags::EMPTY,
        system_id: system,
    };
    let mut session = xr::Session::NULL;
    check!(create_session(inst, &sci, &mut session));
    let next_state = |want: xr::SessionState| {
        for _ in 0..2000 {
            let mut buf: xr::EventDataBuffer = std::mem::zeroed();
            buf.ty = xr::EventDataBuffer::TYPE;
            if poll_event(inst, &mut buf) == xr::Result::SUCCESS
                && buf.ty == xr::StructureType::EVENT_DATA_SESSION_STATE_CHANGED
            {
                let e = &*(&buf as *const _ as *const xr::EventDataSessionStateChanged);
                if e.state == want {
                    return;
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        panic!("no {want:?} event");
    };
    next_state(xr::SessionState::READY);
    let sbi = xr::SessionBeginInfo {
        ty: xr::SessionBeginInfo::TYPE,
        next: std::ptr::null(),
        primary_view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
    };
    check!(begin_session(session, &sbi));
    let rci = xr::ReferenceSpaceCreateInfo {
        ty: xr::ReferenceSpaceCreateInfo::TYPE,
        next: std::ptr::null(),
        reference_space_type: xr::ReferenceSpaceType::LOCAL,
        pose_in_reference_space: xr::Posef::IDENTITY,
    };
    let mut space = xr::Space::NULL;
    check!(create_ref_space(session, &rci, &mut space));

    // ------------------------------------------------ swapchains
    let mut n = 0u32;
    check!(enum_formats(session, 0, &mut n, std::ptr::null_mut()));
    let mut formats = vec![0i64; n as usize];
    check!(enum_formats(session, n, &mut n, formats.as_mut_ptr()));
    // The window draws the depth view into a frame of the eyes' format: sRGB
    // eyes (`depth-srgb`) check that its greys are not encoded on the way.
    let colour = if depth_srgb { DXGI_FORMAT_R8G8B8A8_UNORM_SRGB } else { DXGI_FORMAT_R8G8B8A8_UNORM };
    let depth_format = if depth16 {
        DXGI_FORMAT_D16_UNORM
    } else if d32s8 {
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT
    } else {
        DXGI_FORMAT_D32_FLOAT
    };
    for f in [colour, depth_format] {
        if !formats.contains(&(f.0 as i64)) {
            eprintln!("FAIL: the runtime does not offer DXGI format {} (offers {formats:?})", f.0);
            return 1;
        }
    }
    if formats.contains(&(DXGI_FORMAT_D24_UNORM_S8_UINT.0 as i64)) {
        eprintln!("FAIL: the runtime offers D24_UNORM_S8_UINT to a D3D12 session");
        return 1;
    }
    println!("ok   swapchain formats are DXGI formats: {formats:?}");
    // MSAA depth is refused.
    {
        let ci = xr::SwapchainCreateInfo {
            ty: xr::SwapchainCreateInfo::TYPE,
            next: std::ptr::null(),
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            format: DXGI_FORMAT_D32_FLOAT.0 as i64,
            sample_count: 4,
            width: 64,
            height: 64,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        };
        let mut sc = xr::Swapchain::NULL;
        let r = create_swapchain(session, &ci, &mut sc);
        if r != xr::Result::ERROR_FEATURE_UNSUPPORTED {
            eprintln!("FAIL: an MSAA depth swapchain gave {r:?}, want ERROR_FEATURE_UNSUPPORTED");
            return 1;
        }
        println!("ok   MSAA depth swapchains are refused");
    }
    const EYE: u32 = 256;
    const QUAD: u32 = 64;
    let make_swapchain = |format: DXGI_FORMAT, w: u32, samples: u32, usage: xr::SwapchainUsageFlags| {
        let ci = xr::SwapchainCreateInfo {
            ty: xr::SwapchainCreateInfo::TYPE,
            next: std::ptr::null(),
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: usage | xr::SwapchainUsageFlags::TRANSFER_DST,
            format: format.0 as i64,
            sample_count: samples,
            width: w,
            height: w,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        };
        let mut sc = xr::Swapchain::NULL;
        check!(create_swapchain(session, &ci, &mut sc));
        let mut n = 0u32;
        check!(enum_images(sc, 0, &mut n, std::ptr::null_mut()));
        let mut imgs = vec![
            xr::SwapchainImageD3D12KHR {
                ty: xr::SwapchainImageD3D12KHR::TYPE,
                next: std::ptr::null_mut(),
                texture: std::ptr::null_mut()
            };
            n as usize
        ];
        check!(enum_images(sc, n, &mut n, imgs.as_mut_ptr() as *mut xr::SwapchainImageBaseHeader));
        let res: Vec<ID3D12Resource> =
            imgs.iter().map(|i| ID3D12Resource::from_raw_borrowed(&i.texture).expect("an image").clone()).collect();
        (sc, res)
    };
    let samples = if msaa { 4 } else { 1 };
    let eyes: Vec<_> =
        (0..2).map(|_| make_swapchain(colour, EYE, samples, xr::SwapchainUsageFlags::COLOR_ATTACHMENT)).collect();
    let depths: Vec<_> = if depth_mode {
        (0..2).map(|_| make_swapchain(depth_format, EYE, 1, xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT)).collect()
    } else {
        Vec::new()
    };
    let quad = make_swapchain(colour, QUAD, 1, xr::SwapchainUsageFlags::COLOR_ATTACHMENT);

    // Render target views: the eyes (cleared in MSAA mode) and the quad.
    let rtv_heap: ID3D12DescriptorHeap = device
        .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 32,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        })
        .expect("RTV heap");
    let rtv_step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
    let rtv_start = rtv_heap.GetCPUDescriptorHandleForHeapStart();
    let mut rtv_count = 0usize;
    let mut make_rtvs = |imgs: &[ID3D12Resource]| -> Vec<D3D12_CPU_DESCRIPTOR_HANDLE> {
        imgs.iter()
            .map(|r| {
                let h = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: rtv_start.ptr + rtv_count * rtv_step };
                rtv_count += 1;
                device.CreateRenderTargetView(r, None, h);
                h
            })
            .collect()
    };
    let eye_rtvs: Vec<Vec<D3D12_CPU_DESCRIPTOR_HANDLE>> = eyes.iter().map(|(_, imgs)| make_rtvs(imgs)).collect();
    let quad_rtvs = make_rtvs(&quad.1);

    // Upload buffers, laid out the way each image's footprint wants them.
    let upload = |image: &ID3D12Resource, rows: &dyn Fn(u32) -> Vec<u8>| -> (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT) {
        let desc = image.GetDesc();
        let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut row_count = 0u32;
        let mut total = 0u64;
        device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut fp), Some(&mut row_count), None, Some(&mut total));
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
        let bdesc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let mut buf: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &bdesc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut buf)
            .expect("upload buffer");
        let buf = buf.unwrap();
        let mut p: *mut c_void = std::ptr::null_mut();
        buf.Map(0, None, Some(&mut p)).expect("Map");
        for y in 0..row_count {
            let row = rows(y);
            std::ptr::copy_nonoverlapping(
                row.as_ptr(),
                (p as *mut u8).add(fp.Offset as usize + y as usize * fp.Footprint.RowPitch as usize),
                row.len(),
            );
        }
        buf.Unmap(0, None);
        (buf, fp)
    };

    // The eyes' pictures: top half and bottom half colours.
    let patterns = [([255u8, 0, 0], [255u8, 255, 0]), ([0u8, 255, 0], [0u8, 255, 255])];
    let pictures: Vec<_> = if msaa {
        Vec::new()
    } else {
        patterns
            .iter()
            .enumerate()
            .map(|(e, (top, bottom))| {
                upload(&eyes[e].1[0], &|y| {
                    let c = if y < EYE / 2 { top } else { bottom };
                    (0..EYE).flat_map(|_| [c[0], c[1], c[2], 255]).collect()
                })
            })
            .collect()
    };

    // Depth: the left eye with ordinary Z (0.1..100 m), the right with
    // reversed Z (infinite, or a finite 4000..0.05 m); both from 1 m at the
    // top row to 8 m at the bottom.
    let depth_eyes = [(0.1f32, 100.0f32), if d32s8 { (4000.0f32, 0.05f32) } else { (f32::INFINITY, 0.1) }];
    let row_metres = |y: f32| 1.0 + 7.0 * y / (EYE - 1) as f32;
    let depth_pictures: Vec<_> = depths
        .iter()
        .enumerate()
        .map(|(e, (_, imgs))| {
            let (near, far) = depth_eyes[e];
            upload(&imgs[0], &|y| {
                let z = depth_value(row_metres(y as f32), 0.0, 1.0, near, far);
                if depth16 {
                    (0..EYE).flat_map(|_| ((z * 65535.0).round() as u16).to_le_bytes()).collect()
                } else {
                    (0..EYE).flat_map(|_| z.to_le_bytes()).collect()
                }
            })
        })
        .collect();

    let barrier = |r: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: transmute_copy(r),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    };
    let copy_in = |buf: &ID3D12Resource, fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT, img: &ID3D12Resource| {
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: transmute_copy(img),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: transmute_copy(buf),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
        };
        list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
    };
    let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
    let ds = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let acquire_image = |sc: xr::Swapchain| {
        let mut idx = 0u32;
        check!(acquire(sc, std::ptr::null(), &mut idx));
        let wi = xr::SwapchainImageWaitInfo {
            ty: xr::SwapchainImageWaitInfo::TYPE,
            next: std::ptr::null(),
            timeout: xr::Duration::INFINITE,
        };
        check!(wait_image(sc, &wi));
        idx as usize
    };
    let sub_image = |sc: xr::Swapchain, w: u32| xr::SwapchainSubImage {
        swapchain: sc,
        image_rect: xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 }, extent: xr::Extent2Di { width: w as i32, height: w as i32 } },
        image_array_index: 0,
    };

    // ------------------------------------------------ frames
    let frame_count = if snapshot.is_some() { 400 } else { 60 * 60 };
    let mut last_views = [xr::View { ty: xr::View::TYPE, next: std::ptr::null_mut(), pose: xr::Posef::IDENTITY, fov: std::mem::zeroed() }; 2];
    let mut debug_errors = 0;
    for _frame in 0..frame_count {
        let mut fs = xr::FrameState { ty: xr::FrameState::TYPE, next: std::ptr::null_mut(), ..std::mem::zeroed() };
        check!(wait_frame(session, std::ptr::null(), &mut fs));
        check!(begin_frame(session, std::ptr::null()));
        let vli = xr::ViewLocateInfo {
            ty: xr::ViewLocateInfo::TYPE,
            next: std::ptr::null(),
            view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
            display_time: fs.predicted_display_time,
            space,
        };
        let mut vs = xr::ViewState { ty: xr::ViewState::TYPE, next: std::ptr::null_mut(), view_state_flags: xr::ViewStateFlags::EMPTY };
        let mut views = last_views;
        let mut vn = 0u32;
        check!(locate_views(session, &vli, &mut vs, 2, &mut vn, views.as_mut_ptr()));
        last_views = views;

        // Paint every swapchain this frame uses, then hand them back.
        let eye_idx: Vec<usize> = eyes.iter().map(|(sc, _)| acquire_image(*sc)).collect();
        let depth_idx: Vec<usize> = depths.iter().map(|(sc, _)| acquire_image(*sc)).collect();
        let quad_idx = acquire_image(quad.0);
        allocator.Reset().unwrap();
        list.Reset(&allocator, None).unwrap();
        for e in 0..2 {
            let img = &eyes[e].1[eye_idx[e]];
            if msaa {
                let (top, _) = patterns[e];
                let c = [top[0] as f32 / 255.0, top[1] as f32 / 255.0, top[2] as f32 / 255.0, 1.0];
                list.ClearRenderTargetView(eye_rtvs[e][eye_idx[e]], &c, None);
            } else {
                list.ResourceBarrier(&[barrier(img, rt, dst)]);
                let (buf, fp) = &pictures[e];
                copy_in(buf, *fp, img);
                list.ResourceBarrier(&[barrier(img, dst, rt)]);
            }
        }
        for (e, (_, imgs)) in depths.iter().enumerate() {
            let img = &imgs[depth_idx[e]];
            list.ResourceBarrier(&[barrier(img, ds, dst)]);
            let (buf, fp) = &depth_pictures[e];
            copy_in(buf, *fp, img);
            list.ResourceBarrier(&[barrier(img, dst, ds)]);
        }
        list.ClearRenderTargetView(quad_rtvs[quad_idx], &[0.0, 0.0, 1.0, 1.0], None);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
        fence_value += 1;
        queue.Signal(&fence, fence_value).unwrap();
        fence.SetEventOnCompletion(fence_value, HANDLE::default()).unwrap();
        for (sc, _) in eyes.iter().chain(depths.iter()).chain(std::iter::once(&quad)) {
            check!(release(*sc, std::ptr::null()));
        }

        let depth_infos: Vec<xr::CompositionLayerDepthInfoKHR> = depths
            .iter()
            .enumerate()
            .map(|(e, (sc, _))| xr::CompositionLayerDepthInfoKHR {
                ty: xr::CompositionLayerDepthInfoKHR::TYPE,
                next: std::ptr::null(),
                sub_image: sub_image(*sc, EYE),
                min_depth: 0.0,
                max_depth: 1.0,
                near_z: depth_eyes[e].0,
                far_z: depth_eyes[e].1,
            })
            .collect();
        let proj_views: Vec<xr::CompositionLayerProjectionView> = (0..2)
            .map(|e| xr::CompositionLayerProjectionView {
                ty: xr::CompositionLayerProjectionView::TYPE,
                next: depth_infos.get(e).map_or(std::ptr::null(), |d| d as *const _ as *const c_void),
                pose: views[e].pose,
                fov: views[e].fov,
                sub_image: sub_image(eyes[e].0, EYE),
            })
            .collect();
        let proj = xr::CompositionLayerProjection {
            ty: xr::CompositionLayerProjection::TYPE,
            next: std::ptr::null(),
            layer_flags: xr::CompositionLayerFlags::EMPTY,
            space,
            view_count: 2,
            views: proj_views.as_ptr(),
        };
        let quad_layer = xr::CompositionLayerQuad {
            ty: xr::CompositionLayerQuad::TYPE,
            next: std::ptr::null(),
            layer_flags: xr::CompositionLayerFlags::EMPTY,
            space,
            eye_visibility: xr::EyeVisibility::BOTH,
            sub_image: sub_image(quad.0, QUAD),
            pose: xr::Posef { orientation: xr::Quaternionf::IDENTITY, position: xr::Vector3f { x: 0.0, y: 0.0, z: -1.5 } },
            size: xr::Extent2Df { width: 0.6, height: 0.6 },
        };
        let layers: Vec<*const xr::CompositionLayerBaseHeader> = if depth_mode {
            vec![&proj as *const _ as *const _]
        } else {
            vec![&proj as *const _ as *const _, &quad_layer as *const _ as *const _]
        };
        let fei = xr::FrameEndInfo {
            ty: xr::FrameEndInfo::TYPE,
            next: std::ptr::null(),
            display_time: fs.predicted_display_time,
            environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE,
            layer_count: layers.len() as u32,
            layers: layers.as_ptr(),
        };
        check!(end_frame(session, &fei));
        debug_errors += dump_messages();
    }
    check!(request_exit(session));
    next_state(xr::SessionState::STOPPING);
    check!(end_session(session));
    fence_value += 1;
    queue.Signal(&fence, fence_value).unwrap();
    fence.SetEventOnCompletion(fence_value, HANDLE::default()).unwrap();
    drop(eyes);
    drop(depths);
    drop(quad);
    check!(destroy_session(session));
    check!(destroy_instance(inst));
    debug_errors += dump_messages();

    // ------------------------------------------------ the window's picture
    let Some(snapshot) = snapshot else {
        println!("shown (set XRMIMIC_TEST_SNAPSHOT=<out.bmp> to check the picture)");
        return 0;
    };
    let Ok(b) = std::fs::read(&snapshot) else {
        eprintln!("FAIL: no window snapshot at {}", snapshot.display());
        return 1;
    };
    let w = i32::from_le_bytes(b[18..22].try_into().unwrap());
    let h = -i32::from_le_bytes(b[22..26].try_into().unwrap());
    let px = |x: i32, y: i32| {
        let o = 54 + ((y * w + x) * 4) as usize;
        [b[o + 2], b[o + 1], b[o]]
    };
    // The view sits under the 34 px toolbar, letterboxed to the frame's aspect.
    let top = 34;
    let (vw0, vh0) = (w as f32, (h - top) as f32);
    let aspect = 2.0f32;
    let (mut vw, mut vh) = (vw0, vw0 / aspect);
    if vh > vh0 {
        vh = vh0;
        vw = vh0 * aspect;
    }
    let (x0, y0) = ((vw0 - vw) * 0.5, top as f32 + (vh0 - vh) * 0.5);
    let at = |e: usize, fx: f32, fy: f32| {
        ((x0 + e as f32 * vw * 0.5 + fx * vw * 0.5).round() as i32, (y0 + fy * vh).round() as i32)
    };
    // Depth greys are exact values (an sRGB-encoded grey of 138 shows as 194).
    let tolerance = if depth_mode { 6 } else { 40 };
    let near = |c: [u8; 3], want: [u8; 3]| c.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < tolerance);
    let mut ok = true;
    let mut expect = |what: String, (x, y): (i32, i32), want: [u8; 3]| {
        let c = px(x, y);
        let good = near(c, want);
        println!("{} {what} at ({x}, {y}): rgb {c:?}, want {want:?}", if good { "ok  " } else { "FAIL" });
        ok &= good;
    };
    let side = ["left", "right"];
    for e in 0..2 {
        if depth_mode {
            for (fx, fy) in [(0.5f32, 0.1f32), (0.15, 0.3), (0.5, 0.5), (0.85, 0.7), (0.3, 0.9)] {
                let metres = row_metres(fy * EYE as f32 - 0.5);
                let g = (depth_shade(metres) * 255.0).round() as u8;
                expect(format!("{} eye depth, {metres:.2} m, at ({fx}, {fy})", side[e]), at(e, fx, fy), [g, g, g]);
            }
        } else if msaa {
            expect(format!("{} eye (MSAA, resolved)", side[e]), at(e, 0.15, 0.15), patterns[e].0);
            expect(format!("{} eye, lower corner (MSAA)", side[e]), at(e, 0.85, 0.85), patterns[e].0);
        } else {
            expect(format!("{} eye, top half", side[e]), at(e, 0.15, 0.15), patterns[e].0);
            expect(format!("{} eye, bottom half", side[e]), at(e, 0.15, 0.85), patterns[e].1);
        }
        if !depth_mode {
            // The quad straight ahead covers the middle of each eye.
            expect(format!("{} eye, blue quad ahead", side[e]), at(e, 0.5 + if e == 0 { 0.02 } else { -0.02 }, 0.5), [0, 0, 255]);
        }
    }
    if debug_errors > 0 {
        println!("FAIL {debug_errors} D3D12 debug layer errors");
        ok = false;
    }
    println!("{}", if ok { "PASS" } else { "FAIL" });
    if ok {
        0
    } else {
        1
    }
}
