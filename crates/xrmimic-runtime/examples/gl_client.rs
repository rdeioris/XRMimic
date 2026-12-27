//! A native OpenGL OpenXR client (XR_KHR_opengl_enable) for checking that an
//! OpenGL app's frames reach the headset window. Windows only.
//!
//!   XRMIMIC_TEST_SNAPSHOT=<out.bmp> cargo run --release -p xrmimic-runtime --example gl_client
//!   ... -- msaa       (4x MSAA eye swapchains)
//!   ... -- array      (one swapchain of two layers, an eye in each)
//!   ... -- depth      (GL_DEPTH_COMPONENT32F depth per eye; checks the window's depth view)
//!   ... -- depth16    (the same with GL_DEPTH_COMPONENT16)
//!   ... -- depth24    (the same with GL_DEPTH24_STENCIL8)
//!
//! The GL twin of d3d12_client: it talks to the runtime directly (no loader),
//! makes a hidden window and a GL 4.5 core context (a debug one: GL errors
//! fail the run) and paints with scissored clears. Each eye is a 256 x 256
//! GL_SRGB8_ALPHA8 swapchain (GL_RGBA8 in depth modes, so the depth view's
//! greys are not sRGB-encoded): the left eye red over yellow, the right eye
//! green over cyan (GL's rows start at the bottom, so a picture the runtime
//! leaves upside down, or with the eyes swapped, is caught), and a blue quad
//! layer 0.6 m wide sits 1.5 m straight ahead. In `depth` modes each eye's
//! depth runs from 1 m at the top row to 8 m at the bottom (one scissored
//! clear per row), the left eye with ordinary Z (0.1..100 m) and the right
//! with reversed infinite Z.

#[cfg(not(windows))]
fn main() {
    eprintln!("gl_client runs on Windows only");
}

#[cfg(windows)]
fn main() {
    let code = unsafe { run() };
    std::process::exit(code);
}

