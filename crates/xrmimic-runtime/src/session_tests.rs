//! The session's life, frames and spaces through the entry points an app
//! calls, with no GPU: the graphics binding is a Vulkan whose every function
//! does nothing.

use crate::control::call;
use ash::vk;
use openxr_sys as xr;
use serde_json::{json, Value};
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Mutex, MutexGuard};
use xr::Handle as _;
use xr::SessionState as S;

/// One test at a time: they share the runtime and the control API's newest
/// session.
static ONE: Mutex<()> = Mutex::new(());

pub fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn nothing() -> i32 {
    0
}

unsafe extern "system" fn device_proc(_: vk::Device, _: *const c_char) -> vk::PFN_vkVoidFunction {
    Some(std::mem::transmute::<unsafe extern "system" fn() -> i32, unsafe extern "system" fn()>(nothing))
}

unsafe extern "system" fn instance_proc(_: vk::Instance, name: *const c_char) -> vk::PFN_vkVoidFunction {
    if CStr::from_ptr(name) == c"vkGetDeviceProcAddr" {
        return Some(std::mem::transmute::<vk::PFN_vkGetDeviceProcAddr, unsafe extern "system" fn()>(device_proc));
    }
    device_proc(vk::Device::null(), name)
}

struct App {
    instance: xr::Instance,
    session: xr::Session,
    _one: MutexGuard<'static, ()>,
}

/// What the loader hands an app for `name`.
fn function(instance: xr::Instance, name: &str) -> Option<xr::pfn::VoidFunction> {
    let mut f = None;
    let name = CString::new(name).unwrap();
    unsafe {
        let _ = crate::exports::get_instance_proc_addr(instance, name.as_ptr(), &mut f);
    }
    f
}

fn instance(version: xr::Version, extensions: &[&str]) -> xr::Instance {
    std::env::set_var("XRMIMIC_HIDDEN", "1");
    let names: Vec<CString> = extensions.iter().map(|e| CString::new(*e).unwrap()).collect();
    let names: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
    unsafe {
        let mut info: xr::InstanceCreateInfo = std::mem::zeroed();
        info.ty = xr::InstanceCreateInfo::TYPE;
        info.application_info.api_version = version;
        info.enabled_extension_count = names.len() as u32;
        info.enabled_extension_names = names.as_ptr();
        let mut out = xr::Instance::NULL;
        assert_eq!(crate::api::create_instance(&info, &mut out), xr::Result::SUCCESS);
        // xrCreateSession wants this asked first.
        let f = function(out, "xrGetVulkanGraphicsRequirements2KHR").unwrap();
        let f = std::mem::transmute::<xr::pfn::VoidFunction, xr::pfn::GetVulkanGraphicsRequirements2KHR>(f);
        let mut req: xr::GraphicsRequirementsVulkanKHR = std::mem::zeroed();
        req.ty = xr::GraphicsRequirementsVulkanKHR::TYPE;
        assert_eq!(f(out, xr::SystemId::from_raw(crate::api::SYSTEM_ID), &mut req), xr::Result::SUCCESS);
        out
    }
}

impl App {
    fn new() -> App {
        App::with(xr::Version::new(1, 0, 0), &["XR_KHR_vulkan_enable2"])
    }

    fn with(version: xr::Version, extensions: &[&str]) -> App {
        let one = one();
        crate::headset::forget_user();
        let mut app = App { instance: instance(version, extensions), session: xr::Session::NULL, _one: one };
        app.create_session();
        app
    }

    fn create_session(&mut self) {
        let _gipa = crate::vk::test_gipa(instance_proc);
        unsafe {
            let binding = xr::GraphicsBindingVulkanKHR {
                ty: xr::GraphicsBindingVulkanKHR::TYPE,
                next: std::ptr::null(),
                instance: std::ptr::null(),
                physical_device: std::ptr::null(),
                device: std::ptr::null(),
                queue_family_index: 0,
                queue_index: 0,
            };
            let info = xr::SessionCreateInfo {
                ty: xr::SessionCreateInfo::TYPE,
                next: &binding as *const _ as *const c_void,
                create_flags: xr::SessionCreateFlags::EMPTY,
                system_id: xr::SystemId::from_raw(crate::api::SYSTEM_ID),
            };
            assert_eq!(crate::api::create_session(self.instance, &info, &mut self.session), xr::Result::SUCCESS);
        }
    }

