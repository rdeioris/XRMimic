//! A native D3D11 OpenXR client for XR_VARJO_quad_views: it pretends to be a
//! Varjo app and checks that the headset window shows its four views.
//!
//!   XRMIMIC_TEST_SNAPSHOT=<out.bmp> cargo run --release -p xrmimic-runtime --example quad_views_client
//!   cargo run --release -p xrmimic-runtime --example quad_views_client   (shows it for 60 s)
//!
//! It picks the Varjo XR-4 preset (XRMIMIC_DEVICE=varjoxr4, unless set),
//! enables XR_VARJO_quad_views and checks what the API says of the
//! PRIMARY_QUAD_VARJO view configuration: it is listed, it has four views
//! (two context views, then two focus views with their own recommended size),
//! xrLocateViews gives four, the focus views at the eyes' poses with a field
//! of view 40% of the context views' tangents, centred. It begins a quad-views
//! session and renders:
//!   context views: the left eye red over yellow, the right green over cyan;
//!   focus views: magenta in the left eye, blue in the right, each with a
//!   white border one texel wide;
//! and ends each frame with a projection layer of four views (once, first, a
//! layer of three views, which must be refused).
//! With XRMIMIC_TEST_SNAPSHOT the window photographs itself; the client then
//! checks that each eye shows its inset colour in the middle, inside the
//! focus field of view, and its context colours outside it.

#[cfg(not(windows))]
fn main() {
    eprintln!("quad_views_client needs Windows (D3D11)");
}

#[cfg(windows)]
fn main() {
    let code = unsafe { run() };
    std::process::exit(code);
}