#[cfg(windows)]
static GL_ERRORS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(windows)]
extern "system" fn debug_message(
    _source: u32,
    ty: u32,
    _id: u32,
    severity: u32,
    len: i32,
    msg: *const u8,
    _user: *const std::ffi::c_void,
) {
    const GL_DEBUG_TYPE_ERROR: u32 = 0x824C;
    const GL_DEBUG_SEVERITY_HIGH: u32 = 0x9146;
    const GL_DEBUG_SEVERITY_MEDIUM: u32 = 0x9147;
    if ty == GL_DEBUG_TYPE_ERROR || severity == GL_DEBUG_SEVERITY_HIGH || severity == GL_DEBUG_SEVERITY_MEDIUM {
        let text = unsafe { std::slice::from_raw_parts(msg, len.max(0) as usize) };
        println!("gl [type {ty:#x} severity {severity:#x}] {}", String::from_utf8_lossy(text));
        GL_ERRORS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(windows)]
unsafe fn run() -> i32 {
    use openxr_sys as xr;
    use std::ffi::{c_char, c_void};
    use windows::core::{s, PCSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{GetDC, HDC};
    use windows::Win32::Graphics::OpenGL::*;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use xr::Handle as _;
    use xrmimic_core::math::{depth_shade, depth_value};

    let args: Vec<String> = std::env::args().collect();
    let msaa = args.iter().any(|a| a == "msaa");
    let array = args.iter().any(|a| a == "array");
    let depth16 = args.iter().any(|a| a == "depth16");
    let depth24 = args.iter().any(|a| a == "depth24");
    let depth_mode = depth16 || depth24 || args.iter().any(|a| a == "depth");
    if depth_mode {
        std::env::set_var("XRMIMIC_TEST_DEPTH_VIEW", "1");
    }
    let snapshot = std::env::var_os("XRMIMIC_TEST_SNAPSHOT").map(std::path::PathBuf::from);
    if let Some(s) = &snapshot {
        let _ = std::fs::remove_file(s);
    }

    // ------------------------------------------------ window and GL 4.5 context
    unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcA(h, m, w, l)
    }
    let instance = GetModuleHandleA(None).unwrap();
    let class = WNDCLASSA {
        style: CS_OWNDC,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: s!("xrmimic_gl_client"),
        ..Default::default()
    };
    RegisterClassA(&class);
    let hwnd = CreateWindowExA(
        WINDOW_EX_STYLE(0),
        s!("xrmimic_gl_client"),
        s!("gl_client"),
        WS_OVERLAPPEDWINDOW,
        0,
        0,
        64,
        64,
        None,
        None,
        Some(instance.into()),
        None,
    )
    .expect("CreateWindowEx");
    let hdc = GetDC(Some(hwnd));
    let pfd = PIXELFORMATDESCRIPTOR {
        nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
        iPixelType: PFD_TYPE_RGBA,
        cColorBits: 32,
        cDepthBits: 24,
        cStencilBits: 8,
        ..Default::default()
    };
    let pf = ChoosePixelFormat(hdc, &pfd);
    SetPixelFormat(hdc, pf, &pfd).expect("SetPixelFormat");
    let dummy = wglCreateContext(hdc).expect("wglCreateContext");
    wglMakeCurrent(hdc, dummy).expect("wglMakeCurrent");
    let opengl32 = GetModuleHandleA(s!("opengl32.dll")).expect("opengl32.dll");
    let proc = |name: &str| -> usize {
        let c = std::ffi::CString::new(name).unwrap();
        let p = wglGetProcAddress(PCSTR(c.as_ptr() as *const u8)).map_or(0, |f| f as usize);
        if p > 3 && p != usize::MAX {
            return p;
        }
        GetProcAddress(opengl32, PCSTR(c.as_ptr() as *const u8)).map_or(0, |f| f as usize)
    };
    type CreateContextAttribs = unsafe extern "system" fn(HDC, HGLRC, *const i32) -> HGLRC;
    let create_context: CreateContextAttribs = {
        let p = proc("wglCreateContextAttribsARB");
        assert!(p != 0, "no wglCreateContextAttribsARB");
        std::mem::transmute::<usize, CreateContextAttribs>(p)
    };
    const WGL_CONTEXT_MAJOR_VERSION_ARB: i32 = 0x2091;
    const WGL_CONTEXT_MINOR_VERSION_ARB: i32 = 0x2092;
    const WGL_CONTEXT_FLAGS_ARB: i32 = 0x2094;
    const WGL_CONTEXT_PROFILE_MASK_ARB: i32 = 0x9126;
    const WGL_CONTEXT_DEBUG_BIT_ARB: i32 = 0x1;
    const WGL_CONTEXT_CORE_PROFILE_BIT_ARB: i32 = 0x1;
    let attribs = [
        WGL_CONTEXT_MAJOR_VERSION_ARB,
        4,
        WGL_CONTEXT_MINOR_VERSION_ARB,
        5,
        WGL_CONTEXT_PROFILE_MASK_ARB,
        WGL_CONTEXT_CORE_PROFILE_BIT_ARB,
        WGL_CONTEXT_FLAGS_ARB,
        WGL_CONTEXT_DEBUG_BIT_ARB,
        0,
    ];
    let hglrc = create_context(hdc, HGLRC::default(), attribs.as_ptr());
    if hglrc.is_invalid() {
        eprintln!("FAIL: no GL 4.5 core context");
        return 1;
    }
    wglMakeCurrent(hdc, hglrc).expect("wglMakeCurrent");
    let _ = wglDeleteContext(dummy);

    macro_rules! gl {
        ($name:literal, fn($($a:ty),*) $(-> $r:ty)?) => {{
            let p = proc($name);
            assert!(p != 0, concat!("no ", $name));
            std::mem::transmute::<usize, unsafe extern "system" fn($($a),*) $(-> $r)?>(p)
        }};
    }
    let gl_create_framebuffers = gl!("glCreateFramebuffers", fn(i32, *mut u32));
    let gl_named_framebuffer_texture = gl!("glNamedFramebufferTexture", fn(u32, u32, u32, i32));
    let gl_named_framebuffer_texture_layer = gl!("glNamedFramebufferTextureLayer", fn(u32, u32, u32, i32, i32));
    let gl_check_status = gl!("glCheckNamedFramebufferStatus", fn(u32, u32) -> u32);
    let gl_clear_named_framebuffer_fv = gl!("glClearNamedFramebufferfv", fn(u32, u32, i32, *const f32));
    let gl_debug_callback = gl!(
        "glDebugMessageCallback",
        fn(extern "system" fn(u32, u32, u32, u32, i32, *const u8, *const c_void), *const c_void)
    );
    const GL_FRAMEBUFFER: u32 = 0x8D40;
    const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
    const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
    const GL_DEPTH_ATTACHMENT: u32 = 0x8D00;
    const GL_COLOR: u32 = 0x1800;
    const GL_DEPTH: u32 = 0x1801;
    const GL_DEBUG_OUTPUT: u32 = 0x92E0;
    const GL_DEBUG_OUTPUT_SYNCHRONOUS: u32 = 0x8242;
    const GL_SRGB8_ALPHA8: i64 = 0x8C43;
    const GL_RGBA8: i64 = 0x8058;
    const GL_DEPTH_COMPONENT32F: i64 = 0x8CAC;
    const GL_DEPTH_COMPONENT16: i64 = 0x81A5;
    const GL_DEPTH24_STENCIL8: i64 = 0x88F0;
    // Leave a GL error unread, as apps do: xrCreateSwapchain must not take it
    // for its own. Made before the debug callback, which would count it.
    glEnable(0);
    glEnable(GL_DEBUG_OUTPUT);
    glEnable(GL_DEBUG_OUTPUT_SYNCHRONOUS);
    gl_debug_callback(debug_message, std::ptr::null());
    println!(
        "GL {}",
        std::ffi::CStr::from_ptr(glGetString(GL_VERSION) as *const c_char).to_string_lossy()
    );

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
    let exts = [c"XR_KHR_opengl_enable".as_ptr(), c"XR_KHR_composition_layer_depth".as_ptr()];
    let mut app = xr::ApplicationInfo {
        application_name: [0; xr::MAX_APPLICATION_NAME_SIZE],
        application_version: 1,
        engine_name: [0; xr::MAX_ENGINE_NAME_SIZE],
        engine_version: 0,
        api_version: xr::Version::new(1, 0, 0),
    };
    for (d, s) in app.application_name.iter_mut().zip(b"XRMimic gl_client") {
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
    let gl_reqs = func!(inst, "xrGetOpenGLGraphicsRequirementsKHR", xr::pfn::GetOpenGLGraphicsRequirementsKHR);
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
    let destroy_swapchain = func!(inst, "xrDestroySwapchain", xr::pfn::DestroySwapchain);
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
    let mut gr: xr::GraphicsRequirementsOpenGLKHR = std::mem::zeroed();
    gr.ty = xr::GraphicsRequirementsOpenGLKHR::TYPE;
    check!(gl_reqs(inst, system, &mut gr));
    if gr.min_api_version_supported != xr::Version::new(4, 5, 0) {
        eprintln!("FAIL: minimum GL version {:?}, want 4.5", gr.min_api_version_supported);
        return 1;
    }
    println!("ok   GL requirements: {:?} to {:?}", gr.min_api_version_supported, gr.max_api_version_supported);

    // ------------------------------------------------ session
    let binding = xr::GraphicsBindingOpenGLWin32KHR {
        ty: xr::GraphicsBindingOpenGLWin32KHR::TYPE,
        next: std::ptr::null(),
        h_dc: hdc.0 as isize,
        h_glrc: hglrc.0 as isize,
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
    // Depth modes paint the eyes GL_RGBA8: the window's depth view is drawn
    // into a frame of the eyes' format, so with sRGB eyes its greys would be
    // sRGB-encoded (as d3d12_client and vk_client, which use UNORM eyes).
    let colour = if depth_mode { GL_RGBA8 } else { GL_SRGB8_ALPHA8 };
    let depth_format = if depth16 {
        GL_DEPTH_COMPONENT16
    } else if depth24 {
        GL_DEPTH24_STENCIL8
    } else {
        GL_DEPTH_COMPONENT32F
    };
    for f in [colour, depth_format] {
        if !formats.contains(&f) {
            eprintln!("FAIL: the runtime does not offer GL format {f:#x} (offers {formats:x?})");
            return 1;
        }
    }
    if formats[0] != GL_SRGB8_ALPHA8 {
        eprintln!("FAIL: the preferred format is {:#x}, want GL_SRGB8_ALPHA8", formats[0]);
        return 1;
    }
    println!("ok   swapchain formats are GL formats: {formats:x?}");
    const EYE: u32 = 256;
    const QUAD: u32 = 64;
    let make_swapchain = |format: i64, w: u32, samples: u32, layers: u32, usage: xr::SwapchainUsageFlags| {
        let ci = xr::SwapchainCreateInfo {
            ty: xr::SwapchainCreateInfo::TYPE,
            next: std::ptr::null(),
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: usage,
            format,
            sample_count: samples,
            width: w,
            height: w,
            face_count: 1,
            array_size: layers,
            mip_count: 1,
        };
        let mut sc = xr::Swapchain::NULL;
        check!(create_swapchain(session, &ci, &mut sc));
        let mut n = 0u32;
        check!(enum_images(sc, 0, &mut n, std::ptr::null_mut()));
        let mut imgs =
            vec![xr::SwapchainImageOpenGLKHR { ty: xr::SwapchainImageOpenGLKHR::TYPE, next: std::ptr::null_mut(), image: 0 }; n as usize];
        check!(enum_images(sc, n, &mut n, imgs.as_mut_ptr() as *mut xr::SwapchainImageBaseHeader));
        (sc, imgs.iter().map(|i| i.image).collect::<Vec<u32>>())
    };
    let samples = if msaa { 4 } else { 1 };
    let colour_usage = xr::SwapchainUsageFlags::COLOR_ATTACHMENT;
    let depth_usage = xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT;
    // Eye e: (swapchain, images, array index).
    let eyes: Vec<(xr::Swapchain, Vec<u32>, u32)> = if array {
        let (sc, imgs) = make_swapchain(colour, EYE, samples, 2, colour_usage);
        vec![(sc, imgs.clone(), 0), (sc, imgs, 1)]
    } else {
        (0..2)
            .map(|_| {
                let (sc, imgs) = make_swapchain(colour, EYE, samples, 1, colour_usage);
                (sc, imgs, 0)
            })
            .collect()
    };
    let depths: Vec<_> =
        if depth_mode { (0..2).map(|_| make_swapchain(depth_format, EYE, 1, 1, depth_usage)).collect() } else { Vec::new() };
    let quad = make_swapchain(colour, QUAD, 1, 1, colour_usage);
    let mut fbo = 0u32;
    gl_create_framebuffers(1, &mut fbo);

    // The eyes' pictures: top half and bottom half colours.
    let patterns = [([255u8, 0, 0], [255u8, 255, 0]), ([0u8, 255, 0], [0u8, 255, 255])];
    let rgba = |c: [u8; 3]| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0];
    // Depth: the left eye with ordinary Z (0.1..100 m), the right with
    // reversed infinite Z; both from 1 m at the top row to 8 m at the bottom.
    let depth_eyes = [(0.1f32, 100.0f32), (f32::INFINITY, 0.1)];
    let row_metres = |y: f32| 1.0 + 7.0 * y / (EYE - 1) as f32;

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
    let sub_image = |sc: xr::Swapchain, w: u32, layer: u32| xr::SwapchainSubImage {
        swapchain: sc,
        image_rect: xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 }, extent: xr::Extent2Di { width: w as i32, height: w as i32 } },
        image_array_index: layer,
    };
    let mut incomplete = false;
    let mut check_fbo = |what: &str| {
        let status = gl_check_status(fbo, GL_FRAMEBUFFER);
        if status != GL_FRAMEBUFFER_COMPLETE && !incomplete {
            println!("FAIL {what}: framebuffer status {status:#x}");
            incomplete = true;
        }
    };

    // ------------------------------------------------ frames
    let frame_count = if snapshot.is_some() { 400 } else { 60 * 60 };
    let mut last_views = [xr::View { ty: xr::View::TYPE, next: std::ptr::null_mut(), pose: xr::Posef::IDENTITY, fov: std::mem::zeroed() }; 2];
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
        let eye_idx: Vec<usize> = if array {
            let i = acquire_image(eyes[0].0);
            vec![i, i]
        } else {
            eyes.iter().map(|(sc, _, _)| acquire_image(*sc)).collect()
        };
        let depth_idx: Vec<usize> = depths.iter().map(|(sc, _)| acquire_image(*sc)).collect();
        let quad_idx = acquire_image(quad.0);
        glEnable(GL_SCISSOR_TEST);
        for e in 0..2 {
            let (_, imgs, layer) = &eyes[e];
            let tex = imgs[eye_idx[e]];
            if array {
                gl_named_framebuffer_texture_layer(fbo, GL_COLOR_ATTACHMENT0, tex, 0, *layer as i32);
            } else {
                gl_named_framebuffer_texture(fbo, GL_COLOR_ATTACHMENT0, tex, 0);
            }
            gl_named_framebuffer_texture(fbo, GL_DEPTH_ATTACHMENT, 0, 0);
            check_fbo("eye");
            // GL's rows start at the bottom: the top half is y >= EYE / 2.
            let (top, bottom) = patterns[e];
            glScissor(0, (EYE / 2) as i32, EYE as i32, (EYE / 2) as i32);
            gl_clear_named_framebuffer_fv(fbo, GL_COLOR, 0, rgba(top).as_ptr());
            glScissor(0, 0, EYE as i32, (EYE / 2) as i32);
            gl_clear_named_framebuffer_fv(fbo, GL_COLOR, 0, rgba(bottom).as_ptr());
            if let Some((_, dimgs)) = depths.get(e) {
                gl_named_framebuffer_texture(fbo, GL_DEPTH_ATTACHMENT, dimgs[depth_idx[e]], 0);
                check_fbo("depth");
                glDepthMask(1);
                let (near, far) = depth_eyes[e];
                for y in 0..EYE {
                    // GL row y is the picture's row EYE - 1 - y.
                    let z = depth_value(row_metres((EYE - 1 - y) as f32), 0.0, 1.0, near, far);
                    glScissor(0, y as i32, EYE as i32, 1);
                    gl_clear_named_framebuffer_fv(fbo, GL_DEPTH, 0, &z);
                }
                gl_named_framebuffer_texture(fbo, GL_DEPTH_ATTACHMENT, 0, 0);
            }
        }
        glDisable(GL_SCISSOR_TEST);
        gl_named_framebuffer_texture(fbo, GL_COLOR_ATTACHMENT0, quad.1[quad_idx], 0);
        check_fbo("quad");
        gl_clear_named_framebuffer_fv(fbo, GL_COLOR, 0, [0.0f32, 0.0, 1.0, 1.0].as_ptr());
        gl_named_framebuffer_texture(fbo, GL_COLOR_ATTACHMENT0, 0, 0);
        let mut released: Vec<xr::Swapchain> = Vec::new();
        for sc in eyes.iter().map(|e| e.0).chain(depths.iter().map(|d| d.0)).chain(std::iter::once(quad.0)) {
            if !released.contains(&sc) {
                check!(release(sc, std::ptr::null()));
                released.push(sc);
            }
        }

        let depth_infos: Vec<xr::CompositionLayerDepthInfoKHR> = depths
            .iter()
            .enumerate()
            .map(|(e, (sc, _))| xr::CompositionLayerDepthInfoKHR {
                ty: xr::CompositionLayerDepthInfoKHR::TYPE,
                next: std::ptr::null(),
                sub_image: sub_image(*sc, EYE, 0),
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
                sub_image: sub_image(eyes[e].0, EYE, eyes[e].2),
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
            sub_image: sub_image(quad.0, QUAD, 0),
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
    }
    check!(request_exit(session));
    next_state(xr::SessionState::STOPPING);
    check!(end_session(session));
    glFinish();
    let mut destroyed: Vec<xr::Swapchain> = Vec::new();
    for sc in eyes.iter().map(|e| e.0).chain(depths.iter().map(|d| d.0)).chain(std::iter::once(quad.0)) {
        if !destroyed.contains(&sc) {
            check!(destroy_swapchain(sc));
            destroyed.push(sc);
        }
    }
    check!(destroy_session(session));
    check!(destroy_instance(inst));
    glFinish();
    let gl_errors = GL_ERRORS.load(std::sync::atomic::Ordering::SeqCst);
    let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
    let _ = wglDeleteContext(hglrc);
    let _ = DestroyWindow(hwnd);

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
    let near = |c: [u8; 3], want: [u8; 3]| c.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < 40);
    let mut ok = !incomplete;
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
        } else {
            let how = if msaa { " (MSAA, resolved)" } else { "" };
            expect(format!("{} eye, top half{how}", side[e]), at(e, 0.15, 0.15), patterns[e].0);
            expect(format!("{} eye, bottom half{how}", side[e]), at(e, 0.15, 0.85), patterns[e].1);
            // The quad straight ahead covers the middle of each eye.
            expect(format!("{} eye, blue quad ahead", side[e]), at(e, 0.5 + if e == 0 { 0.02 } else { -0.02 }, 0.5), [0, 0, 255]);
        }
    }
    if gl_errors > 0 {
        println!("FAIL {gl_errors} GL debug errors");
        ok = false;
    }
    println!("{}", if ok { "PASS" } else { "FAIL" });
    if ok {
        0
    } else {
        1
    }
}