    /// Every event waiting: the session states and the reference space changes.
    fn events(&self) -> (Vec<S>, Vec<xr::EventDataReferenceSpaceChangePending>) {
        let (mut states, mut spaces) = (Vec::new(), Vec::new());
        unsafe {
            loop {
                let mut buf: xr::EventDataBuffer = std::mem::zeroed();
                if crate::api::poll_event(self.instance, &mut buf) != xr::Result::SUCCESS {
                    return (states, spaces);
                }
                match buf.ty {
                    xr::StructureType::EVENT_DATA_SESSION_STATE_CHANGED => {
                        states.push((*(&buf as *const _ as *const xr::EventDataSessionStateChanged)).state)
                    }
                    xr::StructureType::EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING => {
                        spaces.push(std::ptr::read(&buf as *const _ as *const xr::EventDataReferenceSpaceChangePending))
                    }
                    _ => {}
                }
            }
        }
    }

    fn states(&self) -> Vec<S> {
        self.events().0
    }

    fn begin(&self) {
        let info = xr::SessionBeginInfo {
            ty: xr::SessionBeginInfo::TYPE,
            next: std::ptr::null(),
            primary_view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
        };
        assert_eq!(unsafe { crate::api::begin_session(self.session, &info) }, xr::Result::SUCCESS);
    }

    fn wait(&self) -> xr::FrameState {
        unsafe {
            let mut fs: xr::FrameState = std::mem::zeroed();
            assert_eq!(crate::api::wait_frame(self.session, std::ptr::null(), &mut fs), xr::Result::SUCCESS);
            fs
        }
    }

    fn begin_frame(&self) -> xr::Result {
        unsafe { crate::api::begin_frame(self.session, std::ptr::null()) }
    }

    fn end_frame(&self, time: xr::Time) {
        let info = xr::FrameEndInfo {
            ty: xr::FrameEndInfo::TYPE,
            next: std::ptr::null(),
            display_time: time,
            environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE,
            layer_count: 0,
            layers: std::ptr::null(),
        };
        assert_eq!(unsafe { crate::api::end_frame(self.session, &info) }, xr::Result::SUCCESS);
    }

    fn frame(&self) -> xr::FrameState {
        let fs = self.wait();
        assert_eq!(self.begin_frame(), xr::Result::SUCCESS);
        self.end_frame(fs.predicted_display_time);
        fs
    }

    /// Begun, with its first frames shown: FOCUSED.
    fn run(&self) {
        self.begin();
        self.frame();
        self.frame();
        self.states();
    }

    fn space(&self, ty: xr::ReferenceSpaceType) -> Result<xr::Space, xr::Result> {
        let info = xr::ReferenceSpaceCreateInfo {
            ty: xr::ReferenceSpaceCreateInfo::TYPE,
            next: std::ptr::null(),
            reference_space_type: ty,
            pose_in_reference_space: xr::Posef::IDENTITY,
        };
        let mut out = xr::Space::NULL;
        match unsafe { crate::api::create_reference_space(self.session, &info, &mut out) } {
            xr::Result::SUCCESS => Ok(out),
            e => Err(e),
        }
    }

    /// Where `space` is in `base`, and how fast it moves there.
    fn locate(&self, space: xr::Space, base: xr::Space, time: xr::Time) -> Result<(xr::SpaceLocation, xr::SpaceVelocity), xr::Result> {
        unsafe {
            let mut v: xr::SpaceVelocity = std::mem::zeroed();
            v.ty = xr::SpaceVelocity::TYPE;
            let mut l: xr::SpaceLocation = std::mem::zeroed();
            l.ty = xr::SpaceLocation::TYPE;
            l.next = &mut v as *mut _ as *mut c_void;
            match crate::api::locate_space(space, base, time, &mut l) {
                xr::Result::SUCCESS => Ok((l, v)),
                e => Err(e),
            }
        }
    }