#[cfg(windows)]
unsafe fn run() -> i32 {
    use openxr_sys as xr;
    use std::ffi::c_char;
    use windows::core::Interface;
    use windows::Win32::Foundation::{HMODULE, LUID, RECT};
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::*;
    use xr::Handle as _;

    let snapshot = std::env::var_os("XRMIMIC_TEST_SNAPSHOT").map(std::path::PathBuf::from);
    if let Some(s) = &snapshot {
        let _ = std::fs::remove_file(s);
    }
    // A Varjo XR-4: its preset offers XR_VARJO_quad_views.
    if std::env::var_os("XRMIMIC_DEVICE").is_none() {
        std::env::set_var("XRMIMIC_DEVICE", "varjoxr4");
    }
    if snapshot.is_none() && std::env::var_os("XRMIMIC_TOPMOST").is_none() {
        std::env::set_var("XRMIMIC_TOPMOST", "1");
    }
    let frame_count = if snapshot.is_some() { 300 } else { 60 * 90 };
    let mut ok = true;
    let mut report = |good: bool, what: String| {
        println!("{} {what}", if good { "ok  " } else { "FAIL" });
        ok &= good;
    };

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
    const QUAD: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_QUAD_VARJO;
    const STEREO: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;

    // ------------------------------------------------ the extension is offered
    let enum_exts = func!(xr::Instance::NULL, "xrEnumerateInstanceExtensionProperties", xr::pfn::EnumerateInstanceExtensionProperties);
    let mut n = 0u32;
    check!(enum_exts(std::ptr::null(), 0, &mut n, std::ptr::null_mut()));
    let mut props = vec![
        xr::ExtensionProperties {
            ty: xr::ExtensionProperties::TYPE,
            next: std::ptr::null_mut(),
            extension_name: [0; xr::MAX_EXTENSION_NAME_SIZE],
            extension_version: 0
        };
        n as usize
    ];
    check!(enum_exts(std::ptr::null(), n, &mut n, props.as_mut_ptr()));
    let name = |p: &xr::ExtensionProperties| {
        std::ffi::CStr::from_ptr(p.extension_name.as_ptr()).to_string_lossy().into_owned()
    };
    let offered = props.iter().find(|p| name(p) == "XR_VARJO_quad_views").map(|p| p.extension_version);
    report(offered == Some(1), format!("XR_VARJO_quad_views offered (Varjo XR-4 preset): version {offered:?}, want 1"));
    if offered.is_none() {
        println!("FAIL");
        return 1;
    }

    // ------------------------------------------------ instances
    let create_instance = func!(xr::Instance::NULL, "xrCreateInstance", xr::pfn::CreateInstance);
    let make_instance = |exts: &[*const c_char]| {
        let mut app = xr::ApplicationInfo {
            application_name: [0; xr::MAX_APPLICATION_NAME_SIZE],
            application_version: 1,
            engine_name: [0; xr::MAX_ENGINE_NAME_SIZE],
            engine_version: 0,
            api_version: xr::Version::new(1, 0, 0),
        };
        for (d, s) in app.application_name.iter_mut().zip(b"XRMimic quad_views_client") {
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
        inst
    };
    let sgi = xr::SystemGetInfo {
        ty: xr::SystemGetInfo::TYPE,
        next: std::ptr::null(),
        form_factor: xr::FormFactor::HEAD_MOUNTED_DISPLAY,
    };
    let configs = |inst: xr::Instance, system: xr::SystemId| {
        let f = func!(inst, "xrEnumerateViewConfigurations", xr::pfn::EnumerateViewConfigurations);
        let mut n = 0u32;
        check!(f(inst, system, 0, &mut n, std::ptr::null_mut()));
        let mut v = vec![xr::ViewConfigurationType::from_raw(0); n as usize];
        check!(f(inst, system, n, &mut n, v.as_mut_ptr()));
        v
    };
    // Without the extension enabled the quad configuration is not there.
    {
        let inst = make_instance(&[c"XR_KHR_D3D11_enable".as_ptr()]);
        let get_system = func!(inst, "xrGetSystem", xr::pfn::GetSystem);
        let mut system = xr::SystemId::NULL;
        check!(get_system(inst, &sgi, &mut system));
        let v = configs(inst, system);
        report(v == [STEREO], format!("view configurations without the extension: {v:?}, want stereo only"));
        let enum_views = func!(inst, "xrEnumerateViewConfigurationViews", xr::pfn::EnumerateViewConfigurationViews);
        let mut n = 0u32;
        let r = enum_views(inst, system, QUAD, 0, &mut n, std::ptr::null_mut());
        report(
            r == xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED,
            format!("quad views without the extension: {r:?}, want ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED"),
        );
        let destroy_instance = func!(inst, "xrDestroyInstance", xr::pfn::DestroyInstance);
        check!(destroy_instance(inst));
    }
    let inst = make_instance(&[c"XR_KHR_D3D11_enable".as_ptr(), c"XR_VARJO_quad_views".as_ptr()]);
    let get_system = func!(inst, "xrGetSystem", xr::pfn::GetSystem);
    let reqs = func!(inst, "xrGetD3D11GraphicsRequirementsKHR", xr::pfn::GetD3D11GraphicsRequirementsKHR);
    let create_session = func!(inst, "xrCreateSession", xr::pfn::CreateSession);
    let poll_event = func!(inst, "xrPollEvent", xr::pfn::PollEvent);
    let begin_session = func!(inst, "xrBeginSession", xr::pfn::BeginSession);
    let end_session = func!(inst, "xrEndSession", xr::pfn::EndSession);
    let request_exit = func!(inst, "xrRequestExitSession", xr::pfn::RequestExitSession);
    let destroy_session = func!(inst, "xrDestroySession", xr::pfn::DestroySession);
    let destroy_instance = func!(inst, "xrDestroyInstance", xr::pfn::DestroyInstance);
    let create_ref_space = func!(inst, "xrCreateReferenceSpace", xr::pfn::CreateReferenceSpace);
    let view_props = func!(inst, "xrGetViewConfigurationProperties", xr::pfn::GetViewConfigurationProperties);
    let enum_views = func!(inst, "xrEnumerateViewConfigurationViews", xr::pfn::EnumerateViewConfigurationViews);
    let enum_blend = func!(inst, "xrEnumerateEnvironmentBlendModes", xr::pfn::EnumerateEnvironmentBlendModes);
    let create_swapchain = func!(inst, "xrCreateSwapchain", xr::pfn::CreateSwapchain);
    let enum_images = func!(inst, "xrEnumerateSwapchainImages", xr::pfn::EnumerateSwapchainImages);
    let acquire = func!(inst, "xrAcquireSwapchainImage", xr::pfn::AcquireSwapchainImage);
    let wait_image = func!(inst, "xrWaitSwapchainImage", xr::pfn::WaitSwapchainImage);
    let release = func!(inst, "xrReleaseSwapchainImage", xr::pfn::ReleaseSwapchainImage);
    let wait_frame = func!(inst, "xrWaitFrame", xr::pfn::WaitFrame);
    let begin_frame = func!(inst, "xrBeginFrame", xr::pfn::BeginFrame);
    let end_frame = func!(inst, "xrEndFrame", xr::pfn::EndFrame);
    let locate_views = func!(inst, "xrLocateViews", xr::pfn::LocateViews);
    let mut system = xr::SystemId::NULL;
    check!(get_system(inst, &sgi, &mut system));

    // ------------------------------------------------ the quad view configuration
    let v = configs(inst, system);
    report(v == [STEREO, QUAD], format!("view configurations: {v:?}, want stereo then PRIMARY_QUAD_VARJO"));
    let mut vp: xr::ViewConfigurationProperties = std::mem::zeroed();
    vp.ty = xr::ViewConfigurationProperties::TYPE;
    let r = view_props(inst, system, QUAD, &mut vp);
    report(
        r == xr::Result::SUCCESS && vp.view_configuration_type == QUAD && vp.fov_mutable == xr::FALSE,
        format!("xrGetViewConfigurationProperties(quad): {r:?}, type {:?}", vp.view_configuration_type),
    );
    let mut count = 0u32;
    check!(enum_views(inst, system, QUAD, 0, &mut count, std::ptr::null_mut()));
    report(count == 4, format!("xrEnumerateViewConfigurationViews(quad): {count} views, want 4"));
    let mut vcv: [xr::ViewConfigurationView; 4] = std::mem::zeroed();
    for v in &mut vcv {
        v.ty = xr::ViewConfigurationView::TYPE;
    }
    let r = enum_views(inst, system, QUAD, 2, &mut count, vcv.as_mut_ptr());
    report(r == xr::Result::ERROR_SIZE_INSUFFICIENT, format!("room for 2 of the 4 views: {r:?}, want ERROR_SIZE_INSUFFICIENT"));
    check!(enum_views(inst, system, QUAD, 4, &mut count, vcv.as_mut_ptr()));
    let rec = |i: usize| (vcv[i].recommended_image_rect_width, vcv[i].recommended_image_rect_height);
    report(rec(0) == rec(1) && rec(2) == rec(3), format!("eyes alike: context {:?} {:?}, focus {:?} {:?}", rec(0), rec(1), rec(2), rec(3)));
    let want_focus = ((rec(0).0 as f32 * 0.8).round() as u32, (rec(0).1 as f32 * 0.8).round() as u32);
    report(rec(2) == want_focus, format!("focus views' own recommended size {:?}, want {want_focus:?}", rec(2)));
    let mut modes = [xr::EnvironmentBlendMode::from_raw(0); 4];
    let mut n_modes = 0;
    let r = enum_blend(inst, system, QUAD, 4, &mut n_modes, modes.as_mut_ptr());
    report(r == xr::Result::SUCCESS && n_modes == 3, format!("blend modes for the quad configuration: {r:?}, {n_modes}"));

    // ------------------------------------------------ device and session
    let mut gr: xr::GraphicsRequirementsD3D11KHR = std::mem::zeroed();
    gr.ty = xr::GraphicsRequirementsD3D11KHR::TYPE;
    check!(reqs(inst, system, &mut gr));
    let luid = LUID { LowPart: gr.adapter_luid.LowPart, HighPart: gr.adapter_luid.HighPart };
    let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
    let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).unwrap();
    let mut device = None;
    let mut context = None;
    D3D11CreateDevice(
        &adapter,
        D3D_DRIVER_TYPE_UNKNOWN,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_FLAG(0),
        Some(&[D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        Some(&mut context),
    )
    .unwrap();
    let device: ID3D11Device = device.unwrap();
    let context: ID3D11DeviceContext1 = context.unwrap().cast().unwrap();
    let binding = xr::GraphicsBindingD3D11KHR {
        ty: xr::GraphicsBindingD3D11KHR::TYPE,
        next: std::ptr::null(),
        device: device.as_raw(),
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
        for _ in 0..500 {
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
    let sbi = xr::SessionBeginInfo { ty: xr::SessionBeginInfo::TYPE, next: std::ptr::null(), primary_view_configuration_type: QUAD };
    let r = begin_session(session, &sbi);
    report(r == xr::Result::SUCCESS, format!("xrBeginSession(PRIMARY_QUAD_VARJO): {r:?}"));
    if r != xr::Result::SUCCESS {
        println!("FAIL");
        return 1;
    }
    let rsci = xr::ReferenceSpaceCreateInfo {
        ty: xr::ReferenceSpaceCreateInfo::TYPE,
        next: std::ptr::null(),
        reference_space_type: xr::ReferenceSpaceType::LOCAL,
        pose_in_reference_space: xr::Posef::IDENTITY,
    };
    let mut local = xr::Space::NULL;
    check!(create_ref_space(session, &rsci, &mut local));

    // ------------------------------------------------ swapchains
    // The recommended sizes are a Varjo's (3840 wide): render at about 512
    // across, keeping the context and focus views' proportions.
    let scale = 512.0 / rec(0).0 as f32;
    let size = |i: usize| (((rec(i).0 as f32) * scale).round() as u32, ((rec(i).1 as f32) * scale).round() as u32);
    let (cw, ch) = size(0);
    let (fw, fh) = size(2);
    const RGBA8: i64 = 28; // DXGI_FORMAT_R8G8B8A8_UNORM
    let make = |w: u32, h: u32| -> (xr::Swapchain, Vec<ID3D11RenderTargetView>) {
        let ci = xr::SwapchainCreateInfo {
            ty: xr::SwapchainCreateInfo::TYPE,
            next: std::ptr::null(),
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT,
            format: RGBA8,
            sample_count: 1,
            width: w,
            height: h,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        };
        let mut sc = xr::Swapchain::NULL;
        check!(create_swapchain(session, &ci, &mut sc));
        let mut n = 0;
        check!(enum_images(sc, 0, &mut n, std::ptr::null_mut()));
        let mut imgs: Vec<xr::SwapchainImageD3D11KHR> = (0..n)
            .map(|_| xr::SwapchainImageD3D11KHR {
                ty: xr::SwapchainImageD3D11KHR::TYPE,
                next: std::ptr::null_mut(),
                texture: std::ptr::null_mut(),
            })
            .collect();
        check!(enum_images(sc, n, &mut n, imgs.as_mut_ptr() as *mut xr::SwapchainImageBaseHeader));
        let rtvs = imgs
            .iter()
            .map(|i| {
                let tex = ID3D11Texture2D::from_raw_borrowed(&i.texture).unwrap();
                let mut rtv = None;
                device.CreateRenderTargetView(tex, None, Some(&mut rtv)).unwrap();
                rtv.unwrap()
            })
            .collect();
        (sc, rtvs)
    };
    // Views 0, 1: context; 2, 3: focus.
    let chains: Vec<_> = (0..4).map(|i| if i < 2 { make(cw, ch) } else { make(fw, fh) }).collect();
    let context_colours = [([1.0f32, 0.0, 0.0], [1.0f32, 1.0, 0.0]), ([0.0, 1.0, 0.0], [0.0, 1.0, 1.0])];
    let focus_colours = [[1.0f32, 0.0, 1.0], [0.0, 0.0, 1.0]];
    let rgba = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
    let paint = |i: usize, rtv: &ID3D11RenderTargetView| {
        if i < 2 {
            let (top, bottom) = context_colours[i];
            let half = (ch / 2) as i32;
            context.ClearView(rtv, &rgba(top), Some(&[RECT { left: 0, top: 0, right: cw as i32, bottom: half }]));
            context.ClearView(rtv, &rgba(bottom), Some(&[RECT { left: 0, top: half, right: cw as i32, bottom: ch as i32 }]));
        } else {
            context.ClearRenderTargetView(rtv, &[1.0, 1.0, 1.0, 1.0]);
            let inner = RECT { left: 1, top: 1, right: fw as i32 - 1, bottom: fh as i32 - 1 };
            context.ClearView(rtv, &rgba(focus_colours[i - 2]), Some(&[inner]));
        }
    };

    // ------------------------------------------------ frames
    let zero_view = xr::View { ty: xr::View::TYPE, next: std::ptr::null_mut(), pose: xr::Posef::IDENTITY, fov: std::mem::zeroed() };
    let mut last_views = [zero_view; 4];
    let mut three_refused = None;
    let mut located = 0u32;
    for frame in 0..frame_count {
        let mut fs = xr::FrameState { ty: xr::FrameState::TYPE, next: std::ptr::null_mut(), ..std::mem::zeroed() };
        check!(wait_frame(session, std::ptr::null(), &mut fs));
        check!(begin_frame(session, std::ptr::null()));
        let vli = xr::ViewLocateInfo {
            ty: xr::ViewLocateInfo::TYPE,
            next: std::ptr::null(),
            view_configuration_type: QUAD,
            display_time: fs.predicted_display_time,
            space: local,
        };
        let mut vs = xr::ViewState { ty: xr::ViewState::TYPE, next: std::ptr::null_mut(), view_state_flags: xr::ViewStateFlags::EMPTY };
        let mut views = [zero_view; 4];
        check!(locate_views(session, &vli, &mut vs, 4, &mut located, views.as_mut_ptr()));
        last_views = views;
        for (i, (sc, rtvs)) in chains.iter().enumerate() {
            let mut idx = 0;
            check!(acquire(*sc, std::ptr::null(), &mut idx));
            let wi = xr::SwapchainImageWaitInfo { ty: xr::SwapchainImageWaitInfo::TYPE, next: std::ptr::null(), timeout: xr::Duration::INFINITE };
            check!(wait_image(*sc, &wi));
            paint(i, &rtvs[idx as usize]);
            check!(release(*sc, std::ptr::null()));
        }
        let pviews: Vec<xr::CompositionLayerProjectionView> = (0..4)
            .map(|i| {
                let (w, h) = if i < 2 { (cw, ch) } else { (fw, fh) };
                xr::CompositionLayerProjectionView {
                    ty: xr::CompositionLayerProjectionView::TYPE,
                    next: std::ptr::null(),
                    pose: views[i].pose,
                    fov: views[i].fov,
                    sub_image: xr::SwapchainSubImage {
                        swapchain: chains[i].0,
                        image_rect: xr::Rect2Di {
                            offset: xr::Offset2Di { x: 0, y: 0 },
                            extent: xr::Extent2Di { width: w as i32, height: h as i32 },
                        },
                        image_array_index: 0,
                    },
                }
            })
            .collect();
        let proj = xr::CompositionLayerProjection {
            ty: xr::CompositionLayerProjection::TYPE,
            next: std::ptr::null(),
            layer_flags: xr::CompositionLayerFlags::EMPTY,
            space: local,
            view_count: 4,
            views: pviews.as_ptr(),
        };
        let layers = [&proj as *const _ as *const xr::CompositionLayerBaseHeader];
        let fei = xr::FrameEndInfo {
            ty: xr::FrameEndInfo::TYPE,
            next: std::ptr::null(),
            display_time: fs.predicted_display_time,
            environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE,
            layer_count: 1,
            layers: layers.as_ptr(),
        };
        if frame == 0 {
            // Three views fit no view configuration.
            let proj3 = xr::CompositionLayerProjection { view_count: 3, ..proj };
            let layers3 = [&proj3 as *const _ as *const xr::CompositionLayerBaseHeader];
            three_refused = Some(end_frame(session, &xr::FrameEndInfo { layers: layers3.as_ptr(), ..fei }));
        }
        check!(end_frame(session, &fei));
    }
    check!(request_exit(session));
    next_state(xr::SessionState::STOPPING);
    check!(end_session(session));
    drop(chains);
    check!(destroy_session(session));
    check!(destroy_instance(inst));

    // ------------------------------------------------ what xrLocateViews said
    let views = last_views;
    report(located == 4, format!("xrLocateViews(quad): {located} views, want 4"));
    report(
        three_refused == Some(xr::Result::ERROR_VALIDATION_FAILURE),
        format!("a projection layer of 3 views: {three_refused:?}, want ERROR_VALIDATION_FAILURE"),
    );
    let tans = |f: xr::Fovf| [f.angle_left.tan(), f.angle_right.tan(), f.angle_up.tan(), f.angle_down.tan()];
    let side = ["left", "right"];
    for e in 0..2 {
        let (c, f) = (views[e], views[e + 2]);
        let same = |a: f32, b: f32| (a - b).abs() < 1e-5;
        let (p, q) = (c.pose, f.pose);
        let pose_same = same(p.position.x, q.position.x)
            && same(p.position.y, q.position.y)
            && same(p.position.z, q.position.z)
            && same(p.orientation.x, q.orientation.x)
            && same(p.orientation.y, q.orientation.y)
            && same(p.orientation.z, q.orientation.z)
            && same(p.orientation.w, q.orientation.w);
        report(pose_same, format!("{} focus view (view {}) at its eye's pose", side[e], e + 2));
        let (ct, ft) = (tans(c.fov), tans(f.fov));
        let span_ok = same((ft[1] - ft[0]) / (ct[1] - ct[0]), 0.4) && same((ft[2] - ft[3]) / (ct[2] - ct[3]), 0.4);
        let centred = same(ft[0] + ft[1], ct[0] + ct[1]) && same(ft[2] + ft[3], ct[2] + ct[3]);
        report(
            span_ok && centred,
            format!("{} focus FOV tangents {ft:?}: 40% of the context's {ct:?}, centred", side[e]),
        );
    }

    // ------------------------------------------------ the window's picture
    let Some(snapshot) = snapshot else {
        println!("shown (set XRMIMIC_TEST_SNAPSHOT=<out.bmp> to check the picture)");
        println!("{}", if ok { "PASS" } else { "FAIL" });
        return if ok { 0 } else { 1 };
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
    // The view sits under the 34 px toolbar, letterboxed to the context views' aspect.
    let (vw0, vh0) = (w as f32, (h - 34) as f32);
    let aspect = (cw * 2) as f32 / ch as f32;
    let (mut vw, mut vh) = (vw0, vw0 / aspect);
    if vh > vh0 {
        vh = vh0;
        vw = vh0 * aspect;
    }
    let (x0, y0) = ((vw0 - vw) * 0.5, 34.0 + (vh0 - vh) * 0.5);
    // A point of eye e's focus view, (u, v) across it (outside it below 0 or
    // above 1), on the screen: through its tangents into the context view's.
    let on_screen = |e: usize, u: f32, v: f32| {
        let (ct, ft) = (tans(views[e].fov), tans(views[e + 2].fov));
        let (tx, ty) = (ft[0] + u * (ft[1] - ft[0]), ft[2] - v * (ft[2] - ft[3]));
        let (cu, cv) = ((tx - ct[0]) / (ct[1] - ct[0]), (ct[2] - ty) / (ct[2] - ct[3]));
        ((x0 + e as f32 * vw * 0.5 + cu * vw * 0.5).round() as i32, (y0 + cv * vh).round() as i32)
    };
    let byte = |c: [f32; 3]| c.map(|v| (v * 255.0) as u8);
    let near = |c: [u8; 3], want: [u8; 3]| c.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < 40);
    for e in 0..2 {
        let inset = byte(focus_colours[e]);
        let (top, bottom) = (byte(context_colours[e].0), byte(context_colours[e].1));
        let mut expect = |what: &str, (x, y): (i32, i32), want: [u8; 3]| {
            let c = px(x, y);
            report(near(c, want), format!("{} eye, {what} at ({x}, {y}): rgb {c:?}, want {want:?}", side[e]));
        };
        expect("inset at the eye's centre", on_screen(e, 0.5, 0.5), inset);
        expect("inset, upper left of the focus view", on_screen(e, 0.2, 0.2), inset);
        expect("inset, lower right of the focus view", on_screen(e, 0.8, 0.8), inset);
        expect("context top colour just left of the inset", on_screen(e, -0.15, 0.3), top);
        expect("context bottom colour just right of the inset", on_screen(e, 1.15, 0.7), bottom);
        expect("context top colour above the inset", on_screen(e, 0.5, -0.2), top);
        expect("context bottom colour below the inset", on_screen(e, 0.5, 1.2), bottom);
        expect("context top colour, far corner", on_screen(e, -0.6, -0.6), top);
    }
    println!("{}", if ok { "PASS" } else { "FAIL" });
    if ok {
        0
    } else {
        1
    }
}
