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
use xrmimic_core::sim::ControllerInput;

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

const HANDS: [&str; 2] = ["/user/hand/left", "/user/hand/right"];
const TOUCH: &str = "/interaction_profiles/oculus/touch_controller";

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

    fn path(&self, s: &str) -> xr::Path {
        let (s, mut out) = (CString::new(s).unwrap(), xr::Path::NULL);
        assert_eq!(unsafe { crate::input::string_to_path(self.instance, s.as_ptr(), &mut out) }, xr::Result::SUCCESS);
        out
    }

    fn try_set(&self, name: &str, localized: &str, priority: u32) -> Result<xr::ActionSet, xr::Result> {
        let mut info: xr::ActionSetCreateInfo = unsafe { std::mem::zeroed() };
        (info.ty, info.priority) = (xr::ActionSetCreateInfo::TYPE, priority);
        crate::api::write_str(&mut info.action_set_name, name);
        crate::api::write_str(&mut info.localized_action_set_name, localized);
        let mut out = xr::ActionSet::NULL;
        match unsafe { crate::input::create_action_set(self.instance, &info, &mut out) } {
            xr::Result::SUCCESS => Ok(out),
            e => Err(e),
        }
    }

    fn set(&self, name: &str) -> xr::ActionSet {
        self.try_set(name, name, 0).unwrap()
    }

    fn try_action(
        &self,
        set: xr::ActionSet,
        name: &str,
        localized: &str,
        ty: xr::ActionType,
        users: &[xr::Path],
    ) -> Result<xr::Action, xr::Result> {
        let mut info: xr::ActionCreateInfo = unsafe { std::mem::zeroed() };
        info.ty = xr::ActionCreateInfo::TYPE;
        info.action_type = ty;
        (info.count_subaction_paths, info.subaction_paths) = (users.len() as u32, users.as_ptr());
        crate::api::write_str(&mut info.action_name, name);
        crate::api::write_str(&mut info.localized_action_name, localized);
        let mut out = xr::Action::NULL;
        match unsafe { crate::input::create_action(set, &info, &mut out) } {
            xr::Result::SUCCESS => Ok(out),
            e => Err(e),
        }
    }

    /// An action read on either hand.
    fn action(&self, set: xr::ActionSet, name: &str, ty: xr::ActionType) -> xr::Action {
        self.try_action(set, name, name, ty, &HANDS.map(|h| self.path(h))).unwrap()
    }

    fn suggest(&self, profile: &str, bindings: &[(xr::Action, &str)]) -> xr::Result {
        let list: Vec<_> =
            bindings.iter().map(|(a, p)| xr::ActionSuggestedBinding { action: *a, binding: self.path(p) }).collect();
        let info = xr::InteractionProfileSuggestedBinding {
            ty: xr::InteractionProfileSuggestedBinding::TYPE,
            next: std::ptr::null(),
            interaction_profile: self.path(profile),
            count_suggested_bindings: list.len() as u32,
            suggested_bindings: list.as_ptr(),
        };
        unsafe { crate::input::suggest_bindings(self.instance, &info) }
    }

    fn attach(&self, sets: &[xr::ActionSet]) -> xr::Result {
        let info = xr::SessionActionSetsAttachInfo {
            ty: xr::SessionActionSetsAttachInfo::TYPE,
            next: std::ptr::null(),
            count_action_sets: sets.len() as u32,
            action_sets: sets.as_ptr(),
        };
        unsafe { crate::input::attach_action_sets(self.session, &info) }
    }

    /// xrSyncActions with these sets active, each for a hand or for all (NULL).
    fn sync(&self, active: &[(xr::ActionSet, xr::Path)]) -> xr::Result {
        let list: Vec<_> =
            active.iter().map(|(s, user)| xr::ActiveActionSet { action_set: *s, subaction_path: *user }).collect();
        let info = xr::ActionsSyncInfo {
            ty: xr::ActionsSyncInfo::TYPE,
            next: std::ptr::null(),
            count_active_action_sets: list.len() as u32,
            active_action_sets: list.as_ptr(),
        };
        unsafe { crate::input::sync_actions(self.session, &info) }
    }

    fn float(&self, action: xr::Action, user: xr::Path) -> xr::ActionStateFloat {
        let info = xr::ActionStateGetInfo {
            ty: xr::ActionStateGetInfo::TYPE,
            next: std::ptr::null(),
            action,
            subaction_path: user,
        };
        let mut out: xr::ActionStateFloat = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { crate::input::action_state_float(self.session, &info, &mut out) }, xr::Result::SUCCESS);
        out
    }

    fn pose_active(&self, action: xr::Action, user: xr::Path) -> bool {
        let info = xr::ActionStateGetInfo {
            ty: xr::ActionStateGetInfo::TYPE,
            next: std::ptr::null(),
            action,
            subaction_path: user,
        };
        let mut out: xr::ActionStatePose = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { crate::input::action_state_pose(self.session, &info, &mut out) }, xr::Result::SUCCESS);
        out.is_active.into()
    }

    fn action_space(&self, action: xr::Action, user: xr::Path) -> Result<xr::Space, xr::Result> {
        let info = xr::ActionSpaceCreateInfo {
            ty: xr::ActionSpaceCreateInfo::TYPE,
            next: std::ptr::null(),
            action,
            subaction_path: user,
            pose_in_action_space: xr::Posef::IDENTITY,
        };
        let mut out = xr::Space::NULL;
        match unsafe { crate::input::create_action_space(self.session, &info, &mut out) } {
            xr::Result::SUCCESS => Ok(out),
            e => Err(e),
        }
    }

    /// A hand's interaction profile ("" for none).
    fn profile(&self, user: &str) -> String {
        let mut out: xr::InteractionProfileState = unsafe { std::mem::zeroed() };
        out.ty = xr::InteractionProfileState::TYPE;
        let r = unsafe { crate::input::current_interaction_profile(self.session, self.path(user), &mut out) };
        assert_eq!(r, xr::Result::SUCCESS);
        crate::state::rt().path_str(out.interaction_profile.into_raw()).unwrap_or("").to_string()
    }

    /// How many of the events waiting say the interaction profile changed.
    fn profile_changes(&self) -> usize {
        let mut n = 0;
        loop {
            let mut buf: xr::EventDataBuffer = unsafe { std::mem::zeroed() };
            if unsafe { crate::api::poll_event(self.instance, &mut buf) } != xr::Result::SUCCESS {
                return n;
            }
            n += (buf.ty == xr::StructureType::EVENT_DATA_INTERACTION_PROFILE_CHANGED) as usize;
        }
    }

    /// `space` has a pose in STAGE at the next frame.
    fn located(&self, space: xr::Space) -> bool {
        let stage = self.space(xr::ReferenceSpaceType::STAGE).unwrap();
        let time = self.frame().predicted_display_time;
        self.locate(space, stage, time).unwrap().0.location_flags != xr::SpaceLocationFlags::EMPTY
    }

    /// Pull the trigger of a hand (0: left) this far.
    fn pull(&self, hand: usize, trigger: f32) {
        let c = crate::control::current_control().unwrap();
        c.hold_input(hand, ControllerInput { trigger, ..c.held_by_control(hand) });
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
fn action_spaces_are_lost_with_the_focus() {
    let app = App::new();
    app.run();
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    let set = app.set("set");
    let grip = app.action(set, "grip", xr::ActionType::POSE_INPUT);
    let grab = app.action(set, "grab", xr::ActionType::FLOAT_INPUT);
    ok(app.suggest(TOUCH, &[(grip, "/user/hand/left/input/grip/pose"), (grab, "/user/hand/left/input/trigger/value")]));
    ok(app.attach(&[set]));
    let (left, all) = (app.path(HANDS[0]), xr::Path::NULL);
    let space = app.action_space(grip, left).unwrap();
    let stage = app.space(xr::ReferenceSpaceType::STAGE).unwrap();
    let located = || {
        let time = app.frame().predicted_display_time;
        app.locate(space, stage, time).unwrap().0.location_flags != xr::SpaceLocationFlags::EMPTY
    };
    // The space, the pose action and the trigger.
    let seen = || (located(), app.pose_active(grip, left), bool::from(app.float(grab, left).is_active));
    assert_eq!(seen(), (false, false, false), "not synced yet");
    ok(app.sync(&[(set, all)]));
    assert_eq!(seen(), (true, true, true));
    api("presence", json!({ "present": false }));
    assert_eq!(app.states(), [S::VISIBLE]);
    assert_eq!(seen(), (false, false, false), "at once");
    assert_eq!(app.sync(&[(set, all)]), xr::Result::SESSION_NOT_FOCUSED);
    api("presence", json!({ "present": true }));
    assert_eq!(app.states(), [S::FOCUSED]);
    assert_eq!(seen(), (false, false, false), "the last sync was unfocused");
    ok(app.sync(&[(set, all)]));
    assert_eq!(seen(), (true, true, true));
}

#[test]
fn a_change_keeps_its_time_whoever_asks_when() {
    let app = App::new();
    app.run();
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    let set = app.set("set");
    let grab = app.action(set, "grab", xr::ActionType::FLOAT_INPUT);
    ok(app.suggest(TOUCH, &[(grab, "/user/hand/right/input/trigger/value")]));
    ok(app.attach(&[set]));
    crate::control::current_control().unwrap().set_stepped(true);
    let all = xr::Path::NULL;
    // A frame and its sync; when the frame started.
    let sync = || {
        let fs = app.frame();
        ok(app.sync(&[(set, all)]));
        fs.predicted_display_time.as_nanos() - fs.predicted_display_period.as_nanos()
    };
    let read = || {
        let s = app.float(grab, app.path(HANDS[1]));
        (s.current_state, bool::from(s.changed_since_last_sync), s.last_change_time.as_nanos())
    };
    let first = sync();
    assert_eq!(read(), (0.0, false, first));
    app.pull(1, 1.0);
    assert_eq!(read(), (0.0, false, first), "until the next sync");
    let pulled = sync();
    // Not read at that sync, only at the one after.
    sync();
    assert_eq!(read(), (1.0, false, pulled), "the frame it was pulled in, on the stepped clock");
    app.pull(1, 0.5);
    let eased = sync();
    assert_eq!([read(), read()], [(0.5, true, eased); 2]);
}

#[test]
fn a_set_active_on_one_hand_leaves_the_other_alone() {
    let app = App::new();
    app.run();
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    let (play, menu) = (app.set("play"), app.try_set("menu", "menu", 1).unwrap());
    let grab = app.action(play, "grab", xr::ActionType::FLOAT_INPUT);
    let pick = app.action(menu, "pick", xr::ActionType::FLOAT_INPUT);
    let grip = app.action(menu, "grip", xr::ActionType::POSE_INPUT);
    let (l, r) = ("/user/hand/left/input/trigger/value", "/user/hand/right/input/trigger/value");
    let poses = [(grip, "/user/hand/left/input/grip/pose"), (grip, "/user/hand/right/input/grip/pose")];
    ok(app.suggest(TOUCH, &[&[(grab, l), (grab, r), (pick, l), (pick, r)], &poses[..]].concat()));
    ok(app.attach(&[play, menu]));
    app.pull(1, 1.0);
    let hands = HANDS.map(|h| app.path(h));
    ok(app.sync(&[(play, xr::Path::NULL), (menu, hands[0])]));
    let active = |a| hands.map(|h| bool::from(app.float(a, h).is_active));
    assert_eq!(active(pick), [true, false], "the menu: left only");
    assert_eq!(hands.map(|h| app.pose_active(grip, h)), [true, false]);
    assert_eq!(active(grab), [false, true], "the menu takes the left trigger only");
    assert_eq!(app.float(pick, xr::Path::NULL).current_state, 0.0, "on either hand: the active one's");
}

#[test]
fn mistakes_in_the_action_calls_are_errors() {
    use xr::Result as R;
    let app = App::new();
    app.run();
    let pose = xr::ActionType::POSE_INPUT;
    let [left, right] = HANDS.map(|h| app.path(h));
    let gone = xr::Path::from_raw(u64::MAX);

    let set = app.set("play");
    assert_eq!(app.try_set("", "Play", 0), Err(R::ERROR_NAME_INVALID));
    assert_eq!(app.try_set("other", "", 0), Err(R::ERROR_LOCALIZED_NAME_INVALID));
    assert_eq!(app.try_set("play", "Other", 0), Err(R::ERROR_NAME_DUPLICATED));
    assert_eq!(app.try_set("other", "play", 0), Err(R::ERROR_LOCALIZED_NAME_DUPLICATED));
    assert_eq!(app.try_set("Not A Path", "Other", 0), Err(R::ERROR_PATH_FORMAT_INVALID));
    assert_eq!(app.try_set("two/levels", "Other", 0), Err(R::ERROR_PATH_FORMAT_INVALID));

    let grip = app.action(set, "grip", pose);
    let one = app.try_action(set, "one", "one", pose, &[left]).unwrap();
    assert_eq!(app.try_action(set, "", "Other", pose, &[]), Err(R::ERROR_NAME_INVALID));
    assert_eq!(app.try_action(set, "grip", "Other", pose, &[]), Err(R::ERROR_NAME_DUPLICATED));
    assert_eq!(app.try_action(set, "other", "grip", pose, &[]), Err(R::ERROR_LOCALIZED_NAME_DUPLICATED));
    assert_eq!(app.try_action(set, "other", "Other", pose, &[app.path("/user/foot")]), Err(R::ERROR_PATH_UNSUPPORTED));
    assert_eq!(app.try_action(set, "other", "Other", pose, &[app.path("/user/eyes_ext")]), Err(R::ERROR_PATH_UNSUPPORTED));
    assert_eq!(app.try_action(set, "other", "Other", pose, &[left, left]), Err(R::ERROR_PATH_UNSUPPORTED));
    assert_eq!(app.try_action(set, "other", "Other", pose, &[gone]), Err(R::ERROR_PATH_INVALID));

    let late = app.set("late");
    // The same names in another set are fine.
    let unattached = app.action(late, "grip", pose);
    let name = |path| {
        let info = xr::InputSourceLocalizedNameGetInfo {
            ty: xr::InputSourceLocalizedNameGetInfo::TYPE,
            next: std::ptr::null(),
            source_path: path,
            which_components: xr::InputSourceLocalizedNameFlags::USER_PATH,
        };
        unsafe { crate::input::input_source_name(app.session, &info, 0, &mut 0, std::ptr::null_mut()) }
    };
    let grip_path = "/user/hand/left/input/grip/pose";
    assert_eq!(app.suggest(TOUCH, &[(grip, grip_path)]), R::SUCCESS);
    assert_eq!(app.attach(&[]), R::ERROR_VALIDATION_FAILURE);
    assert_eq!(app.attach(&[set, xr::ActionSet::from_raw(u64::MAX)]), R::ERROR_HANDLE_INVALID);
    app.try_action(set, "still_open", "still_open", pose, &[]).expect("a refused attach attached nothing");
    assert_eq!(name(app.path(grip_path)), R::ERROR_ACTIONSET_NOT_ATTACHED);
    assert_eq!(app.attach(&[set]), R::SUCCESS);
    assert_eq!(name(app.path(grip_path)), R::SUCCESS);
    assert_eq!(name(gone), R::ERROR_PATH_INVALID);

    assert_eq!(app.sync(&[(late, xr::Path::NULL)]), R::ERROR_ACTIONSET_NOT_ATTACHED);
    assert_eq!(app.sync(&[(xr::ActionSet::from_raw(u64::MAX), xr::Path::NULL)]), R::ERROR_HANDLE_INVALID);
    assert_eq!(app.sync(&[(set, app.path("/user/gamepad"))]), R::ERROR_PATH_UNSUPPORTED);
    assert_eq!(app.action_space(one, right), Err(R::ERROR_PATH_UNSUPPORTED));
    assert!(app.action_space(one, left).is_ok());

    let bound = |action| {
        let info = xr::BoundSourcesForActionEnumerateInfo {
            ty: xr::BoundSourcesForActionEnumerateInfo::TYPE,
            next: std::ptr::null(),
            action,
        };
        unsafe { crate::input::enumerate_bound_sources(app.session, &info, 0, &mut 0, std::ptr::null_mut()) }
    };
    assert_eq!(bound(grip), R::SUCCESS);
    assert_eq!(bound(unattached), R::ERROR_ACTIONSET_NOT_ATTACHED);
    assert_eq!(bound(xr::Action::from_raw(u64::MAX)), R::ERROR_HANDLE_INVALID);

    let profile = |user| unsafe {
        let mut out: xr::InteractionProfileState = std::mem::zeroed();
        crate::input::current_interaction_profile(app.session, user, &mut out)
    };
    assert_eq!(profile(left), R::SUCCESS);
    assert_eq!(profile(app.path("/user/treadmill")), R::SUCCESS, "none, but a top-level path");
    assert_eq!(profile(app.path("/user/foot")), R::ERROR_PATH_UNSUPPORTED);
    assert_eq!(profile(gone), R::ERROR_PATH_INVALID);
}

#[test]
fn hand_trackers_go_with_their_session() {
    use crate::handtrack::{create_hand_tracker, destroy_hand_tracker};
    let mut app = App::with(xr::Version::new(1, 0, 0), &["XR_KHR_vulkan_enable2", "XR_EXT_hand_tracking"]);
    let info = xr::HandTrackerCreateInfoEXT {
        ty: xr::HandTrackerCreateInfoEXT::TYPE,
        next: std::ptr::null(),
        hand: xr::HandEXT::LEFT,
        hand_joint_set: xr::HandJointSetEXT::DEFAULT,
    };
    let [mut a, mut b] = [xr::HandTrackerEXT::NULL; 2];
    unsafe {
        assert_eq!(create_hand_tracker(app.session, &info, &mut a), xr::Result::SUCCESS);
        assert_eq!(create_hand_tracker(app.session, &info, &mut b), xr::Result::SUCCESS);
        assert_eq!(destroy_hand_tracker(a), xr::Result::SUCCESS);
        app.destroy_session();
        assert_eq!(destroy_hand_tracker(b), xr::Result::ERROR_HANDLE_INVALID);
    }
}

#[test]
fn a_path_the_profile_lacks_refuses_the_whole_suggestion() {
    let mut app = App::new();
    let set = app.set("set");
    let a = app.action(set, "a", xr::ActionType::FLOAT_INPUT);
    let index = "/interaction_profiles/valve/index_controller";
    let touch = "/interaction_profiles/oculus/touch_controller";
    let trigger = "/user/hand/left/input/trigger/value";
    let refused = xr::Result::ERROR_PATH_UNSUPPORTED;
    for (profile, bad) in [
        (index, "/user/hand/right/input/trackpad/click"),
        (touch, "/user/hand/right/input/squeeze/click"),
        (touch, "/user/hand/right/input/trigger/click"),
        (touch, "/user/hand/right/input/nonsense/click"),
        (touch, "/user/hand/right/input/x/click"),
        (touch, "/user/hand/right/input/palm_ext/pose"),
        (touch, "/user/hand/right/input/thumbstick/dpad_up"),
    ] {
        assert_eq!(app.suggest(profile, &[(a, trigger), (a, bad)]), refused, "{profile} {bad}");
    }
    // Profiles of extensions this app did not enable.
    assert_eq!(app.suggest("/interaction_profiles/meta/touch_controller_plus", &[(a, trigger)]), refused);
    let gaze = "/user/eyes_ext/input/gaze_ext/pose";
    assert_eq!(app.suggest("/interaction_profiles/ext/eye_gaze_interaction", &[(a, gaze)]), refused);
    let suggested = |app: &App| crate::state::rt().instances[&app.instance.into_raw()].suggested.len();
    assert_eq!(suggested(&app), 0, "nothing of a refused suggestion is kept");
    assert_eq!(app.suggest(touch, &[(xr::Action::NULL, trigger)]), xr::Result::ERROR_HANDLE_INVALID);

    let ok = xr::Result::SUCCESS;
    // A path XRMimic does not simulate, and a parent.
    let good = [(a, trigger), (a, "/user/hand/right/input/system/click"), (a, "/user/hand/left/input/squeeze")];
    assert_eq!(app.suggest(touch, &good), ok);
    assert_eq!(app.suggest("/interaction_profiles/htc/vive_cosmos_controller", &[(a, "/user/hand/left/input/shoulder/click")]), ok);
    assert_eq!(app.suggest("/interaction_profiles/hp/mixed_reality_controller", &[(a, trigger)]), ok, "core in OpenXR 1.1");
    assert_eq!(suggested(&app), 3);

    assert_eq!(app.attach(&[set]), ok);
    let attached = xr::Result::ERROR_ACTIONSETS_ALREADY_ATTACHED;
    assert_eq!(app.suggest(touch, &good), attached);
    app.destroy_session();
    app.create_session();
    assert_eq!(app.suggest(touch, &good), attached, "for good, not for that session");
}

/// A session on the stepped clock with a grip pose and a trigger on each
/// hand, synced: (set, grip, grab, the grips' spaces).
fn two_hands(app: &App) -> (xr::ActionSet, xr::Action, xr::Action, [xr::Space; 2]) {
    app.run();
    crate::control::current_control().unwrap().set_stepped(true);
    let set = app.set("set");
    let grip = app.action(set, "grip", xr::ActionType::POSE_INPUT);
    let grab = app.action(set, "grab", xr::ActionType::FLOAT_INPUT);
    let bindings = [
        (grip, "/user/hand/left/input/grip/pose"),
        (grip, "/user/hand/right/input/grip/pose"),
        (grab, "/user/hand/left/input/trigger/value"),
        (grab, "/user/hand/right/input/trigger/value"),
    ];
    assert_eq!(app.suggest(TOUCH, &bindings), xr::Result::SUCCESS);
    assert_eq!(app.attach(&[set]), xr::Result::SUCCESS);
    assert_eq!(app.sync(&[(set, xr::Path::NULL)]), xr::Result::SUCCESS);
    (set, grip, grab, HANDS.map(|h| app.action_space(grip, app.path(h)).unwrap()))
}

#[test]
fn a_hand_out_of_view_has_no_pose() {
    let app = App::new();
    let (set, grip, grab, spaces) = two_hands(&app);
    let hands = HANDS.map(|h| app.path(h));
    assert_eq!(spaces.map(|s| app.located(s)), [true, true]);
    api("controller/left", json!({ "input": { "hand_hidden": true, "trigger": 1.0 } }));
    assert_eq!(spaces.map(|s| app.located(s)), [false, true], "at once");
    assert!(app.pose_active(grip, hands[0]), "until the next sync");
    assert_eq!(app.sync(&[(set, xr::Path::NULL)]), xr::Result::SUCCESS);
    assert_eq!(hands.map(|h| app.pose_active(grip, h)), [false, true]);
    let trigger = app.float(grab, hands[0]);
    assert_eq!((bool::from(trigger.is_active), trigger.current_state), (true, 1.0), "its buttons still work");
}

#[test]
fn a_controller_switched_off_has_nothing_to_read_until_it_is_back() {
    let app = App::new();
    let (set, grip, grab, spaces) = two_hands(&app);
    app.profile_changes();
    // Each hand's trigger, pose, space and profile, and the events.
    let seen = || {
        assert_eq!(app.sync(&[(set, xr::Path::NULL)]), xr::Result::SUCCESS);
        let of = |h: usize| {
            let user = app.path(HANDS[h]);
            let active = (bool::from(app.float(grab, user).is_active), app.pose_active(grip, user), app.located(spaces[h]));
            (active, app.profile(HANDS[h]))
        };
        ([of(0), of(1)], app.profile_changes())
    };
    let on = || ((true, true, true), TOUCH.to_string());
    let off = || ((false, false, false), String::new());
    assert_eq!(seen(), ([on(), on()], 0));
    api("controller/left", json!({ "input": { "disconnected": true } }));
    assert!(!app.located(spaces[0]), "at once");
    assert_eq!(seen(), ([off(), on()], 1));
    assert_eq!(seen(), ([off(), on()], 0), "said once");
    api("controller/left", json!({ "input": { "disconnected": false } }));
    assert_eq!(seen(), ([on(), on()], 1));
}

#[test]
fn a_vibration_ends_when_its_controller_is_switched_off() {
    let app = App::new();
    app.run();
    crate::control::current_control().unwrap().set_stepped(true);
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    let set = app.set("set");
    let buzz = app.action(set, "buzz", xr::ActionType::VIBRATION_OUTPUT);
    ok(app.suggest(TOUCH, &[(buzz, "/user/hand/left/output/haptic")]));
    ok(app.attach(&[set]));
    let info = xr::HapticActionInfo {
        ty: xr::HapticActionInfo::TYPE,
        next: std::ptr::null(),
        action: buzz,
        subaction_path: xr::Path::NULL,
    };
    let endless = xr::HapticVibration {
        ty: xr::HapticVibration::TYPE,
        next: std::ptr::null(),
        duration: xr::Duration::INFINITE,
        frequency: 0.0,
        amplitude: 0.5,
    };
    let send = || ok(unsafe { crate::input::apply_haptic(app.session, &info, &endless as *const _ as *const xr::HapticBaseHeader) });
    let off = |on: bool| api("controller/left", json!({ "input": { "disconnected": on } }));
    // Amplitude, vibrations and stops.
    let left = || {
        let h = api("state", json!({}))["session"]["haptics"][0].take();
        (h["amplitude"].as_f64().unwrap(), h["count"].as_u64().unwrap(), h["stops"].as_u64().unwrap())
    };
    send();
    assert_eq!(left(), (0.5, 1, 0));
    off(true);
    assert_eq!(left(), (0.0, 1, 0), "at once, and not the app's stop");
    send();
    assert_eq!(left(), (0.0, 1, 0), "the app has not synced since");
    ok(app.sync(&[(set, xr::Path::NULL)]));
    ok(unsafe { crate::input::stop_haptic(app.session, &info) });
    off(false);
    ok(app.sync(&[(set, xr::Path::NULL)]));
    assert_eq!(left(), (0.0, 1, 0), "back, and still");
    send();
    assert_eq!(left(), (0.5, 2, 0));
}

#[test]
fn a_controller_switched_off_has_no_dpad() {
    let app = App::with(xr::Version::new(1, 0, 0), &["XR_KHR_vulkan_enable2", "XR_EXT_dpad_binding"]);
    app.run();
    crate::control::current_control().unwrap().set_stepped(true);
    let set = app.set("set");
    let up = app.action(set, "up", xr::ActionType::BOOLEAN_INPUT);
    assert_eq!(app.suggest(TOUCH, &[(up, "/user/hand/right/input/thumbstick/dpad_up")]), xr::Result::SUCCESS);
    assert_eq!(app.attach(&[set]), xr::Result::SUCCESS);
    for off in [false, true] {
        api("controller/right", json!({ "input": { "thumbstick": [0.0, 1.0], "disconnected": off } }));
        assert_eq!(app.sync(&[(set, xr::Path::NULL)]), xr::Result::SUCCESS);
        let dpad = api("state", json!({}))["session"]["dpad"].take();
        assert_eq!(dpad[0]["up"] == true, !off, "{dpad}");
    }
}

#[test]
fn the_gaze_can_be_lost() {
    let app = App::new();
    app.run();
    // (The default device does not offer it.)
    let extension = crate::input::EYE_GAZE_EXT.to_string();
    crate::state::rt().instances.get_mut(&app.instance.into_raw()).unwrap().extensions.push(extension);
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    let set = app.set("set");
    let gaze = app.try_action(set, "gaze", "gaze", xr::ActionType::POSE_INPUT, &[]).unwrap();
    ok(app.suggest("/interaction_profiles/ext/eye_gaze_interaction", &[(gaze, "/user/eyes_ext/input/gaze_ext/pose")]));
    ok(app.attach(&[set]));
    let all = xr::Path::NULL;
    let space = app.action_space(gaze, all).unwrap();
    // As a script says it, and as a recording does.
    for (op, body, tracked) in [
        ("eyes", json!({ "yaw": 0.1 }), true),
        ("eyes", json!({ "tracked": false }), false),
        ("user", json!({ "eyes_tracked": true }), true),
        ("user", json!({ "eyes_tracked": false }), false),
    ] {
        api(op, body);
        ok(app.sync(&[(set, all)]));
        assert_eq!((app.pose_active(gaze, all), app.located(space)), (tracked, tracked));
        assert_eq!(api("state", json!({}))["session"]["user"]["gaze"]["tracked"], tracked);
    }
    assert_eq!(call("eyes", &json!({ "tracked": "no" })).unwrap_err().status, 400);
}

#[test]
fn haptics_play_on_the_stepped_clock() {
    let app = App::new();
    app.run();
    let ok = |r: xr::Result| assert_eq!(r, xr::Result::SUCCESS);
    let set = app.set("set");
    let buzz = app.action(set, "buzz", xr::ActionType::VIBRATION_OUTPUT);
    ok(app.suggest("/interaction_profiles/khr/simple_controller", &[(buzz, "/user/hand/left/output/haptic")]));
    ok(app.attach(&[set]));
    crate::control::current_control().unwrap().set_stepped(true);
    let fs = app.frame();
    let period = fs.predicted_display_period.as_nanos();
    let sent = fs.predicted_display_time.as_nanos() - period;

    let info = xr::HapticActionInfo {
        ty: xr::HapticActionInfo::TYPE,
        next: std::ptr::null(),
        action: buzz,
        subaction_path: xr::Path::NULL,
    };
    let pulse = xr::HapticVibration {
        ty: xr::HapticVibration::TYPE,
        next: std::ptr::null(),
        duration: xr::Duration::from_nanos(period * 9 / 2),
        frequency: 160.0,
        amplitude: 0.8,
    };
    ok(unsafe { crate::input::apply_haptic(app.session, &info, &pulse as *const _ as *const xr::HapticBaseHeader) });
    let left = || api("state", json!({}))["session"]["haptics"][0].clone();
    std::thread::sleep(std::time::Duration::from_nanos(period as u64 * 5));
    for frame in 0..5 {
        assert!((left()["amplitude"].as_f64().unwrap() - 0.8).abs() < 1e-6, "{frame} frames later");
        app.frame();
    }
    assert_eq!(left()["amplitude"], 0.0, "5 frames later");

    ok(unsafe { crate::input::stop_haptic(app.session, &info) });
    let h = left();
    let last = json!([h["last"]["time_ns"], h["last"]["duration_ns"], h["last"]["played_ns"], h["count"], h["stops"]]);
    assert_eq!(last, json!([sent, period * 9 / 2, period * 9 / 2, 1, 1]));
    let events: Vec<_> = h["history"].as_array().unwrap().iter().map(|e| json!([e["seq"], e["time_ns"], e["stop"]])).collect();
    assert_eq!(events, [json!([1, sent, null]), json!([2, sent + 5 * period, true])]);
    // The log forgets, the counter does not.
    for _ in 0..600 {
        ok(unsafe { crate::input::stop_haptic(app.session, &info) });
    }
    let h = left();
    assert_eq!((&h["stops"], &h["history"][511]["seq"]), (&json!(601), &json!(602)));
}

#[test]
fn stepped_frames_do_not_wait_and_time_never_goes_back() {
    let app = App::new();
    app.run();
    let control = crate::control::current_control().unwrap();
    let set = app.set("set");
    let buzz = app.action(set, "buzz", xr::ActionType::VIBRATION_OUTPUT);
    let bound = [(buzz, "/user/hand/left/output/haptic")];
    assert_eq!(app.suggest("/interaction_profiles/khr/simple_controller", &bound), xr::Result::SUCCESS);
    assert_eq!(app.attach(&[set]), xr::Result::SUCCESS);
    // Frames: how far apart their display times are, and how long they took.
    let run = |last: &mut i64, n: usize| {
        let began = std::time::Instant::now();
        let apart: Vec<i64> = (0..n)
            .map(|_| {
                let time = app.frame().predicted_display_time.as_nanos();
                time - std::mem::replace(last, time)
            })
            .collect();
        (apart, began.elapsed().as_nanos() as i64)
    };
    let fs = app.frame();
    let (mut last, period) = (fs.predicted_display_time.as_nanos(), fs.predicted_display_period.as_nanos());

    control.set_stepped(true);
    let (apart, took) = run(&mut last, 200);
    assert_eq!(apart, [period; 200]);
    assert!(took < 100 * period, "200 frames took {} ms", took / 1_000_000);
    let info = xr::HapticActionInfo {
        ty: xr::HapticActionInfo::TYPE,
        next: std::ptr::null(),
        action: buzz,
        subaction_path: xr::Path::NULL,
    };
    let pulse = xr::HapticVibration {
        ty: xr::HapticVibration::TYPE,
        next: std::ptr::null(),
        duration: xr::Duration::from_nanos(period * 5 / 2),
        frequency: 160.0,
        amplitude: 0.8,
    };
    let sent = unsafe { crate::input::apply_haptic(app.session, &info, &pulse as *const _ as *const xr::HapticBaseHeader) };
    assert_eq!(sent, xr::Result::SUCCESS);

    // Real time again: frames wait a period, not until the wall clock has caught up.
    control.set_stepped(false);
    let (apart, took) = run(&mut last, 10);
    assert!(apart.iter().all(|d| *d > 0), "{apart:?}");
    assert!((8 * period..100 * period).contains(&took), "10 frames took {} ms", took / 1_000_000);
    assert_eq!(api("state", json!({}))["session"]["haptics"][0]["amplitude"], 0.0, "the pulse has ended");
    // The events' time goes with the frames'.
    let now = crate::state::rt().sessions[&app.session.into_raw()].headset.now();
    assert!((now - last).abs() < 50 * period, "{} ms apart", (now - last) / 1_000_000);

    control.set_stepped(true);
    assert_eq!(run(&mut last, 3).0, [period; 3]);
}

/// Stepped frames run ahead of the system clock: what the app converts from it,
/// and its next session, go on from there.
#[test]
fn converted_times_and_the_next_session_are_ahead_too() {
    let mut app = App::with(xr::Version::new(1, 0, 0), &["XR_KHR_vulkan_enable2", "XR_KHR_convert_timespec_time"]);
    let from = function(app.instance, "xrConvertTimespecTimeToTimeKHR").unwrap();
    let from = unsafe { std::mem::transmute::<xr::pfn::VoidFunction, xr::pfn::ConvertTimespecTimeToTimeKHR>(from) };
    let to = function(app.instance, "xrConvertTimeToTimespecTimeKHR").unwrap();
    let to = unsafe { std::mem::transmute::<xr::pfn::VoidFunction, xr::pfn::ConvertTimeToTimespecTimeKHR>(to) };
    app.run();
    let (view, stage) = (app.space(xr::ReferenceSpaceType::VIEW).unwrap(), app.space(xr::ReferenceSpaceType::STAGE).unwrap());
    let control = crate::control::current_control().unwrap();
    let now_is_the_newest_frame = |x: f32| {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        let (mut time, mut back) = (xr::Time::from_nanos(0), ts);
        unsafe {
            libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
            assert_eq!(from(app.instance, &ts, &mut time), xr::Result::SUCCESS);
            assert_eq!(to(app.instance, time, &mut back), xr::Result::SUCCESS);
        }
        assert_eq!((back.tv_sec, back.tv_nsec), (ts.tv_sec, ts.tv_nsec));
        // (Or the one before: a frame is shown a period after it starts.)
        let at = app.locate(view, stage, time).unwrap().0.pose.position.x;
        assert!((x - 1.5..x + 0.5).contains(&at), "the head at {at} m, wanted {x}");
    };
    control.set_stepped(true);
    let mut last = 0;
    let mut step = |x: f32| {
        control.set_head(Some([x, 1.6, 0.0]), None, None);
        let fs = app.frame();
        last = fs.predicted_display_time.as_nanos();
        fs.predicted_display_period.as_nanos()
    };
    let period = (1..=200).map(|i| step(i as f32)).last().unwrap();
    now_is_the_newest_frame(200.0);
    control.set_stepped(false);
    for i in 201..=210 {
        step(i as f32);
    }
    now_is_the_newest_frame(210.0);

    for stepped in [true, false] {
        app.destroy_session();
        control.set_stepped(stepped);
        app.create_session();
        let now = crate::state::rt().sessions[&app.session.into_raw()].headset.now();
        assert!(now >= last - period, "the events' time went back {} ms", (last - now) / 1_000_000);
        app.begin();
        let first = app.frame().predicted_display_time.as_nanos();
        assert!(first > last, "display times went back {} ms", (last - first) / 1_000_000);
        last = first;
    }
}

#[test]
fn events_carry_the_stepped_clocks_time() {
    let app = App::new();
    app.run();
    crate::control::current_control().unwrap().set_stepped(true);
    let fs = app.frame();
    std::thread::sleep(std::time::Duration::from_millis(30));
    api("presence", json!({ "present": false }));
    let time = unsafe {
        let mut buf: xr::EventDataBuffer = std::mem::zeroed();
        while buf.ty != xr::StructureType::EVENT_DATA_SESSION_STATE_CHANGED {
            assert_eq!(crate::api::poll_event(app.instance, &mut buf), xr::Result::SUCCESS);
        }
        (*(&buf as *const _ as *const xr::EventDataSessionStateChanged)).time
    };
    assert_eq!(time.as_nanos(), fs.predicted_display_time.as_nanos() - fs.predicted_display_period.as_nanos());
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
        let mut set_info = info!(ActionSetCreateInfo {});
        crate::api::write_str(&mut set_info.action_set_name, "set");
        crate::api::write_str(&mut set_info.localized_action_set_name, "Set");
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

#[test]
fn a_limit_acts_at_once_and_a_restart_readies_with_the_end() {
    let app = App::new();
    app.run();
    let now = || api("state", json!({}))["session"]["state"].clone();
    api("session", json!({ "limit": "SYNCHRONIZED" }));
    assert_eq!(now(), "SYNCHRONIZED", "before the app calls anything");
    api("session", json!({ "limit": "FOCUSED" }));
    assert_eq!(now(), "FOCUSED");
    assert_eq!(app.states(), [S::VISIBLE, S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
    api("session", json!({ "limit": "RESTART" }));
    assert_eq!(now(), "STOPPING");
    assert_eq!(unsafe { crate::api::end_session(app.session) }, xr::Result::SUCCESS);
    assert_eq!(now(), "READY");
    assert_eq!(app.states(), [S::VISIBLE, S::SYNCHRONIZED, S::STOPPING, S::IDLE, S::READY]);
    assert_eq!(api("state", json!({}))["session"]["limit"], "FOCUSED");
    // Nothing to stop yet: refused, and nothing is changed.
    app.begin();
    assert_eq!(call("session", &json!({ "limit": "RESTART" })).unwrap_err().status, 400);
    app.frame();
    assert_eq!(app.states(), [S::SYNCHRONIZED, S::VISIBLE, S::FOCUSED]);
    // A standby that is not over yet turns into a restart.
    api("session", json!({ "limit": "IDLE" }));
    api("session", json!({ "limit": "RESTART" }));
    assert_eq!(unsafe { crate::api::end_session(app.session) }, xr::Result::SUCCESS);
    assert_eq!(now(), "READY");
}

#[test]
fn a_device_without_a_headset_has_no_system() {
    let app = App::new();
    let system = |form_factor| {
        let info = xr::SystemGetInfo { ty: xr::SystemGetInfo::TYPE, next: std::ptr::null(), form_factor };
        let mut out = xr::SystemId::NULL;
        unsafe { crate::api::get_system(app.instance, &info, &mut out) }
    };
    api("device", json!({ "settings": "headset=0" }));
    let without = [xr::FormFactor::HEAD_MOUNTED_DISPLAY, xr::FormFactor::HANDHELD_DISPLAY].map(system);
    let shown = api("state", json!({}))["device"]["headset"].clone();
    api("device", json!({ "settings": "headset=1" }));
    assert_eq!(without, [xr::Result::ERROR_FORM_FACTOR_UNAVAILABLE, xr::Result::ERROR_FORM_FACTOR_UNSUPPORTED]);
    assert_eq!(shown, false);
    assert_eq!(system(xr::FormFactor::HEAD_MOUNTED_DISPLAY), xr::Result::SUCCESS);
}

#[test]
fn each_eye_has_its_own_view() {
    let app = App::with(xr::Version::new(1, 0, 0), &["XR_KHR_vulkan_enable2", "XR_KHR_visibility_mask"]);
    app.run();
    let view = app.space(xr::ReferenceSpaceType::VIEW).unwrap();
    let quest = api("state", json!({}))["device"]["fov"].clone();
    api("device", json!({ "settings": "right_fov_left=-44\nleft_eye_yaw=5\nright_eye_yaw=-5" }));
    let info = xr::ViewLocateInfo {
        ty: xr::ViewLocateInfo::TYPE,
        next: std::ptr::null(),
        view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
        display_time: app.frame().predicted_display_time,
        space: view,
    };
    let state = api("state", json!({}));
    let (mut flags, mut n): (xr::ViewState, u32) = (unsafe { std::mem::zeroed() }, 0);
    let mut views: [xr::View; 2] = unsafe { std::mem::zeroed() };
    let r = unsafe { crate::api::locate_views(app.session, &info, &mut flags, 2, &mut n, views.as_mut_ptr()) };
    let mut masks = 0;
    let mut buf: xr::EventDataBuffer = unsafe { std::mem::zeroed() };
    while unsafe { crate::api::poll_event(app.instance, &mut buf) } == xr::Result::SUCCESS {
        masks += (buf.ty == xr::StructureType::EVENT_DATA_VISIBILITY_MASK_CHANGED_KHR) as usize;
    }
    api("device", json!({ "preset": "quest2" }));
    assert_eq!((r, masks), (xr::Result::SUCCESS, 2));
    // Half the turn about +Y (the head's own, in VIEW).
    let half = 2.5f32.to_radians().sin();
    for (v, y) in views.iter().zip([half, -half]) {
        assert!((v.pose.orientation.y - y).abs() < 1e-5, "{:?}", v.pose.orientation);
    }
    assert!((views[1].fov.angle_left - -44f32.to_radians()).abs() < 1e-5);
    assert!((views[1].fov.angle_right + views[0].fov.angle_left).abs() < 1e-6, "still the mirror image");
    // The head looks straight ahead: /v1/state has the same turns.
    for (e, y) in [half, -half].into_iter().enumerate() {
        let got = state["session"]["user"]["eyes"][e]["orientation"][1].as_f64().unwrap() as f32;
        assert!((got - y).abs() < 1e-5, "{got}");
    }
    assert_eq!(state["device"]["fov"][0], quest[0]);
    assert!((state["device"]["fov"][1][0].as_f64().unwrap() as f32 - -44f32.to_radians()).abs() < 1e-5);
}