    fn destroy_session(&mut self) {
        assert_eq!(unsafe { crate::api::destroy_session(self.session) }, xr::Result::SUCCESS);
        self.session = xr::Session::NULL;
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            if self.session != xr::Session::NULL {
                let _ = crate::api::destroy_session(self.session);
            }
            let _ = crate::api::destroy_instance(self.instance);
        }
    }
}

fn api(op: &str, body: Value) -> Value {
    call(op, &body).unwrap_or_else(|e| panic!("{op}: {}", e.message()))
}

#[test]
fn focus_comes_after_the_first_frame() {
    let app = App::new();
    assert_eq!(app.states(), [S::IDLE, S::READY]);
    app.begin();
    assert_eq!(app.states(), [], "no frame yet");
    let fs = app.wait();
    assert_eq!(fs.should_render, xr::FALSE);
    app.begin_frame();
    app.end_frame(fs.predicted_display_time);
    assert_eq!(app.states(), [S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
    assert_eq!(app.frame().should_render, xr::TRUE);
}

#[test]
fn an_exit_steps_down_through_every_state() {
    let app = App::new();
    app.run();
    unsafe {
        assert_eq!(crate::api::request_exit_session(app.session), xr::Result::SUCCESS);
        assert_eq!(app.states(), [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING]);
        assert_eq!(crate::api::end_session(app.session), xr::Result::SUCCESS);
        assert_eq!(app.states(), [S::IDLE, S::EXITING]);
    }
}

#[test]
fn a_frame_needs_its_wait() {
    let app = App::new();
    app.run();
    let fs = app.wait();
    assert_eq!(app.begin_frame(), xr::Result::SUCCESS);
    app.end_frame(fs.predicted_display_time);
    assert_eq!(app.begin_frame(), xr::Result::ERROR_CALL_ORDER_INVALID);
}

#[test]
fn a_held_script_lets_one_frame_through_to_focus() {
    let app = App::new();
    app.begin();
    api("clock", json!({ "paused": true }));
    let script = r#"require(wait_state("FOCUSED", 5000), "focused"); frames(3);"#;
    let script = std::thread::spawn(move || api("script", json!({ "source": script })));
    while !script.is_finished() {
        app.frame();
    }
    let report = script.join().unwrap();
    assert_eq!((&report["passed"], &report["frames"]), (&json!(true), &json!(4)), "{report}");
}

#[test]
fn standby_stops_the_session_and_readies_it_again() {
    let app = App::new();
    app.run();
    api("session", json!({ "limit": "SYNCHRONIZED" }));
    assert_eq!(app.states(), [S::VISIBLE, S::SYNCHRONIZED]);
    assert_eq!(app.frame().should_render, xr::FALSE);
    api("session", json!({ "limit": "IDLE" }));
    assert_eq!(app.states(), [S::STOPPING]);
    assert_eq!(unsafe { crate::api::end_session(app.session) }, xr::Result::SUCCESS);
    assert_eq!(app.states(), [S::IDLE], "not READY while in standby");
    api("session", json!({ "limit": "FOCUSED" }));
    assert_eq!(app.states(), [S::READY]);
    app.begin();
    app.frame();
    assert_eq!(app.states(), [S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
    api("session", json!({ "limit": "LOSS_PENDING" }));
    assert_eq!(app.states(), [S::LOSS_PENDING]);
}

#[test]
fn closing_the_headset_in_standby_ends_the_session() {
    let app = App::new();
    app.run();
    api("session", json!({ "limit": "IDLE" }));
    app.states();
    assert_eq!(unsafe { crate::api::end_session(app.session) }, xr::Result::SUCCESS);
    app.states();
    api("close", json!({}));
    assert_eq!(app.states(), [S::EXITING]);
}

#[test]
fn a_pose_actions_space_needs_focus() {
    use crate::input;
    let app = App::new();
    app.run();
    let path = |s: &str| {
        let (s, mut out) = (CString::new(s).unwrap(), xr::Path::NULL);
        assert_eq!(unsafe { input::string_to_path(app.instance, s.as_ptr(), &mut out) }, xr::Result::SUCCESS);
        out
    };
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    unsafe {
        let mut info: xr::ActionSetCreateInfo = std::mem::zeroed();
        info.ty = xr::ActionSetCreateInfo::TYPE;
        crate::api::write_str(&mut info.action_set_name, "set");
        crate::api::write_str(&mut info.localized_action_set_name, "Set");
        let mut set = xr::ActionSet::NULL;
        ok(input::create_action_set(app.instance, &info, &mut set));
        let mut info: xr::ActionCreateInfo = std::mem::zeroed();
        info.ty = xr::ActionCreateInfo::TYPE;
        crate::api::write_str(&mut info.action_name, "grip");
        crate::api::write_str(&mut info.localized_action_name, "Grip");
        info.action_type = xr::ActionType::POSE_INPUT;
        let mut action = xr::Action::NULL;
        ok(input::create_action(set, &info, &mut action));
        let binding = xr::ActionSuggestedBinding { action, binding: path("/user/hand/left/input/grip/pose") };
        ok(input::suggest_bindings(
            app.instance,
            &xr::InteractionProfileSuggestedBinding {
                ty: xr::InteractionProfileSuggestedBinding::TYPE,
                next: std::ptr::null(),
                interaction_profile: path("/interaction_profiles/khr/simple_controller"),
                count_suggested_bindings: 1,
                suggested_bindings: &binding,
            },
        ));
        ok(input::attach_action_sets(
            app.session,
            &xr::SessionActionSetsAttachInfo {
                ty: xr::SessionActionSetsAttachInfo::TYPE,
                next: std::ptr::null(),
                count_action_sets: 1,
                action_sets: &set,
            },
        ));
        let active = xr::ActiveActionSet { action_set: set, subaction_path: xr::Path::NULL };
        ok(input::sync_actions(
            app.session,
            &xr::ActionsSyncInfo {
                ty: xr::ActionsSyncInfo::TYPE,
                next: std::ptr::null(),
                count_active_action_sets: 1,
                active_action_sets: &active,
            },
        ));
        let info = xr::ActionSpaceCreateInfo {
            ty: xr::ActionSpaceCreateInfo::TYPE,
            next: std::ptr::null(),
            action,
            subaction_path: xr::Path::NULL,
            pose_in_action_space: xr::Posef::IDENTITY,
        };
        let mut grip = xr::Space::NULL;
        ok(input::create_action_space(app.session, &info, &mut grip));
        let stage = app.space(xr::ReferenceSpaceType::STAGE).unwrap();
        let tracked = || {
            let time = app.frame().predicted_display_time;
            app.locate(grip, stage, time).unwrap().0.location_flags != xr::SpaceLocationFlags::EMPTY
        };
        assert!(tracked());
        api("presence", json!({ "present": false }));
        assert_eq!(app.states(), [S::VISIBLE]);
        assert!(!tracked(), "the space of a pose action without focus");
    }
}

#[test]
fn the_next_wait_waits_for_the_frame_to_begin() {
    let app = App::new();
    app.run();
    let fs = app.wait();
    std::thread::scope(|t| {
        let next = t.spawn(|| app.wait().should_render);
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(!next.is_finished());
        app.begin_frame();
        app.end_frame(fs.predicted_display_time);
        next.join().unwrap();
    });
}

#[test]
fn one_panic_is_logged_and_does_not_fail_every_later_call() {
    let app = App::new();
    app.run();
    let control = crate::control::current_control().unwrap();
    std::thread::spawn(move || {
        control.scene(&mut |_| panic!("while it holds the scene's keys"));
    })
    .join()
    .unwrap_err();
    api("keys", json!({ "press": "p" }));
    let log = std::fs::read_to_string(crate::log::path()).unwrap();
    assert!(log.contains("PANIC") && log.contains("while it holds the scene's keys"));
}

#[test]
fn a_frame_is_located_at_its_own_time() {
    let app = App::new();
    app.run();
    let (view, stage) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::STAGE).unwrap());
    let fs = app.wait();
    let before = app.locate(view, stage, fs.predicted_display_time).unwrap().0.pose.position.x;
    api("head", json!({ "position": [1.0, 1.6, 0.0] }));
    let after = app.locate(view, stage, fs.predicted_display_time).unwrap().0.pose.position.x;
    assert_eq!(before, after, "the head moved in the middle of the frame");
    assert_eq!(app.locate(view, stage, xr::Time::from_nanos(0)).err(), Some(xr::Result::ERROR_TIME_INVALID));
    // The eyes too.
    let eye_x = |time| unsafe {
        let mut info: xr::ViewLocateInfo = std::mem::zeroed();
        info.ty = xr::ViewLocateInfo::TYPE;
        info.view_configuration_type = xr::ViewConfigurationType::PRIMARY_STEREO;
        (info.display_time, info.space) = (time, stage);
        let (mut state, mut views): (xr::ViewState, [xr::View; 2]) = std::mem::zeroed();
        match crate::api::locate_views(app.session, &info, &mut state, 2, &mut 0, views.as_mut_ptr()) {
            xr::Result::SUCCESS => Ok((views[0].pose.position.x + views[1].pose.position.x) / 2.0),
            e => Err(e),
        }
    };
    assert!((eye_x(fs.predicted_display_time).unwrap() - before).abs() < 1e-5);
    assert_eq!(eye_x(xr::Time::from_nanos(0)), Err(xr::Result::ERROR_TIME_INVALID));
}

#[test]
fn a_recenter_is_announced_and_moves_the_space_with_the_next_frame() {
    let app = App::with(xr::Version::new(1, 0, 0), &["XR_KHR_vulkan_enable2", "XR_EXT_local_floor"]);
    app.run();
    let (view, local) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::LOCAL).unwrap());
    api("head", json!({ "position": [1.0, 1.6, 0.0], "yaw": 0.5 }));
    // Stepped: display times exactly one period apart, however slow this machine is.
    crate::control::current_control().unwrap().set_stepped(true);
    let fs = app.frame();
    api("recenter", json!({}));
    let changes = app.events().1;
    let types: Vec<_> = changes.iter().map(|e| e.reference_space_type).collect();
    assert_eq!(types, [xr::ReferenceSpaceType::LOCAL, xr::ReferenceSpaceType::LOCAL_FLOOR]);
    assert_eq!(changes[0].pose_in_previous_space.position.x, 1.0);
    let x = |time| app.locate(view, local, time).unwrap().0.pose.position.x;
    assert_eq!(x(fs.predicted_display_time), 1.0, "the frame before");
    let next = app.frame().predicted_display_time;
    assert_eq!(changes[0].change_time, next, "announced for the frame that shows it");
    assert!(x(next).abs() < 1e-5);
    api("recenter", json!({ "stage": true }));
    let types: Vec<_> = app.events().1.iter().map(|e| e.reference_space_type).collect();
    assert!(types.contains(&xr::ReferenceSpaceType::STAGE), "{types:?}");
}

