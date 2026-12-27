//! A small Vulkan OpenXR app for test scripts (tests/scripts): it reads every
//! kind of input XRMimic simulates and draws what it read, so a script can
//! check with `pixel()` what the app saw. Windows and Linux.
//!
//!   XRMIMIC_SCRIPT=tests/scripts/probe_trigger.rhai cargo run --release -p xrmimic-runtime --example probe_client
//!   ... -- frames 300     (quit after 300 frames; by default it runs until the headset closes)
//!   PROBE_RESTARTS=1      (when it ends, start VR again in the same process, that many times)
//!
//! It talks to the runtime directly (no loader), like vk_client, through
//! XR_KHR_vulkan_enable2, and enables what the device offers of:
//! XR_EXT_hand_tracking and XR_EXT_hand_interaction, XR_EXT_palm_pose,
//! XR_EXT_user_presence, XR_EXT_dpad_binding (over XR_KHR_binding_modification),
//! XR_EXT_active_action_set_priority, XR_EXT_eye_gaze_interaction,
//! XR_KHR_composition_layer_depth and the controller profiles' extensions.
//! It suggests bindings for every controller profile XRMimic knows (each gets
//! the inputs it has) and for tracked hands.
//!
//! The picture: each eye is 256 x 256, a 4 x 4 grid of 64-pixel cells on a dark
//! blue background (16, 24, 40). The left eye shows the left hand, the right eye
//! the right hand. Each cell is a 56-pixel square in the middle of its cell,
//! its colour channels encoding what was read: a value 0..1 as 0..250, a press
//! as 250, a stick axis -1..1 as 0..250 (125 at rest). Nothing in a cell
//! reaches 255, so the grip markers (255 in a channel) never mix with them.
//!
//! | cell (col, row) | R | G | B |
//! | --- | --- | --- | --- |
//! | (0, 0) trigger | trigger value | trigger touch | 0 |
//! | (1, 0) squeeze | squeeze value | 0 | 0 |
//! | (2, 0) stick | x (-1..1) | y (-1..1) | click |
//! | (3, 0) buttons | A / X | B / Y | menu |
//! | (0, 1) touches | stick touch | A / X touch | B / Y touch |
//! | (1, 1) thumbrest | thumbrest touch | 0 | 0 |
//! | (2, 1) dpad | up | down | left |
//! | (3, 1) dpad | right | center | 0 |
//! | (0, 2) session | FOCUSED | VISIBLE or FOCUSED | frames ended by the app, mod 250 |
//! | (1, 2) device | frame period, ms x 10 | recommended width / 16 | recommended height / 16 |
//! | (2, 2) hand tracking | tracked | pinched (thumb and index tips < 2.5 cm) | all 26 joints valid |
//! | (3, 2) profile | 20 x (1 + its index in CONTROLLERS, then HAND_PROFILES); 0: none | 0 | 0 |
//! | (0, 3) eye gaze | gaze pose valid | yaw (-1..1 rad) | pitch (-1..1 rad) |
//! | (1, 3) palm | palm pose valid | palm to grip distance, mm x 5 | 0 |
//! | (2, 3) presence | user present (XR_EXT_user_presence) | presence events x 50 | 0 |
//! | (3, 3) menu set | menu mode | menu set's select value | haptic pulses sent, mod 10, x 25 |
//!
//! Each controller's grip position is marked with a 12-pixel square in both
//! eyes where it projects: the left controller (255, 0, 255), the right one
//! (255, 255, 0).
//!
//! What it does with the input: a trigger pulled past 0.5 sends that hand a
//! pulse (0.8, 160 Hz, 100 ms); a squeeze past 0.9 starts a vibration until
//! stopped (0.3, 80 Hz), which stops when the squeeze falls under 0.5; B / Y
//! sends the shortest pulse (XR_MIN_HAPTIC_DURATION, 1.0). The left menu
//! button toggles the menu mode: a second action set (priority 1, with
//! XR_EXT_active_action_set_priority) is synced too, its select action on the
//! right trigger, which the first set's trigger then loses.
//!
//! Depth (XR_KHR_composition_layer_depth): each eye's top half at 1 m, its
//! bottom half at 4 m (0.1..100 m, ordinary Z), for the Depth view.
//!
//! PROBE_NO_LAYER=<n>: from its n-th frame on it submits no layer.

fn main() {
    let restarts: u32 = std::env::var("PROBE_RESTARTS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let code = (0..=restarts).map(|_| unsafe { run() }).find(|code| *code != 0).unwrap_or(0);
    std::process::exit(code);
}

const EYE: u32 = 256;
const CELL: usize = 64;
const BACKGROUND: [u8; 3] = [16, 24, 40];
const MARKERS: [[u8; 3]; 2] = [[255, 0, 255], [255, 255, 0]];

/// A value 0..1 as 0..250.
fn unit(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 250.0).round() as u8
}

fn flag(b: bool) -> u8 {
    if b {
        250
    } else {
        0
    }
}

/// An axis -1..1 as 0..250.
fn axis(v: f32) -> u8 {
    ((v.clamp(-1.0, 1.0) + 1.0) * 125.0).round() as u8
}

/// One eye's picture, painted on the CPU.
struct Canvas(Vec<u8>);

impl Canvas {
    fn new() -> Canvas {
        let mut c = Canvas(vec![255; (EYE * EYE * 4) as usize]);
        c.fill(0, 0, EYE as i32, EYE as i32, BACKGROUND);
        c
    }

    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: [u8; 3]) {
        for yy in y.max(0)..(y + h).min(EYE as i32) {
            for xx in x.max(0)..(x + w).min(EYE as i32) {
                let i = ((yy as u32 * EYE + xx as u32) * 4) as usize;
                self.0[i..i + 3].copy_from_slice(&rgb);
            }
        }
    }

    fn cell(&mut self, col: usize, row: usize, rgb: [u8; 3]) {
        self.fill((col * CELL + 4) as i32, (row * CELL + 4) as i32, (CELL - 8) as i32, (CELL - 8) as i32, rgb);
    }
}

/// What the app read of one hand this frame.
#[derive(Default, Clone, Copy)]
struct Hand {
    trigger: f32,
    trigger_touch: bool,
    squeeze: f32,
    stick: [f32; 2],
    stick_click: bool,
    stick_touch: bool,
    lower: bool,
    lower_touch: bool,
    upper: bool,
    upper_touch: bool,
    menu: bool,
    thumbrest: bool,
    dpad: [bool; 5],
    grip: Option<[f32; 3]>,
    palm_mm: Option<f32>,
    tracked: bool,
    pinched: bool,
    joints_valid: bool,
    select: f32,
}