/// Where the head is in LOCAL at `time`.
fn head_x(app: &App, view: xr::Space, local: xr::Space, time: xr::Time) -> f32 {
    app.locate(view, local, time).unwrap().0.pose.position.x
}

#[test]
fn a_recenter_while_the_app_waits_shows_a_frame_after_its_event() {
    let app = App::new();
    app.run();
    let (view, local) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::LOCAL).unwrap());
    api("head", json!({ "position": [1.0, 1.6, 0.0] }));
    let period = app.frame().predicted_display_period.as_nanos();
    app.states();
    api("clock", json!({ "paused": true }));
    let gate = crate::state::rt().sessions[&app.session.into_raw()].headset.frame_gate();
    // Two in a row: each frame shows what was announced before it.
    let mut shows = 1.0;
    for x in [3.0, 6.0] {
        let time = std::thread::scope(|t| {
            let frame = t.spawn(|| app.frame().predicted_display_time);
            while !gate.waiting() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            api("head", json!({ "position": [x, 1.6, 0.0] }));
            api("recenter", json!({}));
            api("clock", json!({ "step": 1 }));
            frame.join().unwrap()
        });
        assert_eq!(head_x(&app, view, local, time), shows, "moved before its event");
        let change = app.events().1[0].change_time.as_nanos();
        assert_eq!(change, time.as_nanos() + period);
        shows = 0.0;
    }
    api("clock", json!({ "paused": false }));
    assert_eq!(head_x(&app, view, local, app.frame().predicted_display_time), 0.0);
}

#[test]
fn a_recenter_polled_during_a_wait_moves_the_space_when_it_says() {
    let app = App::new();
    app.run();
    let (view, local) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::LOCAL).unwrap());
    for i in 1..=10 {
        api("head", json!({ "position": [i as f32, 1.6, 0.0] }));
        app.frame();
        app.states();
        let before = head_x(&app, view, local, xr::Time::from_nanos(i64::MAX));
        std::thread::scope(|t| {
            let wait = t.spawn(|| app.wait().predicted_display_time);
            while crate::state::rt().sessions[&app.session.into_raw()].waits.is_empty() {
                std::thread::yield_now();
            }
            // Asleep until the frame's time, or just back from it.
            api("recenter", json!({}));
            let change = app.events().1[0].change_time;
            let time = wait.join().unwrap();
            let shown = head_x(&app, view, local, time);
            let want = if change.as_nanos() <= time.as_nanos() { 0.0 } else { before };
            assert_eq!(shown, want, "round {i}");
            app.begin_frame();
            app.end_frame(time);
        });
        assert_eq!(head_x(&app, view, local, app.frame().predicted_display_time), 0.0);
    }
}

#[test]
fn velocity_is_the_motion_between_frames() {
    let app = App::new();
    app.run();
    let (view, stage) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::STAGE).unwrap());
    let a = app.frame().predicted_display_time;
    api("head", json!({ "position": [0.1, 1.6, 0.0] }));
    let b = app.frame().predicted_display_time;
    let v = app.locate(view, stage, b).unwrap().1;
    let want = 0.1 / ((b.as_nanos() - a.as_nanos()) as f32 / 1e9);
    assert_eq!(v.velocity_flags, xr::SpaceVelocityFlags::LINEAR_VALID | xr::SpaceVelocityFlags::ANGULAR_VALID);
    assert!((v.linear_velocity.x - want).abs() < want * 1e-3, "{} {want}", v.linear_velocity.x);
}