unsafe fn run() -> i32 {
    use ash::vk;
    use ash::vk::Handle as _;
    use openxr_sys as xr;
    use std::ffi::{c_char, c_void};
    use xr::Handle as _;
    use xrmimic_core::bindings::resolve;
    use xrmimic_core::device::{CONTROLLERS, HAND_PROFILES};
    use xrmimic_core::math::{depth_value, Pose, Quat, Vec3};

    let args: Vec<String> = std::env::args().collect();
    let no_layer: u64 = std::env::var("PROBE_NO_LAYER").ok().and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
    let max_frames: Option<u64> = args.iter().position(|a| a == "frames").and_then(|i| args.get(i + 1)?.parse().ok());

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

    // ------------------------------------------------ instance: what the device offers
    let offered: Vec<String> = {
        let enumerate =
            func!(xr::Instance::NULL, "xrEnumerateInstanceExtensionProperties", xr::pfn::EnumerateInstanceExtensionProperties);
        let mut n = 0u32;
        check!(enumerate(std::ptr::null(), 0, &mut n, std::ptr::null_mut()));
        let mut props = vec![
            xr::ExtensionProperties {
                ty: xr::ExtensionProperties::TYPE,
                next: std::ptr::null_mut(),
                extension_name: [0; xr::MAX_EXTENSION_NAME_SIZE],
                extension_version: 0
            };
            n as usize
        ];
        check!(enumerate(std::ptr::null(), n, &mut n, props.as_mut_ptr()));
        props.iter().map(|p| std::ffi::CStr::from_ptr(p.extension_name.as_ptr()).to_string_lossy().into_owned()).collect()
    };
    let has = |e: &str| offered.iter().any(|o| o == e);
    let wanted = [
        "XR_KHR_composition_layer_depth",
        "XR_EXT_hand_tracking",
        "XR_EXT_hand_interaction",
        "XR_EXT_palm_pose",
        "XR_EXT_user_presence",
        "XR_KHR_binding_modification",
        "XR_EXT_dpad_binding",
        "XR_EXT_active_action_set_priority",
        "XR_EXT_eye_gaze_interaction",
        "XR_META_touch_controller_plus",
        "XR_FB_touch_controller_pro",
        "XR_EXT_hp_mixed_reality_controller",
    ];
    let enabled: Vec<&str> = wanted.iter().copied().filter(|e| has(e)).collect();
    let on = |e: &str| enabled.contains(&e);
    let hand_tracking = on("XR_EXT_hand_tracking");
    let dpads = on("XR_KHR_binding_modification") && on("XR_EXT_dpad_binding");
    let priorities = on("XR_EXT_active_action_set_priority");
    let eye_gaze = on("XR_EXT_eye_gaze_interaction");
    let palm = on("XR_EXT_palm_pose");
    let depth = on("XR_KHR_composition_layer_depth");
    let names: Vec<std::ffi::CString> =
        std::iter::once("XR_KHR_vulkan_enable2").chain(enabled.iter().copied()).map(|e| std::ffi::CString::new(e).unwrap()).collect();
    let exts: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
    let mut app = xr::ApplicationInfo {
        application_name: [0; xr::MAX_APPLICATION_NAME_SIZE],
        application_version: 1,
        engine_name: [0; xr::MAX_ENGINE_NAME_SIZE],
        engine_version: 0,
        api_version: xr::Version::new(1, 0, 0),
    };
    for (d, s) in app.application_name.iter_mut().zip(b"XRMimic probe") {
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
    let create_instance = func!(xr::Instance::NULL, "xrCreateInstance", xr::pfn::CreateInstance);
    let mut inst = xr::Instance::NULL;
    check!(create_instance(&ci, &mut inst));
    println!("probe_client: extensions {}", enabled.join(" "));

    let get_system = func!(inst, "xrGetSystem", xr::pfn::GetSystem);
    let vk_reqs = func!(inst, "xrGetVulkanGraphicsRequirements2KHR", xr::pfn::GetVulkanGraphicsRequirements2KHR);
    let create_vk_instance = func!(inst, "xrCreateVulkanInstanceKHR", xr::pfn::CreateVulkanInstanceKHR);
    let get_vk_device = func!(inst, "xrGetVulkanGraphicsDevice2KHR", xr::pfn::GetVulkanGraphicsDevice2KHR);
    let create_vk_device = func!(inst, "xrCreateVulkanDeviceKHR", xr::pfn::CreateVulkanDeviceKHR);
    let create_session = func!(inst, "xrCreateSession", xr::pfn::CreateSession);
    let poll_event = func!(inst, "xrPollEvent", xr::pfn::PollEvent);
    let begin_session = func!(inst, "xrBeginSession", xr::pfn::BeginSession);
    let end_session = func!(inst, "xrEndSession", xr::pfn::EndSession);
    let request_exit = func!(inst, "xrRequestExitSession", xr::pfn::RequestExitSession);
    let destroy_session = func!(inst, "xrDestroySession", xr::pfn::DestroySession);
    let destroy_instance = func!(inst, "xrDestroyInstance", xr::pfn::DestroyInstance);
    let create_ref_space = func!(inst, "xrCreateReferenceSpace", xr::pfn::CreateReferenceSpace);
    let enum_views = func!(inst, "xrEnumerateViewConfigurationViews", xr::pfn::EnumerateViewConfigurationViews);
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
    let locate_space = func!(inst, "xrLocateSpace", xr::pfn::LocateSpace);
    let string_to_path = func!(inst, "xrStringToPath", xr::pfn::StringToPath);
    let path_to_string = func!(inst, "xrPathToString", xr::pfn::PathToString);
    let create_action_set = func!(inst, "xrCreateActionSet", xr::pfn::CreateActionSet);
    let create_action = func!(inst, "xrCreateAction", xr::pfn::CreateAction);
    let suggest = func!(inst, "xrSuggestInteractionProfileBindings", xr::pfn::SuggestInteractionProfileBindings);
    let attach = func!(inst, "xrAttachSessionActionSets", xr::pfn::AttachSessionActionSets);
    let sync_actions = func!(inst, "xrSyncActions", xr::pfn::SyncActions);
    let get_float = func!(inst, "xrGetActionStateFloat", xr::pfn::GetActionStateFloat);
    let get_bool = func!(inst, "xrGetActionStateBoolean", xr::pfn::GetActionStateBoolean);
    let get_vec2 = func!(inst, "xrGetActionStateVector2f", xr::pfn::GetActionStateVector2f);
    let create_action_space = func!(inst, "xrCreateActionSpace", xr::pfn::CreateActionSpace);
    let current_profile = func!(inst, "xrGetCurrentInteractionProfile", xr::pfn::GetCurrentInteractionProfile);
    let apply_haptic = func!(inst, "xrApplyHapticFeedback", xr::pfn::ApplyHapticFeedback);
    let stop_haptic = func!(inst, "xrStopHapticFeedback", xr::pfn::StopHapticFeedback);
    let create_hand_tracker = hand_tracking.then(|| func!(inst, "xrCreateHandTrackerEXT", xr::pfn::CreateHandTrackerEXT));
    let locate_joints = hand_tracking.then(|| func!(inst, "xrLocateHandJointsEXT", xr::pfn::LocateHandJointsEXT));

    let sgi = xr::SystemGetInfo { ty: xr::SystemGetInfo::TYPE, next: std::ptr::null(), form_factor: xr::FormFactor::HEAD_MOUNTED_DISPLAY };
    let mut system = xr::SystemId::NULL;
    check!(get_system(inst, &sgi, &mut system));
    let mut gr: xr::GraphicsRequirementsVulkanKHR = std::mem::zeroed();
    gr.ty = xr::GraphicsRequirementsVulkanKHR::TYPE;
    check!(vk_reqs(inst, system, &mut gr));

    // ------------------------------------------------ Vulkan, made by the runtime (XR_KHR_vulkan_enable2)
    let entry = ash::Entry::load().expect("the Vulkan loader");
    let vk_gipa: xr::platform::VkGetInstanceProcAddr = std::mem::transmute(entry.static_fn().get_instance_proc_addr);
    let app_info = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
    let vk_ici = vk::InstanceCreateInfo::default().application_info(&app_info);
    let xr_ici = xr::VulkanInstanceCreateInfoKHR {
        ty: xr::VulkanInstanceCreateInfoKHR::TYPE,
        next: std::ptr::null(),
        system_id: system,
        create_flags: xr::VulkanInstanceCreateFlagsKHR::EMPTY,
        pfn_get_instance_proc_addr: Some(vk_gipa),
        vulkan_create_info: &vk_ici as *const _ as *const c_void,
        vulkan_allocator: std::ptr::null(),
    };
    let mut raw_instance: xr::platform::VkInstance = std::ptr::null();
    let mut vk_result: xr::platform::VkResult = 0;
    check!(create_vk_instance(inst, &xr_ici, &mut raw_instance, &mut vk_result));
    assert_eq!(vk_result, 0, "vkCreateInstance");
    let instance = ash::Instance::load(entry.static_fn(), vk::Instance::from_raw(raw_instance as u64));
    let dgi = xr::VulkanGraphicsDeviceGetInfoKHR {
        ty: xr::VulkanGraphicsDeviceGetInfoKHR::TYPE,
        next: std::ptr::null(),
        system_id: system,
        vulkan_instance: raw_instance,
    };
    let mut raw_physical: xr::platform::VkPhysicalDevice = std::ptr::null();
    check!(get_vk_device(inst, &dgi, &mut raw_physical));
    let physical = vk::PhysicalDevice::from_raw(raw_physical as u64);
    let family = instance
        .get_physical_device_queue_family_properties(physical)
        .iter()
        .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
        .expect("a graphics queue") as u32;
    let queue_priorities = [1.0f32];
    let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&queue_priorities)];
    let vk_dci = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
    let xr_dci = xr::VulkanDeviceCreateInfoKHR {
        ty: xr::VulkanDeviceCreateInfoKHR::TYPE,
        next: std::ptr::null(),
        system_id: system,
        create_flags: xr::VulkanDeviceCreateFlagsKHR::EMPTY,
        pfn_get_instance_proc_addr: Some(vk_gipa),
        vulkan_physical_device: raw_physical,
        vulkan_create_info: &vk_dci as *const _ as *const c_void,
        vulkan_allocator: std::ptr::null(),
    };
    let mut raw_device: xr::platform::VkDevice = std::ptr::null();
    check!(create_vk_device(inst, &xr_dci, &mut raw_device, &mut vk_result));
    assert_eq!(vk_result, 0, "vkCreateDevice");
    let device = ash::Device::load(instance.fp_v1_0(), vk::Device::from_raw(raw_device as u64));
    let queue = device.get_device_queue(family, 0);
    let mem_props = instance.get_physical_device_memory_properties(physical);
    let pool = device
        .create_command_pool(
            &vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
            None,
        )
        .unwrap();
    let cmd = device.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).unwrap()[0];
    let fence = device.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();

    // ------------------------------------------------ session
    let binding = xr::GraphicsBindingVulkanKHR {
        ty: xr::GraphicsBindingVulkanKHR::TYPE,
        next: std::ptr::null(),
        instance: raw_instance,
        physical_device: raw_physical,
        device: raw_device,
        queue_family_index: family,
        queue_index: 0,
    };
    let sci = xr::SessionCreateInfo {
        ty: xr::SessionCreateInfo::TYPE,
        next: &binding as *const _ as *const _,
        create_flags: xr::SessionCreateFlags::EMPTY,
        system_id: system,
    };
    let mut session = xr::Session::NULL;
    check!(create_session(inst, &sci, &mut session));

    // ------------------------------------------------ actions
    let path = |p: &str| {
        let c = std::ffi::CString::new(p).unwrap();
        let mut out = xr::Path::NULL;
        check!(string_to_path(inst, c.as_ptr(), &mut out));
        out
    };
    let path_name = |p: xr::Path| -> String {
        if p == xr::Path::NULL {
            return String::new();
        }
        let mut buf = [0 as c_char; 256];
        let mut n = 0u32;
        check!(path_to_string(inst, p, buf.len() as u32, &mut n, buf.as_mut_ptr()));
        std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    };
    let fill_name = |dst: &mut [c_char], src: &str| {
        for (d, b) in dst.iter_mut().zip(src.bytes()) {
            *d = b as c_char;
        }
    };
    let make_set = |name: &str, priority: u32| {
        let mut asci: xr::ActionSetCreateInfo = std::mem::zeroed();
        asci.ty = xr::ActionSetCreateInfo::TYPE;
        fill_name(&mut asci.action_set_name, name);
        fill_name(&mut asci.localized_action_set_name, name);
        asci.priority = priority;
        let mut set = xr::ActionSet::NULL;
        check!(create_action_set(inst, &asci, &mut set));
        set
    };
    let set = make_set("probe", 0);
    let menu_set = priorities.then(|| make_set("menu", 1));
    let hands = [path("/user/hand/left"), path("/user/hand/right")];
    let action = |set: xr::ActionSet, name: &str, ty: xr::ActionType, per_hand: bool| {
        let mut aci: xr::ActionCreateInfo = std::mem::zeroed();
        aci.ty = xr::ActionCreateInfo::TYPE;
        aci.action_type = ty;
        if per_hand {
            aci.count_subaction_paths = 2;
            aci.subaction_paths = hands.as_ptr();
        }
        fill_name(&mut aci.action_name, name);
        fill_name(&mut aci.localized_action_name, name);
        let mut a = xr::Action::NULL;
        check!(create_action(set, &aci, &mut a));
        a
    };
    use xr::ActionType as T;
    let trigger = action(set, "trigger", T::FLOAT_INPUT, true);
    let trigger_touch = action(set, "trigger_touch", T::BOOLEAN_INPUT, true);
    let squeeze = action(set, "squeeze", T::FLOAT_INPUT, true);
    let stick = action(set, "stick", T::VECTOR2F_INPUT, true);
    let stick_click = action(set, "stick_click", T::BOOLEAN_INPUT, true);
    let stick_touch = action(set, "stick_touch", T::BOOLEAN_INPUT, true);
    let lower = action(set, "lower", T::BOOLEAN_INPUT, true);
    let lower_touch = action(set, "lower_touch", T::BOOLEAN_INPUT, true);
    let upper = action(set, "upper", T::BOOLEAN_INPUT, true);
    let upper_touch = action(set, "upper_touch", T::BOOLEAN_INPUT, true);
    let menu = action(set, "menu", T::BOOLEAN_INPUT, true);
    let thumbrest = action(set, "thumbrest", T::BOOLEAN_INPUT, true);
    let grip = action(set, "grip", T::POSE_INPUT, true);
    let aim = action(set, "aim", T::POSE_INPUT, true);
    let palm_pose = action(set, "palm", T::POSE_INPUT, true);
    let buzz = action(set, "buzz", T::VIBRATION_OUTPUT, true);
    let dpad_names = ["up", "down", "left", "right", "center"];
    let dpad: Vec<xr::Action> = dpad_names.iter().map(|d| action(set, &format!("dpad_{d}"), T::BOOLEAN_INPUT, true)).collect();
    let gaze = eye_gaze.then(|| action(set, "gaze", T::POSE_INPUT, false));
    let select = menu_set.map(|s| action(s, "select", T::FLOAT_INPUT, true));

    // Every profile gets the candidates it has (xrmimic_core::bindings
    // resolves what each profile offers).
    let mut candidates: Vec<(xr::Action, &str)> = vec![
        (trigger, "input/trigger/value"),
        (trigger, "input/select/click"),
        (trigger, "input/select/value"),
        (trigger, "input/pinch_ext/value"),
        (trigger_touch, "input/trigger/touch"),
        (squeeze, "input/squeeze/value"),
        (squeeze, "input/squeeze/click"),
        (squeeze, "input/grasp_ext/value"),
        (stick, "input/thumbstick"),
        (stick, "input/trackpad"),
        (stick_click, "input/thumbstick/click"),
        (stick_click, "input/trackpad/click"),
        (stick_touch, "input/thumbstick/touch"),
        (stick_touch, "input/trackpad/touch"),
        (lower, "input/x/click"),
        (lower, "input/a/click"),
        (lower_touch, "input/x/touch"),
        (lower_touch, "input/a/touch"),
        (upper, "input/y/click"),
        (upper, "input/b/click"),
        (upper_touch, "input/y/touch"),
        (upper_touch, "input/b/touch"),
        (menu, "input/menu/click"),
        (thumbrest, "input/thumbrest/touch"),
        (grip, "input/grip/pose"),
        (aim, "input/aim/pose"),
        (buzz, "output/haptic"),
    ];
    if palm {
        candidates.push((palm_pose, "input/palm_ext/pose"));
    }
    let dpad_paths: Vec<String> = dpad_names.iter().map(|d| format!("input/thumbstick/dpad_{d}")).collect();
    if dpads {
        for (a, p) in dpad.iter().zip(&dpad_paths) {
            candidates.push((*a, p.as_str()));
        }
    }
    if let Some(s) = select {
        candidates.push((s, "input/trigger/value"));
        candidates.push((s, "input/select/click"));
    }
    let profiles: Vec<&str> = CONTROLLERS.iter().map(|(p, _, _)| *p).chain(HAND_PROFILES.iter().map(|(p, _, _)| *p)).collect();
    for profile in &profiles {
        if HAND_PROFILES.iter().any(|(p, _, e)| p == profile && !on(e)) {
            continue;
        }
        if CONTROLLERS.iter().any(|(p, _, e)| p == profile && e.is_some_and(|e| !on(e))) {
            continue;
        }
        let mut list = Vec::new();
        for side in ["left", "right"] {
            for (a, rest) in &candidates {
                let p = format!("/user/hand/{side}/{rest}");
                // The menu set's select is the right trigger's.
                if Some(*a) == select && side == "left" {
                    continue;
                }
                if resolve(profile, &p).is_some() {
                    list.push(xr::ActionSuggestedBinding { action: *a, binding: path(&p) });
                }
            }
        }
        let sb = xr::InteractionProfileSuggestedBinding {
            ty: xr::InteractionProfileSuggestedBinding::TYPE,
            next: std::ptr::null(),
            interaction_profile: path(profile),
            count_suggested_bindings: list.len() as u32,
            suggested_bindings: list.as_ptr(),
        };
        check!(suggest(inst, &sb));
    }
    if let Some(g) = gaze {
        let b = [xr::ActionSuggestedBinding { action: g, binding: path("/user/eyes_ext/input/gaze_ext/pose") }];
        let sb = xr::InteractionProfileSuggestedBinding {
            ty: xr::InteractionProfileSuggestedBinding::TYPE,
            next: std::ptr::null(),
            interaction_profile: path("/interaction_profiles/ext/eye_gaze_interaction"),
            count_suggested_bindings: 1,
            suggested_bindings: b.as_ptr(),
        };
        check!(suggest(inst, &sb));
    }
    let sets: Vec<xr::ActionSet> = std::iter::once(set).chain(menu_set).collect();
    let sai = xr::SessionActionSetsAttachInfo {
        ty: xr::SessionActionSetsAttachInfo::TYPE,
        next: std::ptr::null(),
        count_action_sets: sets.len() as u32,
        action_sets: sets.as_ptr(),
    };
    check!(attach(session, &sai));

    // ------------------------------------------------ spaces
    let ref_space = |ty: xr::ReferenceSpaceType| {
        let rci = xr::ReferenceSpaceCreateInfo {
            ty: xr::ReferenceSpaceCreateInfo::TYPE,
            next: std::ptr::null(),
            reference_space_type: ty,
            pose_in_reference_space: xr::Posef::IDENTITY,
        };
        let mut s = xr::Space::NULL;
        check!(create_ref_space(session, &rci, &mut s));
        s
    };
    let stage = ref_space(xr::ReferenceSpaceType::STAGE);
    let view_space = ref_space(xr::ReferenceSpaceType::VIEW);
    let action_space = |a: xr::Action, sub: xr::Path| {
        let ci = xr::ActionSpaceCreateInfo {
            ty: xr::ActionSpaceCreateInfo::TYPE,
            next: std::ptr::null(),
            action: a,
            subaction_path: sub,
            pose_in_action_space: xr::Posef::IDENTITY,
        };
        let mut sp = xr::Space::NULL;
        check!(create_action_space(session, &ci, &mut sp));
        sp
    };
    let grip_spaces = [0, 1].map(|h| action_space(grip, hands[h]));
    let palm_spaces = palm.then(|| [0, 1].map(|h| action_space(palm_pose, hands[h])));
    let gaze_space = gaze.map(|g| action_space(g, xr::Path::NULL));
    let trackers = [xr::HandEXT::LEFT, xr::HandEXT::RIGHT].map(|hand| {
        let mut t = xr::HandTrackerEXT::NULL;
        if let Some(create) = create_hand_tracker {
            let ci = xr::HandTrackerCreateInfoEXT {
                ty: xr::HandTrackerCreateInfoEXT::TYPE,
                next: std::ptr::null(),
                hand,
                hand_joint_set: xr::HandJointSetEXT::DEFAULT,
            };
            check!(create(session, &ci, &mut t));
        }
        t
    });
    let locate = |space: xr::Space, base: xr::Space, time: xr::Time| -> Option<xr::Posef> {
        let mut loc = xr::SpaceLocation { ty: xr::SpaceLocation::TYPE, next: std::ptr::null_mut(), ..std::mem::zeroed() };
        if locate_space(space, base, time, &mut loc) != xr::Result::SUCCESS {
            return None;
        }
        let valid = xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID;
        loc.location_flags.contains(valid).then_some(loc.pose)
    };

    // ------------------------------------------------ swapchains: colour and depth per eye
    let mut n = 0u32;
    check!(enum_formats(session, 0, &mut n, std::ptr::null_mut()));
    let mut formats = vec![0i64; n as usize];
    check!(enum_formats(session, n, &mut n, formats.as_mut_ptr()));
    let colour = vk::Format::R8G8B8A8_UNORM;
    assert!(formats.contains(&(colour.as_raw() as i64)), "R8G8B8A8_UNORM is offered");
    let depth = depth && formats.contains(&(vk::Format::D32_SFLOAT.as_raw() as i64));
    let make_swapchain = |format: vk::Format, usage: xr::SwapchainUsageFlags| {
        let ci = xr::SwapchainCreateInfo {
            ty: xr::SwapchainCreateInfo::TYPE,
            next: std::ptr::null(),
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: usage | xr::SwapchainUsageFlags::TRANSFER_DST,
            format: format.as_raw() as i64,
            sample_count: 1,
            width: EYE,
            height: EYE,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        };
        let mut sc = xr::Swapchain::NULL;
        check!(create_swapchain(session, &ci, &mut sc));
        let mut n = 0u32;
        check!(enum_images(sc, 0, &mut n, std::ptr::null_mut()));
        let mut imgs =
            vec![xr::SwapchainImageVulkanKHR { ty: xr::SwapchainImageVulkanKHR::TYPE, next: std::ptr::null_mut(), image: 0 }; n as usize];
        check!(enum_images(sc, n, &mut n, imgs.as_mut_ptr() as *mut xr::SwapchainImageBaseHeader));
        (sc, imgs.iter().map(|i| vk::Image::from_raw(i.image)).collect::<Vec<_>>())
    };
    let eyes: Vec<_> = (0..2).map(|_| make_swapchain(colour, xr::SwapchainUsageFlags::COLOR_ATTACHMENT)).collect();
    let depths: Vec<_> =
        if depth { (0..2).map(|_| make_swapchain(vk::Format::D32_SFLOAT, xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT)).collect() } else { Vec::new() };

    // Host buffers the pictures are copied from (mapped for good).
    let host = |size: usize| -> (vk::Buffer, *mut u8) {
        let buf = device
            .create_buffer(&vk::BufferCreateInfo::default().size(size as u64).usage(vk::BufferUsageFlags::TRANSFER_SRC), None)
            .unwrap();
        let req = device.get_buffer_memory_requirements(buf);
        let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let ty = (0..mem_props.memory_type_count)
            .find(|&i| req.memory_type_bits & (1 << i) != 0 && mem_props.memory_types[i as usize].property_flags.contains(want))
            .unwrap();
        let mem = device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None).unwrap();
        device.bind_buffer_memory(buf, mem, 0).unwrap();
        let p = device.map_memory(mem, 0, size as u64, vk::MemoryMapFlags::empty()).unwrap();
        (buf, p as *mut u8)
    };
    let pictures: Vec<(vk::Buffer, *mut u8)> = (0..2).map(|_| host((EYE * EYE * 4) as usize)).collect();
    // Depth: the top half 1 m away, the bottom half 4 m (0.1..100 m).
    let depth_picture = depth.then(|| {
        let (buf, p) = host((EYE * EYE * 4) as usize);
        let mut bytes = Vec::with_capacity((EYE * EYE * 4) as usize);
        for y in 0..EYE {
            let z = depth_value(if y < EYE / 2 { 1.0 } else { 4.0 }, 0.0, 1.0, 0.1, 100.0);
            for _ in 0..EYE {
                bytes.extend_from_slice(&z.to_le_bytes());
            }
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        buf
    });
    let range = |aspect| vk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
    let barrier = |image, aspect, from: vk::ImageLayout, to: vk::ImageLayout| {
        let b = vk::ImageMemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)
            .old_layout(from)
            .new_layout(to)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(range(aspect));
        device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[], &[b]);
    };
    let copy = |buf, image, aspect| {
        let region = vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: 0, base_array_layer: 0, layer_count: 1 },
            image_offset: vk::Offset3D::default(),
            image_extent: vk::Extent3D { width: EYE, height: EYE, depth: 1 },
        };
        device.cmd_copy_buffer_to_image(cmd, buf, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]);
    };
    let acquire_image = |sc: xr::Swapchain| {
        let mut idx = 0u32;
        check!(acquire(sc, std::ptr::null(), &mut idx));
        let wi = xr::SwapchainImageWaitInfo { ty: xr::SwapchainImageWaitInfo::TYPE, next: std::ptr::null(), timeout: xr::Duration::INFINITE };
        check!(wait_image(sc, &wi));
        idx as usize
    };
    let sub_image = |sc: xr::Swapchain| xr::SwapchainSubImage {
        swapchain: sc,
        image_rect: xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 }, extent: xr::Extent2Di { width: EYE as i32, height: EYE as i32 } },
        image_array_index: 0,
    };

    // ------------------------------------------------ reading the actions
    let get_info = |a: xr::Action, h: usize| xr::ActionStateGetInfo {
        ty: xr::ActionStateGetInfo::TYPE,
        next: std::ptr::null(),
        action: a,
        subaction_path: hands[h],
    };
    let float = |a: xr::Action, h: usize| {
        let mut s = xr::ActionStateFloat { ty: xr::ActionStateFloat::TYPE, ..std::mem::zeroed() };
        let _ = get_float(session, &get_info(a, h), &mut s);
        if s.is_active.into() {
            s.current_state
        } else {
            0.0
        }
    };
    let boolean = |a: xr::Action, h: usize| {
        let mut s = xr::ActionStateBoolean { ty: xr::ActionStateBoolean::TYPE, ..std::mem::zeroed() };
        let _ = get_bool(session, &get_info(a, h), &mut s);
        bool::from(s.is_active) && bool::from(s.current_state)
    };
    let vec2 = |a: xr::Action, h: usize| {
        let mut s = xr::ActionStateVector2f { ty: xr::ActionStateVector2f::TYPE, ..std::mem::zeroed() };
        let _ = get_vec2(session, &get_info(a, h), &mut s);
        [s.current_state.x, s.current_state.y]
    };
    // A vibration on a hand: (amplitude, frequency, duration ns); None stops it.
    let vibrate = |h: usize, v: Option<(f32, f32, i64)>| {
        let info = xr::HapticActionInfo { ty: xr::HapticActionInfo::TYPE, next: std::ptr::null(), action: buzz, subaction_path: hands[h] };
        match v {
            Some((amplitude, frequency, duration)) => {
                let v = xr::HapticVibration {
                    ty: xr::HapticVibration::TYPE,
                    next: std::ptr::null(),
                    duration: xr::Duration::from_nanos(duration),
                    frequency,
                    amplitude,
                };
                check!(apply_haptic(session, &info, &v as *const _ as *const xr::HapticBaseHeader));
            }
            None => {
                check!(stop_haptic(session, &info));
            }
        }
    };

    // ------------------------------------------------ the frame loop
    let mut state = xr::SessionState::IDLE;
    let mut running = false;
    let mut quit = false;
    let mut exit_asked = false;
    let mut frames: u64 = 0;
    let mut profile_index = 0usize;
    let mut present = true;
    let mut presence_events = 0u32;
    let mut menu_mode = false;
    let mut last = [Hand::default(); 2];
    let mut buzzing = [false; 2];
    let mut pulses = [0u64; 2];
    let mut views = [xr::View { ty: xr::View::TYPE, next: std::ptr::null_mut(), pose: xr::Posef::IDENTITY, fov: std::mem::zeroed() }; 2];
    while !quit {
        // Events: the session's state, the profile, presence.
        loop {
            let mut buf: xr::EventDataBuffer = std::mem::zeroed();
            buf.ty = xr::EventDataBuffer::TYPE;
            if poll_event(inst, &mut buf) != xr::Result::SUCCESS {
                break;
            }
            match buf.ty {
                xr::StructureType::EVENT_DATA_SESSION_STATE_CHANGED => {
                    state = (*(&buf as *const _ as *const xr::EventDataSessionStateChanged)).state;
                    match state {
                        xr::SessionState::READY => {
                            let sbi = xr::SessionBeginInfo {
                                ty: xr::SessionBeginInfo::TYPE,
                                next: std::ptr::null(),
                                primary_view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
                            };
                            check!(begin_session(session, &sbi));
                            running = true;
                        }
                        xr::SessionState::STOPPING => {
                            check!(end_session(session));
                            running = false;
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => quit = true,
                        _ => {}
                    }
                }
                xr::StructureType::EVENT_DATA_INTERACTION_PROFILE_CHANGED => {
                    let mut ips = xr::InteractionProfileState { ty: xr::InteractionProfileState::TYPE, ..std::mem::zeroed() };
                    check!(current_profile(session, hands[0], &mut ips));
                    let name = path_name(ips.interaction_profile);
                    profile_index = profiles.iter().position(|p| *p == name).map_or(0, |i| i + 1);
                }
                xr::StructureType::EVENT_DATA_USER_PRESENCE_CHANGED_EXT => {
                    present = (*(&buf as *const _ as *const xr::EventDataUserPresenceChangedEXT)).is_user_present.into();
                    presence_events += 1;
                }
                xr::StructureType::EVENT_DATA_INSTANCE_LOSS_PENDING => quit = true,
                _ => {}
            }
        }
        if !running {
            std::thread::sleep(std::time::Duration::from_millis(2));
            continue;
        }
        if max_frames.is_some_and(|m| frames >= m) && !exit_asked {
            exit_asked = true;
            check!(request_exit(session));
        }

        let mut fs = xr::FrameState { ty: xr::FrameState::TYPE, next: std::ptr::null_mut(), ..std::mem::zeroed() };
        check!(wait_frame(session, std::ptr::null(), &mut fs));
        check!(begin_frame(session, std::ptr::null()));
        let time = fs.predicted_display_time;
        let vli = xr::ViewLocateInfo {
            ty: xr::ViewLocateInfo::TYPE,
            next: std::ptr::null(),
            view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
            display_time: time,
            space: stage,
        };
        let mut vs = xr::ViewState { ty: xr::ViewState::TYPE, next: std::ptr::null_mut(), view_state_flags: xr::ViewStateFlags::EMPTY };
        let mut vn = 0u32;
        check!(locate_views(session, &vli, &mut vs, 2, &mut vn, views.as_mut_ptr()));

        // The actions (focused only; otherwise they read inactive).
        let active: Vec<xr::ActiveActionSet> = std::iter::once(set)
            .chain(menu_set.filter(|_| menu_mode))
            .map(|s| xr::ActiveActionSet { action_set: s, subaction_path: xr::Path::NULL })
            .collect();
        let si = xr::ActionsSyncInfo {
            ty: xr::ActionsSyncInfo::TYPE,
            next: std::ptr::null(),
            count_active_action_sets: active.len() as u32,
            active_action_sets: active.as_ptr(),
        };
        let focused = sync_actions(session, &si) == xr::Result::SUCCESS;
        let mut now = [Hand::default(); 2];
        for (h, hand) in now.iter_mut().enumerate() {
            if focused {
                hand.trigger = float(trigger, h);
                hand.trigger_touch = boolean(trigger_touch, h);
                hand.squeeze = float(squeeze, h);
                hand.stick = vec2(stick, h);
                hand.stick_click = boolean(stick_click, h);
                hand.stick_touch = boolean(stick_touch, h);
                hand.lower = boolean(lower, h);
                hand.lower_touch = boolean(lower_touch, h);
                hand.upper = boolean(upper, h);
                hand.upper_touch = boolean(upper_touch, h);
                hand.menu = boolean(menu, h);
                hand.thumbrest = boolean(thumbrest, h);
                for (i, a) in dpad.iter().enumerate() {
                    hand.dpad[i] = boolean(*a, h);
                }
                hand.select = select.map_or(0.0, |s| float(s, h));
            }
            hand.grip = locate(grip_spaces[h], stage, time).map(|p| [p.position.x, p.position.y, p.position.z]);
            if let Some(palms) = &palm_spaces {
                hand.palm_mm = locate(palms[h], grip_spaces[h], time).map(|p| {
                    let v = p.position;
                    (v.x * v.x + v.y * v.y + v.z * v.z).sqrt() * 1000.0
                });
            }
            if let Some(locate_joints) = locate_joints {
                let mut joints = [xr::HandJointLocationEXT { location_flags: xr::SpaceLocationFlags::EMPTY, pose: xr::Posef::IDENTITY, radius: 0.0 }; 26];
                let mut locs = xr::HandJointLocationsEXT {
                    ty: xr::HandJointLocationsEXT::TYPE,
                    next: std::ptr::null_mut(),
                    is_active: false.into(),
                    joint_count: 26,
                    joint_locations: joints.as_mut_ptr(),
                };
                let li = xr::HandJointsLocateInfoEXT { ty: xr::HandJointsLocateInfoEXT::TYPE, next: std::ptr::null(), base_space: stage, time };
                if locate_joints(trackers[h], &li, &mut locs) == xr::Result::SUCCESS && bool::from(locs.is_active) {
                    hand.tracked = true;
                    let valid = xr::SpaceLocationFlags::POSITION_VALID;
                    hand.joints_valid = joints.iter().all(|j| j.location_flags.contains(valid));
                    let (t, i) = (joints[5].pose.position, joints[10].pose.position);
                    let d = ((t.x - i.x).powi(2) + (t.y - i.y).powi(2) + (t.z - i.z).powi(2)).sqrt();
                    hand.pinched = d < 0.025;
                }
            }
        }

        // What the input makes it do: pulses, vibrations, the menu mode.
        if focused {
            for h in 0..2 {
                let (was, is) = (last[h], now[h]);
                if was.trigger <= 0.5 && is.trigger > 0.5 {
                    vibrate(h, Some((0.8, 160.0, 100_000_000)));
                    pulses[h] += 1;
                }
                if was.squeeze <= 0.9 && is.squeeze > 0.9 {
                    vibrate(h, Some((0.3, 80.0, i64::MAX)));
                    pulses[h] += 1;
                    buzzing[h] = true;
                }
                if buzzing[h] && is.squeeze < 0.5 {
                    vibrate(h, None);
                    buzzing[h] = false;
                }
                if !was.upper && is.upper {
                    vibrate(h, Some((1.0, 0.0, -1)));
                    pulses[h] += 1;
                }
            }
            if !last[0].menu && now[0].menu {
                menu_mode = !menu_mode;
            }
            last = now;
        }
        let gaze_now = match (gaze_space, focused) {
            (Some(g), true) => locate(g, view_space, time),
            _ => None,
        };
        let recommended = {
            let mut vcv = [xr::ViewConfigurationView { ty: xr::ViewConfigurationView::TYPE, ..std::mem::zeroed() }; 2];
            let mut n = 0u32;
            check!(enum_views(inst, system, xr::ViewConfigurationType::PRIMARY_STEREO, 2, &mut n, vcv.as_mut_ptr()));
            (vcv[0].recommended_image_rect_width, vcv[0].recommended_image_rect_height)
        };
        frames += 1;

        // The pictures.
        for (e, eye_view) in views.iter().enumerate() {
            let hand = &now[e];
            let mut c = Canvas::new();
            c.cell(0, 0, [unit(hand.trigger), flag(hand.trigger_touch), 0]);
            c.cell(1, 0, [unit(hand.squeeze), 0, 0]);
            c.cell(2, 0, [axis(hand.stick[0]), axis(hand.stick[1]), flag(hand.stick_click)]);
            c.cell(3, 0, [flag(hand.lower), flag(hand.upper), flag(hand.menu)]);
            c.cell(0, 1, [flag(hand.stick_touch), flag(hand.lower_touch), flag(hand.upper_touch)]);
            c.cell(1, 1, [flag(hand.thumbrest), 0, 0]);
            c.cell(2, 1, [flag(hand.dpad[0]), flag(hand.dpad[1]), flag(hand.dpad[2])]);
            c.cell(3, 1, [flag(hand.dpad[3]), flag(hand.dpad[4]), 0]);
            let visible = matches!(state, xr::SessionState::VISIBLE | xr::SessionState::FOCUSED);
            c.cell(0, 2, [flag(state == xr::SessionState::FOCUSED), flag(visible), (frames % 250) as u8]);
            let period_ms = fs.predicted_display_period.as_nanos() as f32 / 1e6;
            let dim = |v: u32| (v / 16).min(250) as u8;
            c.cell(1, 2, [((period_ms * 10.0).round() as u32).min(250) as u8, dim(recommended.0), dim(recommended.1)]);
            c.cell(2, 2, [flag(hand.tracked), flag(hand.pinched), flag(hand.joints_valid)]);
            c.cell(3, 2, [(profile_index * 20).min(250) as u8, 0, 0]);
            let (gy, gp) = gaze_now
                .map(|p| {
                    let q = Quat { x: p.orientation.x, y: p.orientation.y, z: p.orientation.z, w: p.orientation.w };
                    let f = q.rotate(Vec3::new(0.0, 0.0, -1.0));
                    ((-f.x).atan2(-f.z), f.y.asin())
                })
                .unwrap_or((0.0, 0.0));
            c.cell(0, 3, [flag(gaze_now.is_some()), axis(gy), axis(gp)]);
            c.cell(1, 3, [flag(hand.palm_mm.is_some()), hand.palm_mm.map_or(0, |mm| ((mm * 5.0).round() as u32).min(250) as u8), 0]);
            c.cell(2, 3, [flag(present), (presence_events * 50).min(250) as u8, 0]);
            c.cell(3, 3, [flag(menu_mode), unit(now[1].select), ((pulses[e] % 10) * 25) as u8]);
            // The grip markers, where each grip projects in this eye.
            let p = eye_view.pose;
            let eye = Pose::new(
                Quat { x: p.orientation.x, y: p.orientation.y, z: p.orientation.z, w: p.orientation.w },
                Vec3::new(p.position.x, p.position.y, p.position.z),
            )
            .inverse();
            for (h, marker) in MARKERS.iter().enumerate() {
                let Some(g) = now[h].grip else { continue };
                let q = eye.transform_point(Vec3::new(g[0], g[1], g[2]));
                if q.z >= -0.01 {
                    continue;
                }
                let (tx, ty) = (q.x / -q.z, q.y / -q.z);
                let f = eye_view.fov;
                let (l, r, u, d) = (f.angle_left.tan(), f.angle_right.tan(), f.angle_up.tan(), f.angle_down.tan());
                let x = (tx - l) / (r - l) * EYE as f32;
                let y = (u - ty) / (u - d) * EYE as f32;
                c.fill(x.round() as i32 - 6, y.round() as i32 - 6, 12, 12, *marker);
            }
            std::ptr::copy_nonoverlapping(c.0.as_ptr(), pictures[e].1, c.0.len());
        }
        let eye_idx: Vec<usize> = eyes.iter().map(|(sc, _)| acquire_image(*sc)).collect();
        let depth_idx: Vec<usize> = depths.iter().map(|(sc, _)| acquire_image(*sc)).collect();
        device.reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty()).unwrap();
        device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()).unwrap();
        let (attach_layout, dst) = (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
        for e in 0..2 {
            let img = eyes[e].1[eye_idx[e]];
            barrier(img, vk::ImageAspectFlags::COLOR, attach_layout, dst);
            copy(pictures[e].0, img, vk::ImageAspectFlags::COLOR);
            barrier(img, vk::ImageAspectFlags::COLOR, dst, attach_layout);
        }
        if let Some(buf) = depth_picture {
            let ds = vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
            for e in 0..2 {
                let img = depths[e].1[depth_idx[e]];
                barrier(img, vk::ImageAspectFlags::DEPTH, ds, dst);
                copy(buf, img, vk::ImageAspectFlags::DEPTH);
                barrier(img, vk::ImageAspectFlags::DEPTH, dst, ds);
            }
        }
        device.end_command_buffer(cmd).unwrap();
        let cmds = [cmd];
        device.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&cmds)], fence).unwrap();
        device.wait_for_fences(&[fence], true, u64::MAX).unwrap();
        device.reset_fences(&[fence]).unwrap();
        for (sc, _) in eyes.iter().chain(depths.iter()) {
            check!(release(*sc, std::ptr::null()));
        }
        let depth_infos: Vec<xr::CompositionLayerDepthInfoKHR> = depths
            .iter()
            .map(|(sc, _)| xr::CompositionLayerDepthInfoKHR {
                ty: xr::CompositionLayerDepthInfoKHR::TYPE,
                next: std::ptr::null(),
                sub_image: sub_image(*sc),
                min_depth: 0.0,
                max_depth: 1.0,
                near_z: 0.1,
                far_z: 100.0,
            })
            .collect();
        let proj_views: Vec<xr::CompositionLayerProjectionView> = (0..2)
            .map(|e| xr::CompositionLayerProjectionView {
                ty: xr::CompositionLayerProjectionView::TYPE,
                next: depth_infos.get(e).map_or(std::ptr::null(), |d| d as *const _ as *const c_void),
                pose: views[e].pose,
                fov: views[e].fov,
                sub_image: sub_image(eyes[e].0),
            })
            .collect();
        let proj = xr::CompositionLayerProjection {
            ty: xr::CompositionLayerProjection::TYPE,
            next: std::ptr::null(),
            layer_flags: xr::CompositionLayerFlags::EMPTY,
            space: stage,
            view_count: 2,
            views: proj_views.as_ptr(),
        };
        let layers = [&proj as *const _ as *const xr::CompositionLayerBaseHeader];
        let fei = xr::FrameEndInfo {
            ty: xr::FrameEndInfo::TYPE,
            next: std::ptr::null(),
            display_time: time,
            environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE,
            layer_count: if fs.should_render.into() && frames < no_layer { 1 } else { 0 },
            layers: layers.as_ptr(),
        };
        check!(end_frame(session, &fei));
    }
    device.device_wait_idle().unwrap();
    check!(destroy_session(session));
    check!(destroy_instance(inst));
    println!("probe_client: {frames} frames");
    0
}