#[test]
fn spaces_are_located_together_with_their_velocities() {
    let app = App::with(xr::Version::new(1, 1, 0), &["XR_KHR_vulkan_enable2"]);
    app.run();
    let (view, stage) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::STAGE).unwrap());
    app.frame();
    api("head", json!({ "position": [0.1, 1.6, 0.0] }));
    let time = app.frame().predicted_display_time;
    let spaces = [view, stage];
    let locate = |time, spaces: &[xr::Space], velocities: u32| unsafe {
        let (mut l, mut v): ([xr::SpaceLocationData; 2], [xr::SpaceVelocityData; 2]) = std::mem::zeroed();
        let mut info: xr::SpacesLocateInfo = std::mem::zeroed();
        info.ty = xr::SpacesLocateInfo::TYPE;
        (info.base_space, info.time, info.space_count, info.spaces) = (stage, time, spaces.len() as u32, spaces.as_ptr());
        let mut vs: xr::SpaceVelocities = std::mem::zeroed();
        (vs.ty, vs.velocity_count, vs.velocities) = (xr::SpaceVelocities::TYPE, velocities, v.as_mut_ptr());
        let mut out: xr::SpaceLocations = std::mem::zeroed();
        (out.ty, out.location_count, out.locations) = (xr::SpaceLocations::TYPE, spaces.len() as u32, l.as_mut_ptr());
        out.next = &mut vs as *mut _ as *mut c_void;
        (crate::api::locate_spaces(app.session, &info, &mut out), l, v)
    };
    let (r, l, v) = locate(time, &spaces, 2);
    assert_eq!(r, xr::Result::SUCCESS);
    let one = app.locate(view, stage, time).unwrap();
    assert_eq!((l[0].pose.position.x, v[0].linear_velocity.x), (one.0.pose.position.x, one.1.linear_velocity.x));
    assert!(v[0].linear_velocity.x > 0.0 && v[1].linear_velocity.x == 0.0);
    assert_eq!(locate(time, &spaces, 1).0, xr::Result::ERROR_VALIDATION_FAILURE, "fewer velocities than spaces");
    assert_eq!(locate(time, &[], 0).0, xr::Result::ERROR_VALIDATION_FAILURE, "no space");
    assert_eq!(locate(time, &[view, xr::Space::NULL], 2).0, xr::Result::ERROR_HANDLE_INVALID);
    assert_eq!(locate(xr::Time::from_nanos(0), &spaces, 2).0, xr::Result::ERROR_TIME_INVALID);
}

#[test]
fn an_openxr_1_1_app_has_local_floor() {
    let app = App::with(xr::Version::new(1, 1, 0), &["XR_KHR_vulkan_enable2"]);
    assert!(app.space(xr::ReferenceSpaceType::LOCAL_FLOOR).is_ok());
}

#[test]
fn an_app_gets_only_the_functions_it_enabled() {
    let mut app = App::with(xr::Version::new(1, 1, 0), &["XR_KHR_vulkan_enable2"]);
    assert!(function(app.instance, "xrLocateSpaces").is_some());
    assert!(function(app.instance, "xrGetVisibilityMaskKHR").is_none(), "its extension is not enabled");
    assert!(function(xr::Instance::NULL, "xrCreateInstance").is_some());
    assert!(function(xr::Instance::NULL, "xrGetSystem").is_none());
    app.destroy_session();
    assert_eq!(unsafe { crate::api::destroy_instance(app.instance) }, xr::Result::SUCCESS);
    assert!(function(app.instance, "xrGetSystem").is_none(), "of a destroyed instance");
    drop(app);
    let app = App::new();
    assert!(function(app.instance, "xrLocateSpaces").is_none(), "core since OpenXR 1.1");
}

#[test]
fn null_pointers_are_refused() {
    let app = App::new();
    app.run();
    let bad = xr::Result::ERROR_VALIDATION_FAILURE;
    unsafe {
        assert_eq!(crate::api::wait_frame(app.session, std::ptr::null(), std::ptr::null_mut()), bad);
        assert_eq!(crate::api::poll_event(app.instance, std::ptr::null_mut()), bad);
        assert_eq!(crate::api::end_frame(app.session, std::ptr::null()), bad);
        let mut n = 0;
        assert_eq!(crate::api::enumerate_reference_spaces(app.session, 8, &mut n, std::ptr::null_mut()), bad);
    }
    app.frame(); // a refused wait took no frame
}

/// A count and no array: also through the trace, which is on by default and
/// writes the arguments down before the entry point looks at them.
#[test]
fn null_arrays_are_refused() {
    use crate::input;
    /// `$ty` with a null for every pointer in it, but for the fields given.
    macro_rules! info {
        ($ty:ident { $($field:ident: $value:expr),* }) => {{
            let mut info: xr::$ty = std::mem::zeroed();
            info.ty = xr::$ty::TYPE;
            $(info.$field = $value;)*
            info
        }};
    }
    let app = App::with(xr::Version::new(1, 1, 0), &["XR_KHR_vulkan_enable2"]);
    app.run();
    let bad = xr::Result::ERROR_VALIDATION_FAILURE;
    unsafe {
        let mut set = xr::ActionSet::NULL;
        let set_info = info!(ActionSetCreateInfo {});
        assert_eq!(input::create_action_set(app.instance, &set_info, &mut set), xr::Result::SUCCESS);
        let info = info!(ActionCreateInfo { count_subaction_paths: 1 });
        let mut action = xr::Action::NULL;
        assert_eq!(input::create_action(set, &info, &mut action), bad);
        let info = info!(InteractionProfileSuggestedBinding { count_suggested_bindings: 1 });
        assert_eq!(input::suggest_bindings(app.instance, &info), bad);
        let mut info = info!(SessionActionSetsAttachInfo { count_action_sets: 1 });
        assert_eq!(input::attach_action_sets(app.session, &info), bad);
        info.action_sets = &set;
        assert_eq!(input::attach_action_sets(app.session, &info), xr::Result::SUCCESS);
        let info = info!(ActionsSyncInfo { count_active_action_sets: 1 });
        assert_eq!(input::sync_actions(app.session, &info), bad);
        let info = info!(SpacesLocateInfo { space_count: 1 });
        let mut out = info!(SpaceLocations { location_count: 1 });
        assert_eq!(crate::api::locate_spaces(app.session, &info, &mut out), bad);

        let time = app.wait().predicted_display_time;
        assert_eq!(app.begin_frame(), xr::Result::SUCCESS);
        let mut frame =
            info!(FrameEndInfo { display_time: time, environment_blend_mode: xr::EnvironmentBlendMode::OPAQUE, layer_count: 1 });
        assert_eq!(crate::api::end_frame(app.session, &frame), bad);
        let layer = info!(CompositionLayerProjection { view_count: 2 });
        let layer = &layer as *const _ as *const xr::CompositionLayerBaseHeader;
        frame.layers = &layer;
        assert_eq!(crate::api::end_frame(app.session, &frame), bad);
        app.end_frame(time);
    }
}

#[test]
fn a_restart_keeps_the_user_and_the_last_sessions_states() {
    let mut app = App::new();
    app.run();
    api("presence", json!({ "present": false }));
    api("clock", json!({ "paused": true }));
    api("keys", json!({ "down": "w" }));
    app.destroy_session();
    let state = api("state", json!({}));
    assert!(state["session"].is_null());
    assert_eq!(state["last_session"]["states"][0], "IDLE", "{}", state["last_session"]);
    api("controller/left", json!({ "put": { "position": [0.2, 1.0, -0.4] } }));
    api("session", json!({ "limit": "LOSS_PENDING" }));
    api("active_hand", json!({ "hand": "left" }));
    api("clock", json!({ "paused": false }));
    api("clock", json!({ "paused": true }));
    assert_eq!(call("clock", &json!({ "step": 1 })).unwrap_err().status, 409, "no frames to let through");
    app.create_session();
    let s = &api("state", json!({}))["session"];
    assert_eq!((&s["presence"], &s["clock"]["paused"]), (&json!(false), &json!(true)));
    assert_eq!(s["user"]["controllers"][0]["put_down"], true, "changed between the sessions");
    assert_eq!(s["user"]["active_hand"], "left");
    assert_eq!(s["limit"], "FOCUSED", "a loss ends one session only");
    assert_eq!(api("keys", json!({}))["held"], json!(["w"]));
}

#[test]
fn a_wait_sees_a_state_the_session_only_went_through() {
    let mut app = App::new();
    app.run();
    let wait = std::thread::spawn(|| call("wait", &json!({ "state": "STOPPING", "timeout_ms": 5000 })).is_ok());
    std::thread::sleep(std::time::Duration::from_millis(50));
    unsafe {
        assert_eq!(crate::api::request_exit_session(app.session), xr::Result::SUCCESS);
        assert_eq!(crate::api::end_session(app.session), xr::Result::SUCCESS);
    }
    app.destroy_session();
    assert!(wait.join().unwrap());
    assert!(call("wait", &json!({ "state": "EXITING", "timeout_ms": 0 })).is_ok(), "how the last one ended");
    assert!(call("wait", &json!({ "state": "FOCUSED", "timeout_ms": 0 })).is_err());
}

#[test]
fn destroying_the_instance_ends_its_session() {
    let mut app = App::new();
    app.run();
    unsafe {
        assert_eq!(crate::api::destroy_instance(app.instance), xr::Result::SUCCESS);
        assert_eq!(crate::api::destroy_session(app.session), xr::Result::ERROR_HANDLE_INVALID);
    }
    app.session = xr::Session::NULL;
    assert!(api("state", json!({}))["session"].is_null());
}
