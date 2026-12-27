//! Instance, system, session, space, swapchain and frame entry points.

use crate::gfx::{self, SessionGfx};
use crate::headset::{self, HeadsetOptions, LocalHeadset};
use crate::state::*;
use crate::{time, xlog};
use openxr_sys as xr;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, CStr};
use xr::Handle as _;
use xrmimic_core::math::{Fov, Pose, Quat, Vec3};
use xrmimic_core::sim::{SessionLimit, SimState};

pub const SYSTEM_ID: u64 = 0x5153_494d; // "QSIM"

/// (name, version) of every extension we implement: the graphics backend's
/// plus the platform-neutral ones.
pub fn extensions() -> Vec<(&'static str, u32)> {
    // Always: what the graphics backend needs. Then whatever the device
    // settings (Device tab) tick, from the optional ones xrmimic implements.
    let mut v = gfx::EXTENSIONS.to_vec();
    let device = headset::device();
    for (name, version, _) in xrmimic_core::device::OPTIONAL_EXTENSIONS {
        // The headset's audio devices are Windows audio endpoints.
        if cfg!(not(windows)) && *name == "XR_OCULUS_audio_device_guid" {
            continue;
        }
        if device.extensions.iter().any(|e| e == name) {
            v.push((name, *version));
        }
    }
    // An extension once offered stays offered for the process's life: an
    // app may ask for what it read before at a later instance (Chrome on
    // Linux makes one per session and keeps its first list, so a switch to a
    // preset without hand tracking had the loader refuse its next session).
    static OFFERED: crate::shared::Mutex<Vec<(&'static str, u32)>> = crate::shared::Mutex::new(Vec::new());
    let mut offered = OFFERED.lock().unwrap();
    for e in offered.iter() {
        if !v.iter().any(|(n, _)| n == &e.0) {
            v.push(*e);
        }
    }
    *offered = v.clone();
    v
}

// ---------------------------------------------------------------- helpers

pub fn write_str<const N: usize>(dst: &mut [c_char; N], s: &str) {
    let n = s.len().min(N - 1);
    for (d, b) in dst.iter_mut().zip(&s.as_bytes()[..n]) {
        *d = *b as c_char;
    }
    dst[n] = 0;
}

pub fn read_str(src: &[c_char]) -> String {
    let bytes: Vec<u8> = src.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Two-call idiom for plain values.
pub unsafe fn fill<T: Copy>(capacity: u32, count: *mut u32, out: *mut T, items: &[T]) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    *count = items.len() as u32;
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if (capacity as usize) < items.len() {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }
    crate::needs!(out);
    std::ptr::copy_nonoverlapping(items.as_ptr(), out, items.len());
    xr::Result::SUCCESS
}

pub fn to_xr(p: &Pose) -> xr::Posef {
    xr::Posef {
        orientation: xr::Quaternionf {
            x: p.orientation.x,
            y: p.orientation.y,
            z: p.orientation.z,
            w: p.orientation.w,
        },
        position: xr::Vector3f { x: p.position.x, y: p.position.y, z: p.position.z },
    }
}

pub fn from_xr(p: &xr::Posef) -> Pose {
    Pose::new(
        Quat { x: p.orientation.x, y: p.orientation.y, z: p.orientation.z, w: p.orientation.w }.normalized(),
        Vec3::new(p.position.x, p.position.y, p.position.z),
    )
}

/// A pose xrEndFrame and the space functions may take: numbers, the
/// orientation a unit quaternion within the 1% the specification allows.
pub fn pose_ok(p: &xr::Posef) -> bool {
    let (q, v) = (p.orientation, p.position);
    let norm = (q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w).sqrt();
    (norm - 1.0).abs() <= 0.01 && (v.x + v.y + v.z).is_finite()
}

/// What is wrong with a sub-image of a `width` x `height` swapchain of
/// `layers` array layers (faces counted), if anything.
fn sub_image_error(width: u32, height: u32, layers: u32, sub: &xr::SwapchainSubImage) -> Option<xr::Result> {
    if sub.image_array_index >= layers {
        return Some(xr::Result::ERROR_VALIDATION_FAILURE);
    }
    let r = sub.image_rect;
    let inside = |at: i32, size: i32, whole: u32| at >= 0 && size >= 0 && at as u32 + size as u32 <= whole;
    let ok = inside(r.offset.x, r.extent.width, width) && inside(r.offset.y, r.extent.height, height);
    (!ok).then_some(xr::Result::ERROR_SWAPCHAIN_RECT_INVALID)
}

fn fov_xr(f: Fov) -> xr::Fovf {
    xr::Fovf { angle_left: f.left, angle_right: f.right, angle_up: f.up, angle_down: f.down }
}

/// Walk an input `next` chain for a structure of type `ty`.
pub unsafe fn find_in_chain(mut next: *const std::ffi::c_void, ty: xr::StructureType) -> *const xr::BaseInStructure {
    while !next.is_null() {
        let b = next as *const xr::BaseInStructure;
        if (*b).ty == ty {
            return b;
        }
        next = (*b).next as *const _;
    }
    std::ptr::null()
}

fn tracked_flags() -> xr::SpaceLocationFlags {
    xr::SpaceLocationFlags::ORIENTATION_VALID
        | xr::SpaceLocationFlags::POSITION_VALID
        | xr::SpaceLocationFlags::ORIENTATION_TRACKED
        | xr::SpaceLocationFlags::POSITION_TRACKED
}

// ---------------------------------------------------------------- instance

pub unsafe extern "system" fn enumerate_api_layers(
    _capacity: u32,
    count: *mut u32,
    _props: *mut xr::ApiLayerProperties,
) -> xr::Result {
    crate::traced!("xrEnumerateApiLayerProperties", [_capacity, count, _props], || {
        crate::needs!(count);
        *count = 0;
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn enumerate_extensions(
    layer: *const c_char,
    capacity: u32,
    count: *mut u32,
    props: *mut xr::ExtensionProperties,
) -> xr::Result {
    crate::traced!("xrEnumerateInstanceExtensionProperties", [layer, capacity, count, props], || {
        crate::needs!(count);
        let exts = extensions();
        if !layer.is_null() {
            return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
        }
        *count = exts.len() as u32;
        if capacity == 0 {
            return xr::Result::SUCCESS;
        }
        if (capacity as usize) < exts.len() {
            return xr::Result::ERROR_SIZE_INSUFFICIENT;
        }
        crate::needs!(props);
        for (i, (name, ver)) in exts.iter().enumerate() {
            let p = &mut *props.add(i);
            write_str(&mut p.extension_name, name);
            p.extension_version = *ver;
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn create_instance(
    info: *const xr::InstanceCreateInfo,
    out: *mut xr::Instance,
) -> xr::Result {
    crate::traced!("xrCreateInstance", [info, out], || {
        crate::needs!(info, out);
        crate::log::panics();
        // The control API runs where the headset does (xrmimic-server's, with XRMIMIC_SERVER).
        if !crate::remote::wanted() {
            crate::control::start_once();
        }
        let info = &*info;
        let app = read_str(&info.application_info.application_name);
        let engine = read_str(&info.application_info.engine_name);
        let supported = extensions();
        let mut exts = Vec::new();
        for i in 0..info.enabled_extension_count as usize {
            crate::needs!(info.enabled_extension_names, *info.enabled_extension_names.add(i));
            let e = CStr::from_ptr(*info.enabled_extension_names.add(i)).to_string_lossy().into_owned();
            if !supported.iter().any(|(n, _)| *n == e) {
                xlog!("xrCreateInstance: app wants unsupported extension {e}");
                return xr::Result::ERROR_EXTENSION_NOT_PRESENT;
            }
            exts.push(e);
        }
        xlog!(
            "xrCreateInstance: app '{app}' engine '{engine}' api {} extensions {exts:?}",
            info.application_info.api_version
        );
        let api = info.application_info.api_version;
        if api.major() != 1 || api.minor() > 1 {
            return xr::Result::ERROR_API_VERSION_UNSUPPORTED;
        }
        let mut rt = rt();
        let h = rt.new_handle();
        rt.instances.insert(
            h,
            InstanceData {
                events: VecDeque::new(),
                app_name: app,
                api_version: api,
                engine,
                extensions: exts,
                requirements_asked: false,
                suggested: HashMap::new(),
                dpad: HashMap::new(),
            },
        );
        *out = xr::Instance::from_raw(h);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn destroy_instance(instance: xr::Instance) -> xr::Result {
    crate::traced!("xrDestroyInstance", [instance], || {
        let mut rt = rt();
        if !rt.instances.contains_key(&instance.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let stops = rt.drop_instance(instance.into_raw());
        drop(rt);
        stop_headsets(stops);
        for (name, n) in crate::log::counts() {
            xlog!("  calls {name}: {n}");
        }
        xr::Result::SUCCESS
    })
}

/// The rest of ending sessions, outside the runtime lock.
fn stop_headsets(stops: impl IntoIterator<Item = Stop>) {
    for stop in stops {
        stop();
        // A script sees its session end and writes its report before the app goes on (and exits).
        crate::script::session_destroyed();
    }
}

pub unsafe extern "system" fn instance_properties(
    instance: xr::Instance,
    props: *mut xr::InstanceProperties,
) -> xr::Result {
    crate::traced!("xrGetInstanceProperties", [instance, props], || {
        crate::needs!(props);
        if !rt().instances.contains_key(&instance.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        (*props).runtime_version = xr::Version::new(0, 1, 0);
        write_str(&mut (*props).runtime_name, "XRMimic");
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn poll_event(instance: xr::Instance, buf: *mut xr::EventDataBuffer) -> xr::Result {
    crate::traced!("xrPollEvent", [instance, buf], || {
        crate::needs!(buf);
        let mut rt = rt();
        // A closed window asks the running session to stop, and ends one in standby.
        let closing: Vec<u64> = rt
            .sessions
            .iter()
            .filter(|(_, s)| {
                s.instance == instance.into_raw()
                    && (s.running || s.state == xr::SessionState::IDLE)
                    && !s.exit_requested
                    && s.headset.close_requested()
            })
            .map(|(k, _)| *k)
            .collect();
        for s in closing {
            xlog!("window closed: stopping session {s}");
            let sd = rt.sessions.get_mut(&s).unwrap();
            sd.exit_requested = true;
            if sd.running {
                walk_to(&mut rt, s, xr::SessionState::STOPPING);
            } else {
                rt.set_state(s, xr::SessionState::EXITING);
            }
        }
        // Controllers put down or picked up: the interaction profile follows.
        let mine: Vec<u64> =
            rt.sessions.iter().filter(|(_, s)| s.instance == instance.into_raw()).map(|(k, _)| *k).collect();
        let device = headset::device();
        let play_area = device.play_area;
        for s in mine {
            crate::input::refresh_profile(&mut rt, s, false);
            refresh_state(&mut rt, s);
            // The next frame handed out is the first one located from where a
            // recenter put the spaces (one xrWaitFrame may be asleep for it).
            let sd = &rt.sessions[&s];
            let (user, period) = (sd.headset.user(), sd.headset.period_ns());
            let last = sd.users.back().map_or(sd.last_wake + period, |(time, _)| *time);
            tell_origins(&mut rt, s, &user, last + period);
            // The Device tab changed the field of view: so did the visibility mask.
            let masks = session_has_extension(&rt, s, "XR_KHR_visibility_mask");
            let sd = rt.sessions.get_mut(&s).unwrap();
            let fov = [device.fov(0), device.fov(1)];
            if sd.mask_fov != fov {
                sd.mask_fov = fov;
                let instance = sd.instance;
                if masks {
                    for view in 0..2 {
                        rt.push_event(instance, Event::VisibilityMaskChanged { session: s, view });
                    }
                }
            }
            // The Device tab changed the play area: STAGE's bounds change.
            let sd = rt.sessions.get_mut(&s).unwrap();
            if sd.stage_bounds != play_area {
                sd.stage_bounds = play_area;
                let (instance, time) = (sd.instance, sd.headset.now());
                let space = xr::ReferenceSpaceType::STAGE;
                rt.push_event(instance, Event::SpaceChanged { session: s, space, time, previous: Pose::IDENTITY });
            }
        }
        let Some(inst) = rt.instances.get_mut(&instance.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        let Some(e) = inst.events.pop_front() else {
            return xr::Result::EVENT_UNAVAILABLE;
        };
        match e {
            Event::SessionState { session, state, time } => {
                (buf as *mut xr::EventDataSessionStateChanged).write(xr::EventDataSessionStateChanged {
                    ty: xr::EventDataSessionStateChanged::TYPE,
                    next: std::ptr::null(),
                    session: xr::Session::from_raw(session),
                    state,
                    time: xr::Time::from_nanos(time),
                });
                xlog!("event: session {session} state {state:?}");
            }
            Event::ProfileChanged { session } => {
                (buf as *mut xr::EventDataInteractionProfileChanged).write(
                    xr::EventDataInteractionProfileChanged {
                        ty: xr::EventDataInteractionProfileChanged::TYPE,
                        next: std::ptr::null(),
                        session: xr::Session::from_raw(session),
                    },
                );
                xlog!("event: interaction profile changed");
            }
            Event::SpaceChanged { session, space, time, previous } => {
                (buf as *mut xr::EventDataReferenceSpaceChangePending).write(xr::EventDataReferenceSpaceChangePending {
                    ty: xr::EventDataReferenceSpaceChangePending::TYPE,
                    next: std::ptr::null(),
                    session: xr::Session::from_raw(session),
                    reference_space_type: space,
                    change_time: xr::Time::from_nanos(time),
                    pose_valid: xr::TRUE,
                    pose_in_previous_space: to_xr(&previous),
                });
                xlog!("event: reference space {space:?} changes");
            }
            Event::UserPresence { session, present } => {
                (buf as *mut xr::EventDataUserPresenceChangedEXT).write(xr::EventDataUserPresenceChangedEXT {
                    ty: xr::EventDataUserPresenceChangedEXT::TYPE,
                    next: std::ptr::null(),
                    session: xr::Session::from_raw(session),
                    is_user_present: present.into(),
                });
                xlog!("event: user {}", if present { "present" } else { "not present" });
            }
            Event::VisibilityMaskChanged { session, view } => {
                (buf as *mut xr::EventDataVisibilityMaskChangedKHR).write(xr::EventDataVisibilityMaskChangedKHR {
                    ty: xr::EventDataVisibilityMaskChangedKHR::TYPE,
                    next: std::ptr::null(),
                    session: xr::Session::from_raw(session),
                    view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
                    view_index: view,
                });
                xlog!("event: visibility mask of view {view} changed");
            }
        }
        xr::Result::SUCCESS
    })
}

/// XR_EXT_user_presence: the instance enabled it.
fn has_user_presence(rt: &Runtime, instance: u64) -> bool {
    rt.instances.get(&instance).is_some_and(|i| i.extensions.iter().any(|e| e == "XR_EXT_user_presence"))
}

/// Take a running session to state `to` through the states between, each with
/// its event (a session is stopped from SYNCHRONIZED).
fn walk_to(rt: &mut Runtime, h: u64, to: xr::SessionState) {
    use xr::SessionState as S;
    let Some(s) = rt.sessions.get(&h) else { return };
    if !matches!(s.state, S::READY | S::SYNCHRONIZED | S::VISIBLE | S::FOCUSED) {
        return;
    }
    // READY, SYNCHRONIZED, VISIBLE and FOCUSED are 2, 3, 4 and 5.
    let mut at = s.state.into_raw();
    let last = if to == S::STOPPING { S::SYNCHRONIZED } else { to }.into_raw();
    while at != last {
        at += (last - at).signum();
        rt.set_state(h, S::from_raw(at));
    }
    rt.set_state(h, to);
}

/// The state follows the user and the headset. The user took the headset off
/// or put it back on: a running session hears of it
/// (XrEventDataUserPresenceChangedEXT, if the app enabled
/// XR_EXT_user_presence), and loses focus while the headset is off (FOCUSED
/// to VISIBLE: the app still renders, as when a real headset's proximity
/// sensor sees no face), regaining it when it is back on. The control API may
/// hold the session further back (SessionLimit), down to standby: stopped,
/// and READY again only once that is lifted.
fn refresh_state(rt: &mut Runtime, h: u64) {
    use xr::SessionState as S;
    let Some(s) = rt.sessions.get(&h) else { return };
    if s.exit_requested || matches!(s.state, S::STOPPING | S::EXITING | S::LOSS_PENDING) {
        return;
    }
    let (instance, user) = (s.instance, s.headset.user());
    if user.session_limit == SessionLimit::LossPending {
        rt.set_state(h, S::LOSS_PENDING);
        return;
    }
    if !s.running {
        if user.session_limit != SessionLimit::Idle {
            rt.set_state(h, S::READY);
        }
        return;
    }
    // Its first frame has not ended yet (xrEndFrame).
    if s.state == S::READY {
        return;
    }
    let present = user.user_present;
    if s.presence != Some(present) {
        rt.sessions.get_mut(&h).unwrap().presence = Some(present);
        xlog!("the user {} the headset", if present { "put on" } else { "took off" });
        if has_user_presence(rt, instance) {
            rt.push_event(instance, Event::UserPresence { session: h, present });
        }
    }
    let to = match user.session_limit {
        SessionLimit::Focused if present => S::FOCUSED,
        SessionLimit::Focused | SessionLimit::Visible => S::VISIBLE,
        SessionLimit::Synchronized => S::SYNCHRONIZED,
        SessionLimit::Idle | SessionLimit::LossPending => S::STOPPING,
    };
    walk_to(rt, h, to);
}

/// The control API holds the newest session back (or lifts that): `limits` one
/// after the other, each acted on here and now, with the app kept out until
/// the last. More than one is a restart, and needs a session to stop.
pub fn limit_session(control: &dyn headset::HeadsetControl, limits: &[SessionLimit]) -> Result<(), String> {
    use xr::SessionState as S;
    let mut rt = rt();
    let newest = rt.sessions.keys().max().copied();
    let stoppable = newest.is_some_and(|h| {
        let s = &rt.sessions[&h];
        !s.exit_requested && matches!(s.state, S::SYNCHRONIZED | S::VISIBLE | S::FOCUSED | S::STOPPING)
    });
    if limits.len() > 1 && !stoppable {
        return Err("session: RESTART wants a running session that has ended its first frame and was not asked to exit, in this process (not in xrmimic-server)".into());
    }
    for limit in limits {
        control.limit_session(*limit);
        if let Some(h) = newest {
            refresh_state(&mut rt, h);
        }
    }
    Ok(())
}

/// The user recentered: the app hears that LOCAL, LOCAL_FLOOR or STAGE start
/// elsewhere from display time `time` on. Returns the user from before that,
/// for a frame shown earlier.
fn tell_origins(rt: &mut Runtime, h: u64, user: &SimState, time: i64) -> Option<SimState> {
    let floor = session_has_local_floor(rt, h);
    let s = rt.sessions.get_mut(&h)?;
    let instance = s.instance;
    let before = std::mem::replace(&mut s.told, user.clone());
    let spaces = [
        (xr::ReferenceSpaceType::LOCAL, before.local, user.local, true),
        (xr::ReferenceSpaceType::LOCAL_FLOOR, before.local, user.local, floor),
        (xr::ReferenceSpaceType::STAGE, before.stage, user.stage, true),
    ];
    for (space, was, now, known) in spaces {
        if known && was != now {
            let previous = Pose::relative(&was.pose, &now.pose);
            rt.push_event(instance, Event::SpaceChanged { session: h, space, time, previous });
        }
    }
    // A recenter always moves LOCAL, with or without STAGE.
    (before.local != user.local).then_some(before)
}

pub unsafe extern "system" fn result_to_string(
    _instance: xr::Instance,
    value: xr::Result,
    buffer: *mut c_char,
) -> xr::Result {
    crate::traced!("xrResultToString", [_instance, value, buffer], || {
        crate::needs!(buffer);
        let s = format!("{value:?}");
        let s = if s.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
            format!("XR_UNKNOWN_{}_{s}", if value.into_raw() < 0 { "FAILURE" } else { "SUCCESS" })
        } else {
            format!("XR_{s}")
        };
        write_str(&mut *(buffer as *mut [c_char; xr::MAX_RESULT_STRING_SIZE]), &s);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn structure_type_to_string(
    _instance: xr::Instance,
    value: xr::StructureType,
    buffer: *mut c_char,
) -> xr::Result {
    crate::traced!("xrStructureTypeToString", [_instance, value, buffer], || {
        crate::needs!(buffer);
        let s = format!("XR_TYPE_{value:?}");
        write_str(&mut *(buffer as *mut [c_char; xr::MAX_STRUCTURE_NAME_SIZE]), &s);
        xr::Result::SUCCESS
    })
}

// ---------------------------------------------------------------- system

pub unsafe extern "system" fn get_system(
    instance: xr::Instance,
    info: *const xr::SystemGetInfo,
    out: *mut xr::SystemId,
) -> xr::Result {
    crate::traced!("xrGetSystem", [instance, info, out], || {
        crate::needs!(info, out);
        if !rt().instances.contains_key(&instance.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        if (*info).form_factor != xr::FormFactor::HEAD_MOUNTED_DISPLAY {
            return xr::Result::ERROR_FORM_FACTOR_UNSUPPORTED;
        }
        if !headset::device().headset {
            // (An app may poll for one.)
            if crate::log::hit("no-headset") {
                xlog!("xrGetSystem: no headset, the device settings have headset=0");
            }
            return xr::Result::ERROR_FORM_FACTOR_UNAVAILABLE;
        }
        *out = xr::SystemId::from_raw(SYSTEM_ID);
        xr::Result::SUCCESS
    })
}

pub fn check_system(instance: xr::Instance, system: xr::SystemId) -> Option<xr::Result> {
    if !rt().instances.contains_key(&instance.into_raw()) {
        return Some(xr::Result::ERROR_HANDLE_INVALID);
    }
    if system.into_raw() != SYSTEM_ID {
        return Some(xr::Result::ERROR_SYSTEM_INVALID);
    }
    None
}

/// [`check_system`] for the calls that tell an app what its graphics API
/// needs: xrCreateSession wants one made first.
pub fn check_requirements(instance: xr::Instance, system: xr::SystemId) -> Option<xr::Result> {
    let e = check_system(instance, system);
    if e.is_none() {
        if let Some(i) = rt().instances.get_mut(&instance.into_raw()) {
            i.requirements_asked = true;
        }
    }
    e
}

/// Composition layers a frame may have.
const MAX_LAYERS: u32 = 16;

pub unsafe extern "system" fn system_properties(
    instance: xr::Instance,
    system: xr::SystemId,
    props: *mut xr::SystemProperties,
) -> xr::Result {
    crate::traced!("xrGetSystemProperties", [instance, system, props], || {
        crate::needs!(props);
        if let Some(e) = check_system(instance, system) {
            return e;
        }
        let d = headset::device();
        let p = &mut *props;
        p.system_id = system;
        p.vendor_id = d.vendor_id;
        write_str(&mut p.system_name, &d.name);
        p.graphics_properties = xr::SystemGraphicsProperties {
            max_swapchain_image_width: d.max_eye_width * 2,
            max_swapchain_image_height: d.max_eye_height,
            max_layer_count: MAX_LAYERS,
        };
        p.tracking_properties =
            xr::SystemTrackingProperties { orientation_tracking: xr::TRUE, position_tracking: xr::TRUE };
        // XR_EXT_hand_tracking: hands are tracked when the extension is offered.
        let ht = find_in_chain(p.next as *const _, xr::StructureType::SYSTEM_HAND_TRACKING_PROPERTIES_EXT)
            as *mut xr::SystemHandTrackingPropertiesEXT;
        if !ht.is_null() {
            (*ht).supports_hand_tracking = d.extensions.iter().any(|e| e == "XR_EXT_hand_tracking").into();
        }
        // XR_EXT_user_presence: the headset knows when it is worn (the window's
        // Take off / Put on, the P key, POST /v1/presence).
        let up = find_in_chain(p.next as *const _, xr::StructureType::SYSTEM_USER_PRESENCE_PROPERTIES_EXT)
            as *mut xr::SystemUserPresencePropertiesEXT;
        if !up.is_null() {
            (*up).supports_user_presence = xr::TRUE;
        }
        // XR_EXT_eye_gaze_interaction: the eyes are tracked when the app enabled it.
        let eg = find_in_chain(p.next as *const _, xr::StructureType::SYSTEM_EYE_GAZE_INTERACTION_PROPERTIES_EXT)
            as *mut xr::SystemEyeGazeInteractionPropertiesEXT;
        if !eg.is_null() {
            (*eg).supports_eye_gaze_interaction = crate::input::has_eye_gaze(&rt(), instance.into_raw()).into();
        }
        xr::Result::SUCCESS
    })
}

/// XR_VARJO_quad_views: the instance enabled it (the device offers it then).
fn has_quad_views(rt: &Runtime, instance: u64) -> bool {
    rt.instances.get(&instance).is_some_and(|i| i.extensions.iter().any(|e| e == "XR_VARJO_quad_views"))
}

/// The views of a view configuration this instance may use, or None if it
/// may not: stereo, and with XR_VARJO_quad_views the quad configuration.
fn view_count(rt: &Runtime, instance: u64, ty: xr::ViewConfigurationType) -> Option<usize> {
    match ty {
        xr::ViewConfigurationType::PRIMARY_STEREO => Some(2),
        xr::ViewConfigurationType::PRIMARY_QUAD_VARJO if has_quad_views(rt, instance) => Some(4),
        _ => None,
    }
}

/// View `v` of a view configuration: the eye it belongs to, and its field
/// of view (views 2 and 3 of the quad configuration are the focus views:
/// the eye's own pose, the middle of its field of view).
pub fn view_fov(device: &xrmimic_core::device::DeviceProfile, v: usize) -> Fov {
    let f = device.fov(v % 2);
    if v >= 2 {
        xrmimic_core::math::focus_fov(f)
    } else {
        f
    }
}

pub unsafe extern "system" fn enumerate_view_configurations(
    instance: xr::Instance,
    system: xr::SystemId,
    capacity: u32,
    count: *mut u32,
    out: *mut xr::ViewConfigurationType,
) -> xr::Result {
    crate::traced!("xrEnumerateViewConfigurations", [instance, system, capacity, count, out], || {
        if let Some(e) = check_system(instance, system) {
            return e;
        }
        if has_quad_views(&rt(), instance.into_raw()) {
            fill(capacity, count, out, &[xr::ViewConfigurationType::PRIMARY_STEREO, xr::ViewConfigurationType::PRIMARY_QUAD_VARJO])
        } else {
            fill(capacity, count, out, &[xr::ViewConfigurationType::PRIMARY_STEREO])
        }
    })
}

pub unsafe extern "system" fn view_configuration_properties(
    instance: xr::Instance,
    system: xr::SystemId,
    ty: xr::ViewConfigurationType,
    props: *mut xr::ViewConfigurationProperties,
) -> xr::Result {
    crate::traced!("xrGetViewConfigurationProperties", [instance, system, ty, props], || {
        crate::needs!(props);
        if let Some(e) = check_system(instance, system) {
            return e;
        }
        if view_count(&rt(), instance.into_raw(), ty).is_none() {
            return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
        }
        (*props).view_configuration_type = ty;
        (*props).fov_mutable = xr::FALSE;
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn enumerate_views(
    instance: xr::Instance,
    system: xr::SystemId,
    ty: xr::ViewConfigurationType,
    capacity: u32,
    count: *mut u32,
    out: *mut xr::ViewConfigurationView,
) -> xr::Result {
    crate::traced!("xrEnumerateViewConfigurationViews", [instance, system, ty, capacity, count, out], || {
        crate::needs!(count);
        if let Some(e) = check_system(instance, system) {
            return e;
        }
        let Some(n) = view_count(&rt(), instance.into_raw(), ty) else {
            return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
        };
        *count = n as u32;
        if capacity == 0 {
            return xr::Result::SUCCESS;
        }
        if (capacity as usize) < n {
            return xr::Result::ERROR_SIZE_INSUFFICIENT;
        }
        crate::needs!(out);
        let d = headset::device();
        let epic = rt()
            .instances
            .get(&instance.into_raw())
            .is_some_and(|i| i.extensions.iter().any(|e| e == "XR_EPIC_view_configuration_fov"));
        for i in 0..n {
            let v = &mut *out.add(i);
            // Focus views: twice the context views' pixels per tangent over
            // FOCUS_SCALE of their span.
            let size = |s: u32| {
                if i >= 2 {
                    ((s as f32 * 2.0 * xrmimic_core::math::FOCUS_SCALE).round() as u32).max(1)
                } else {
                    s
                }
            };
            v.recommended_image_rect_width = size(d.eye_width);
            v.recommended_image_rect_height = size(d.eye_height);
            v.max_image_rect_width = d.max_eye_width;
            v.max_image_rect_height = d.max_eye_height;
            v.recommended_swapchain_sample_count = 1;
            v.max_swapchain_sample_count = 4;
            // XR_EPIC_view_configuration_fov: the device's field of view (it
            // cannot change, so the most it allows is the same).
            let f = find_in_chain(v.next as *const _, xr::StructureType::VIEW_CONFIGURATION_VIEW_FOV_EPIC)
                as *mut xr::ViewConfigurationViewFovEPIC;
            if epic && !f.is_null() {
                (*f).recommended_fov = fov_xr(view_fov(&d, i));
                (*f).max_mutable_fov = fov_xr(view_fov(&d, i));
            }
        }
        xr::Result::SUCCESS
    })
}

/// The environment blend modes the headset offers, preferred first.
const BLEND_MODES: [xr::EnvironmentBlendMode; 3] = [
    xr::EnvironmentBlendMode::OPAQUE,
    xr::EnvironmentBlendMode::ALPHA_BLEND,
    xr::EnvironmentBlendMode::ADDITIVE,
];

pub unsafe extern "system" fn enumerate_blend_modes(
    instance: xr::Instance,
    system: xr::SystemId,
    ty: xr::ViewConfigurationType,
    capacity: u32,
    count: *mut u32,
    out: *mut xr::EnvironmentBlendMode,
) -> xr::Result {
    crate::traced!("xrEnumerateEnvironmentBlendModes", [instance, system, ty, capacity, count, out], || {
        if let Some(e) = check_system(instance, system) {
            return e;
        }
        if view_count(&rt(), instance.into_raw(), ty).is_none() {
            return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
        }
        // Opaque first (the default), then the passthrough modes: the window
        // draws a simulated real world behind such frames.
        fill(capacity, count, out, &BLEND_MODES)
    })
}

// ---------------------------------------------------------------- session

pub unsafe extern "system" fn create_session(
    instance: xr::Instance,
    info: *const xr::SessionCreateInfo,
    out: *mut xr::Session,
) -> xr::Result {
    crate::traced!("xrCreateSession", [instance, info, out], || {
        crate::needs!(info, out);
        if let Some(e) = check_system(instance, (*info).system_id) {
            return e;
        }
        if !rt().instances.get(&instance.into_raw()).is_some_and(|i| i.requirements_asked) {
            return xr::Result::ERROR_GRAPHICS_REQUIREMENTS_CALL_MISSING;
        }
        let target = LocalHeadset::frame_target();
        #[allow(unused_mut)] // changed below on Windows only
        let mut gfx = match SessionGfx::from_session_create((*info).next, target.clone()) {
            Ok(g) => g,
            Err(e) => return e,
        };
        let mut rt = rt();
        #[cfg(windows)]
        {
            gfx.srgb_as_unorm =
                rt.instances.get(&instance.into_raw()).is_some_and(|i| i.engine == "Chromium");
        }
        // Depth upside down relative to colour: Unity's URP sends it so on
        // D3D11 whenever it renders through an intermediate texture, so Unity
        // starts flipped; the window then checks the pictures and turns it
        // over if they disagree (crate::depthwatch, Windows).
        // XRMIMIC_DEPTH_FLIP=0 or 1 fixes it for any app (no checking);
        // "detect" starts upright and checks.
        let unity = rt.instances.get(&instance.into_raw()).is_some_and(|i| i.engine == "Unity");
        let (flip, auto) = match std::env::var("XRMIMIC_DEPTH_FLIP").as_deref() {
            Ok("1") => (true, false),
            Ok("0") => (false, false),
            Ok("detect") => (false, true),
            _ => (unity, true),
        };
        xlog!(
            "depth images read {}{}",
            if flip { "upside down" } else { "upright" },
            if auto { ", checked against the colour" } else { " (XRMIMIC_DEPTH_FLIP)" }
        );
        let options = HeadsetOptions {
            app_name: rt.instances.get(&instance.into_raw()).map(|i| i.app_name.clone()).unwrap_or_default(),
            // XRMIMIC_HANDS=1: start with tracked hands instead of controllers.
            hands: std::env::var("XRMIMIC_HANDS").is_ok_and(|v| v == "1"),
            depth_flip: flip,
            depth_flip_auto: auto,
        };
        // (Where the last session's time got to, if that ran ahead.)
        let now = time::to_xr(time::now_ns());
        // The headset: in this process, or in xrmimic-server (XRMIMIC_SERVER).
        let remote = crate::remote::connection();
        // Asked for the server but cannot reach it: fail rather than quietly
        // run the headset here.
        if remote.is_none() && crate::remote::wanted() {
            return xr::Result::ERROR_RUNTIME_FAILURE;
        }
        let in_process = remote.is_none();
        let headset: Box<dyn headset::Headset> = match remote {
            Some(conn) => match crate::remote::RemoteHeadset::start(conn, target, gfx.adapter(), options) {
                Ok(h) => Box::new(h),
                Err(e) => {
                    xlog!("xrmimic-server refused the session: {e}");
                    return xr::Result::ERROR_RUNTIME_FAILURE;
                }
            },
            None => Box::new(LocalHeadset::start(target, gfx.adapter(), options, &headset::OWN_APP, now)),
        };
        let hz = 1e9 / headset.period_ns() as f64;
        let user = headset.user();
        let h = rt.new_handle();
        rt.sessions.insert(
            h,
            SessionData {
                instance: instance.into_raw(),
                state: xr::SessionState::UNKNOWN,
                running: false,
                exit_requested: false,
                gfx,
                headset,
                last_wake: now,
                frame_begun: false,
                waits: VecDeque::new(),
                frame_started: 0,
                users: VecDeque::new(),
                told: user,
                stats: Default::default(),
                frames_ended: 0,
                frames_shown: 0,
                attached_sets: Vec::new(),
                profile: 0,
                hands: false,
                snapshot: Default::default(),
                active_sets: Vec::new(),
                suppressed: Default::default(),
                dpad: HashMap::new(),
                presence: None,
                stage_bounds: headset::device().play_area,
                mask_fov: [0, 1].map(|eye| headset::device().fov(eye)),
                view_count: 2,
            },
        );
        if in_process {
            crate::control::register(h, std::sync::Arc::new(crate::control::InProcessSession(h)));
        }
        xlog!("session {h} created ({hz:.0} Hz)");
        rt.set_state(h, xr::SessionState::IDLE);
        refresh_state(&mut rt, h);
        *out = xr::Session::from_raw(h);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn destroy_session(session: xr::Session) -> xr::Result {
    crate::traced!("xrDestroySession", [session], || {
        // (The runtime is let go of at the end of this statement.)
        let stop = rt().drop_session(session.into_raw());
        let Some(stop) = stop else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        stop_headsets([stop]);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn begin_session(session: xr::Session, info: *const xr::SessionBeginInfo) -> xr::Result {
    crate::traced!("xrBeginSession", [session, info], || {
        crate::needs!(info);
        let mut rt = rt();
        let h = session.into_raw();
        let Some(s) = rt.sessions.get_mut(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if s.running {
            return xr::Result::ERROR_SESSION_RUNNING;
        }
        if s.state != xr::SessionState::READY {
            return xr::Result::ERROR_SESSION_NOT_READY;
        }
        let instance = s.instance;
        let Some(n) = view_count(&rt, instance, (*info).primary_view_configuration_type) else {
            return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
        };
        let s = rt.sessions.get_mut(&h).unwrap();
        s.view_count = n;
        if n == 4 {
            xlog!("session {h} begins with quad views (XR_VARJO_quad_views)");
        }
        // SYNCHRONIZED and what follows come with the first frame (xrEndFrame).
        s.running = true;
        s.waits.clear();
        s.frame_begun = false;
        s.headset.report_state(crate::control::state_name(s.state), true);
        let present = s.headset.user().user_present;
        s.presence = Some(present);
        let instance = s.instance;
        // XR_EXT_user_presence: queued at every xrBeginSession, present or not.
        if has_user_presence(&rt, instance) {
            rt.push_event(instance, Event::UserPresence { session: h, present });
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn end_session(session: xr::Session) -> xr::Result {
    crate::traced!("xrEndSession", [session], || {
        let mut rt = rt();
        let h = session.into_raw();
        let Some(s) = rt.sessions.get_mut(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if !s.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        if s.state != xr::SessionState::STOPPING {
            return xr::Result::ERROR_SESSION_NOT_STOPPING;
        }
        s.running = false;
        s.presence = None;
        s.users.clear();
        let exit = s.exit_requested;
        FRAME_BEGUN.notify_all();
        rt.set_state(h, xr::SessionState::IDLE);
        if exit {
            rt.set_state(h, xr::SessionState::EXITING);
        } else {
            // READY again, unless the headset is in standby.
            refresh_state(&mut rt, h);
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn request_exit_session(session: xr::Session) -> xr::Result {
    crate::traced!("xrRequestExitSession", [session], || {
        let mut rt = rt();
        let h = session.into_raw();
        let Some(s) = rt.sessions.get_mut(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if !s.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        s.exit_requested = true;
        walk_to(&mut rt, h, xr::SessionState::STOPPING);
        xr::Result::SUCCESS
    })
}

// ---------------------------------------------------------------- spaces

fn session_has_extension(rt: &Runtime, session: u64, name: &str) -> bool {
    rt.sessions
        .get(&session)
        .and_then(|s| rt.instances.get(&s.instance))
        .is_some_and(|i| i.extensions.iter().any(|e| e == name))
}

/// LOCAL_FLOOR: XR_EXT_local_floor, core since OpenXR 1.1.
fn session_has_local_floor(rt: &Runtime, session: u64) -> bool {
    let core = rt.sessions.get(&session).and_then(|s| rt.instances.get(&s.instance)).is_some_and(|i| i.api_version.minor() >= 1);
    core || session_has_extension(rt, session, "XR_EXT_local_floor")
}

/// XR_MSFT_unbounded_reference_space: UNBOUNDED_MSFT, world-locked and
/// gravity-aligned, with its origin where the head started, whatever is
/// recentered (Windows Mixed Reality and Unity's XROrigin place it at head
/// height too). No bounds.
fn session_has_unbounded(rt: &Runtime, session: u64) -> bool {
    session_has_extension(rt, session, "XR_MSFT_unbounded_reference_space")
}

pub unsafe extern "system" fn enumerate_reference_spaces(
    session: xr::Session,
    capacity: u32,
    count: *mut u32,
    out: *mut xr::ReferenceSpaceType,
) -> xr::Result {
    crate::traced!("xrEnumerateReferenceSpaces", [session, capacity, count, out], || {
        let rt = rt();
        if !rt.sessions.contains_key(&session.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let mut v = vec![
            xr::ReferenceSpaceType::VIEW,
            xr::ReferenceSpaceType::LOCAL,
            xr::ReferenceSpaceType::STAGE,
        ];
        if session_has_local_floor(&rt, session.into_raw()) {
            v.push(xr::ReferenceSpaceType::LOCAL_FLOOR);
        }
        if session_has_unbounded(&rt, session.into_raw()) {
            v.push(xr::ReferenceSpaceType::UNBOUNDED_MSFT);
        }
        drop(rt);
        fill(capacity, count, out, &v)
    })
}

pub unsafe extern "system" fn create_reference_space(
    session: xr::Session,
    info: *const xr::ReferenceSpaceCreateInfo,
    out: *mut xr::Space,
) -> xr::Result {
    crate::traced!("xrCreateReferenceSpace", [session, info, out], || {
        crate::needs!(info, out);
        let mut rt = rt();
        let h = session.into_raw();
        if !rt.sessions.contains_key(&h) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let ty = (*info).reference_space_type;
        let ok = matches!(
            ty,
            xr::ReferenceSpaceType::VIEW | xr::ReferenceSpaceType::LOCAL | xr::ReferenceSpaceType::STAGE
        ) || (ty == xr::ReferenceSpaceType::LOCAL_FLOOR && session_has_local_floor(&rt, h))
            || (ty == xr::ReferenceSpaceType::UNBOUNDED_MSFT && session_has_unbounded(&rt, h));
        xlog!("xrCreateReferenceSpace {ty:?}{}", if ok { "" } else { " (unsupported)" });
        if !ok {
            return xr::Result::ERROR_REFERENCE_SPACE_UNSUPPORTED;
        }
        if !pose_ok(&(*info).pose_in_reference_space) {
            return xr::Result::ERROR_POSE_INVALID;
        }
        let id = rt.new_handle();
        rt.spaces.insert(
            id,
            SpaceData {
                session: h,
                kind: SpaceKind::Reference(ty),
                offset: from_xr(&(*info).pose_in_reference_space),
            },
        );
        *out = xr::Space::from_raw(id);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn reference_space_bounds(
    session: xr::Session,
    ty: xr::ReferenceSpaceType,
    bounds: *mut xr::Extent2Df,
) -> xr::Result {
    crate::traced!("xrGetReferenceSpaceBoundsRect", [session, ty, bounds], || {
        crate::needs!(bounds);
        // The play area as the session was last told it: a change reaches it
        // with a reference space change event, polled with the others.
        let Some([w, d]) = rt().sessions.get(&session.into_raw()).map(|s| s.stage_bounds) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if ty == xr::ReferenceSpaceType::STAGE && w > 0.0 && d > 0.0 {
            *bounds = xr::Extent2Df { width: w, height: d };
            xr::Result::SUCCESS
        } else {
            *bounds = xr::Extent2Df { width: 0.0, height: 0.0 };
            xr::Result::SPACE_BOUNDS_UNAVAILABLE
        }
    })
}

/// Pose of a space's origin in STAGE space at `time`, or None if it is not
/// tracked then.
pub fn space_pose(rt: &Runtime, space: u64, time: xr::Time) -> Option<Pose> {
    let session = rt.sessions.get(&rt.spaces.get(&space)?.session)?;
    space_pose_of(rt, space, &session.user_at(time.as_nanos()))
}

/// The same with the user as `sim`.
fn space_pose_of(rt: &Runtime, space: u64, sim: &SimState) -> Option<Pose> {
    let sp = rt.spaces.get(&space)?;
    let session = rt.sessions.get(&sp.session)?;
    let base = match sp.kind {
        SpaceKind::Reference(xr::ReferenceSpaceType::VIEW) => sim.head_pose(),
        SpaceKind::Reference(xr::ReferenceSpaceType::LOCAL) => sim.local_space_pose(sim.eye_height_m),
        SpaceKind::Reference(xr::ReferenceSpaceType::LOCAL_FLOOR) => sim.local_floor_pose(),
        SpaceKind::Reference(xr::ReferenceSpaceType::UNBOUNDED_MSFT) => sim.unbounded_space_pose(),
        SpaceKind::Reference(_) => Pose::IDENTITY, // STAGE: the floor
        SpaceKind::Action { action, subaction } => {
            crate::input::action_pose(rt, session, sim, action, subaction)?
        }
    };
    Some(base.compose(&sp.offset))
}

/// Where `space` is in `base` at `time`: tracked, or no flags and the identity.
fn locate(rt: &Runtime, space: u64, base: u64, time: xr::Time) -> (xr::SpaceLocationFlags, xr::Posef) {
    let poses = || {
        // One user for both: as of now, they move between two looks.
        let user = rt.sessions.get(&rt.spaces.get(&space)?.session)?.user_at(time.as_nanos());
        Some((space_pose_of(rt, space, &user)?, space_pose_of(rt, base, &user)?))
    };
    match poses() {
        Some((s, b)) => (tracked_flags(), to_xr(&Pose::relative(&b, &s))),
        _ => (xr::SpaceLocationFlags::EMPTY, to_xr(&Pose::IDENTITY)),
    }
}

/// How fast `space` moves in `base`: what it moved between the frame at `time`
/// and the one before it. Unknown (no flags) without two frames, while either
/// is not tracked, and across a recenter, which moves the spaces, not the user.
fn velocity(rt: &Runtime, space: u64, base: u64, time: xr::Time) -> xr::SpaceVelocityData {
    let known = || {
        let s = rt.sessions.get(&rt.spaces.get(&space)?.session)?;
        let i = s.frame_at(time.as_nanos()).unwrap_or(s.users.len().saturating_sub(1));
        let ((t0, before), (t1, now)) = (s.users.get(i.checked_sub(1)?)?, s.users.get(i)?);
        if (before.local, before.stage) != (now.local, now.stage) || t1 <= t0 {
            return None;
        }
        let at = |sim: &SimState| Some(Pose::relative(&space_pose_of(rt, base, sim)?, &space_pose_of(rt, space, sim)?));
        Some(at(before)?.velocity(&at(now)?, (t1 - t0) as f32 / 1e9))
    };
    let v = known();
    let vec = |v: Vec3| xr::Vector3f { x: v.x, y: v.y, z: v.z };
    let (linear, angular) = v.unwrap_or_default();
    xr::SpaceVelocityData {
        velocity_flags: match v {
            Some(_) => xr::SpaceVelocityFlags::LINEAR_VALID | xr::SpaceVelocityFlags::ANGULAR_VALID,
            None => xr::SpaceVelocityFlags::EMPTY,
        },
        linear_velocity: vec(linear),
        angular_velocity: vec(angular),
    }
}

/// The space follows the eye gaze (XR_EXT_eye_gaze_interaction) right now.
fn is_gaze_space(rt: &Runtime, space: u64) -> bool {
    let Some(sp) = rt.spaces.get(&space) else { return false };
    let SpaceKind::Action { action, subaction } = sp.kind else { return false };
    rt.sessions.get(&sp.session).and_then(|s| crate::input::pose_source(rt, s, action, subaction))
        == Some(crate::input::PoseSource::Gaze)
}

pub unsafe extern "system" fn locate_space(
    space: xr::Space,
    base: xr::Space,
    time: xr::Time,
    loc: *mut xr::SpaceLocation,
) -> xr::Result {
    crate::traced!("xrLocateSpace", [space, base, time, loc], || {
        crate::needs!(loc);
        let rt = rt();
        let (space, base) = (space.into_raw(), base.into_raw());
        if !rt.spaces.contains_key(&space) || !rt.spaces.contains_key(&base) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        if time.as_nanos() <= 0 {
            return xr::Result::ERROR_TIME_INVALID;
        }
        let loc = &mut *loc;
        (loc.location_flags, loc.pose) = locate(&rt, space, base, time);
        // XR_EXT_eye_gaze_interaction: when the gaze was sampled; the simulated
        // eyes are where they are at the time asked for.
        let g = find_in_chain(loc.next as *const _, xr::StructureType::EYE_GAZE_SAMPLE_TIME_EXT);
        if !g.is_null() {
            let located = loc.location_flags != xr::SpaceLocationFlags::EMPTY;
            (*(g as *mut xr::EyeGazeSampleTimeEXT)).time =
                if located && is_gaze_space(&rt, space) { time } else { xr::Time::from_nanos(0) };
        }
        let v = find_in_chain(loc.next as *const _, xr::StructureType::SPACE_VELOCITY) as *mut xr::SpaceVelocity;
        if !v.is_null() {
            let d = velocity(&rt, space, base, time);
            ((*v).velocity_flags, (*v).linear_velocity, (*v).angular_velocity) =
                (d.velocity_flags, d.linear_velocity, d.angular_velocity);
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn locate_spaces(
    session: xr::Session,
    info: *const xr::SpacesLocateInfo,
    out: *mut xr::SpaceLocations,
) -> xr::Result {
    crate::traced!("xrLocateSpaces", [session, info, out], || {
        crate::needs!(info, out);
        let rt = rt();
        if !rt.sessions.contains_key(&session.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let info = &*info;
        let out = &mut *out;
        let n = info.space_count as usize;
        if n == 0 || out.location_count != info.space_count || info.spaces.is_null() || out.locations.is_null() {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        let v = find_in_chain(out.next as *const _, xr::StructureType::SPACE_VELOCITIES) as *mut xr::SpaceVelocities;
        if !v.is_null() && ((*v).velocity_count != info.space_count || (*v).velocities.is_null()) {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        let base = info.base_space.into_raw();
        let spaces = std::slice::from_raw_parts(info.spaces, n);
        if !rt.spaces.contains_key(&base) || spaces.iter().any(|s| !rt.spaces.contains_key(&s.into_raw())) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        if info.time.as_nanos() <= 0 {
            return xr::Result::ERROR_TIME_INVALID;
        }
        for (i, s) in spaces.iter().enumerate() {
            let d = &mut *out.locations.add(i);
            (d.location_flags, d.pose) = locate(&rt, s.into_raw(), base, info.time);
            if !v.is_null() {
                *(*v).velocities.add(i) = velocity(&rt, s.into_raw(), base, info.time);
            }
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn destroy_space(space: xr::Space) -> xr::Result {
    crate::traced!("xrDestroySpace", [space], || {
        if rt().spaces.remove(&space.into_raw()).is_some() {
            xr::Result::SUCCESS
        } else {
            xr::Result::ERROR_HANDLE_INVALID
        }
    })
}

// ---------------------------------------------------------------- swapchains

pub unsafe extern "system" fn enumerate_swapchain_formats(
    session: xr::Session,
    capacity: u32,
    count: *mut u32,
    out: *mut i64,
) -> xr::Result {
    crate::traced!("xrEnumerateSwapchainFormats", [session, capacity, count, out], || {
        let formats = match rt().sessions.get(&session.into_raw()) {
            Some(s) => s.gfx.swapchain_formats(),
            None => return xr::Result::ERROR_HANDLE_INVALID,
        };
        fill(capacity, count, out, &formats)
    })
}

pub unsafe extern "system" fn create_swapchain(
    session: xr::Session,
    info: *const xr::SwapchainCreateInfo,
    out: *mut xr::Swapchain,
) -> xr::Result {
    crate::traced!("xrCreateSwapchain", [session, info, out], || {
        crate::needs!(info, out);
        let mut rt = rt();
        let h = session.into_raw();
        let Some(s) = rt.sessions.get(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        match s.gfx.create_swapchain(h, &*info) {
            Ok(sc) => {
                let id = rt.new_handle();
                rt.swapchains.insert(id, sc);
                *out = xr::Swapchain::from_raw(id);
                xr::Result::SUCCESS
            }
            Err(e) => e,
        }
    })
}

pub unsafe extern "system" fn destroy_swapchain(swapchain: xr::Swapchain) -> xr::Result {
    crate::traced!("xrDestroySwapchain", [swapchain], || {
        let mut rt = rt();
        let Some(sc) = rt.swapchains.remove(&swapchain.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if let Some(s) = rt.sessions.get(&sc.session) {
            s.gfx.finish();
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn enumerate_swapchain_images(
    swapchain: xr::Swapchain,
    capacity: u32,
    count: *mut u32,
    out: *mut xr::SwapchainImageBaseHeader,
) -> xr::Result {
    crate::traced!("xrEnumerateSwapchainImages", [swapchain, capacity, count, out], || {
        crate::needs!(count);
        let rt = rt();
        let Some(sc) = rt.swapchains.get(&swapchain.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        *count = sc.images.len() as u32;
        if capacity == 0 {
            return xr::Result::SUCCESS;
        }
        if (capacity as usize) < sc.images.len() {
            return xr::Result::ERROR_SIZE_INSUFFICIENT;
        }
        crate::needs!(out);
        gfx::write_images(sc, out)
    })
}

pub unsafe extern "system" fn acquire_image(
    swapchain: xr::Swapchain,
    _info: *const xr::SwapchainImageAcquireInfo,
    index: *mut u32,
) -> xr::Result {
    crate::traced!("xrAcquireSwapchainImage", [swapchain, _info, index], || {
        crate::needs!(index);
        let mut rt = rt();
        let rt = &mut *rt;
        let Some(sc) = rt.swapchains.get_mut(&swapchain.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if sc.acquired.len() >= sc.images.len() {
            return xr::Result::ERROR_CALL_ORDER_INVALID;
        }
        if let Some(Err(e)) = rt.sessions.get(&sc.session).map(|s| s.gfx.first_use(sc)) {
            return e;
        }
        let i = sc.next_index;
        sc.next_index = (i + 1) % sc.images.len() as u32;
        sc.acquired.push_back(i);
        *index = i;
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn wait_image(
    swapchain: xr::Swapchain,
    _info: *const xr::SwapchainImageWaitInfo,
) -> xr::Result {
    crate::traced!("xrWaitSwapchainImage", [swapchain, _info], || {
        let rt = rt();
        let Some(sc) = rt.swapchains.get(&swapchain.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if sc.acquired.is_empty() {
            return xr::Result::ERROR_CALL_ORDER_INVALID;
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn release_image(
    swapchain: xr::Swapchain,
    _info: *const xr::SwapchainImageReleaseInfo,
) -> xr::Result {
    crate::traced!("xrReleaseSwapchainImage", [swapchain, _info], || {
        let mut rt = rt();
        let Some(sc) = rt.swapchains.get_mut(&swapchain.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        let Some(i) = sc.acquired.pop_front() else {
            return xr::Result::ERROR_CALL_ORDER_INVALID;
        };
        sc.last_released = Some(i);
        xr::Result::SUCCESS
    })
}

// ---------------------------------------------------------------- frames

pub unsafe extern "system" fn wait_frame(
    session: xr::Session,
    _info: *const xr::FrameWaitInfo,
    state: *mut xr::FrameState,
) -> xr::Result {
    crate::traced!("xrWaitFrame", [session, _info, state], || {
        crate::needs!(state);
        // Frames the control API holds back wait here, outside the runtime lock.
        let pass = match frame_turn(session.into_raw()).sessions.get(&session.into_raw()) {
            Some(s) if s.running => s.headset.pass_gate(),
            Some(_) => return xr::Result::ERROR_SESSION_NOT_RUNNING,
            None => return xr::Result::ERROR_HANDLE_INVALID,
        };
        pass();
        let (wake, start, period, render) = {
            let mut rt = rt();
            let Some(s) = rt.sessions.get_mut(&session.into_raw()) else {
                return xr::Result::ERROR_HANDLE_INVALID;
            };
            if !s.running {
                return xr::Result::ERROR_SESSION_NOT_RUNNING;
            }
            let now = time::now_ns();
            let on_grid = std::env::var_os("XRMIMIC_VSYNC_GRID").is_some();
            let wake = s.headset.next_wake(s.last_wake, time::to_xr(now), on_grid);
            // The stepped clock does not wait.
            let start = if s.headset.stepped() {
                time::run_ahead(wake - now);
                now
            } else {
                time::to_clock(wake)
            };
            let period = s.headset.period_ns();
            let st = &mut s.stats;
            if st.ended > 0 {
                st.to_next_wait += now - st.ended;
                st.skipped += ((wake - s.last_wake - period / 2) / period).max(0);
            }
            st.wait_called = now;
            if std::env::var_os("XRMIMIC_TRACE_FRAMES").is_some() {
                xlog!("trace wait-call (wake in {:.2} ms)", (start - now) as f64 / 1e6);
            }
            s.last_wake = wake;
            s.waits.push_back(now);
            let render = matches!(s.state, xr::SessionState::VISIBLE | xr::SessionState::FOCUSED);
            (wake, start, period, render)
        };
        time::sleep_until(start);
        let mut rt = rt();
        if let Some(s) = rt.sessions.get_mut(&session.into_raw()) {
            let now = time::now_ns();
            s.stats.blocked += now - s.stats.wait_called;
            if std::env::var_os("XRMIMIC_TRACE_FRAMES").is_some() {
                xlog!("trace wait-return");
            }
            s.stats.wait_returned = now;
            // The user of this frame, whenever the app asks. A recenter first seen
            // here is for the next frame: its event comes before what shows it.
            let user = s.headset.user();
            let before = tell_origins(&mut rt, session.into_raw(), &user, wake + 2 * period);
            if let Some(s) = rt.sessions.get_mut(&session.into_raw()) {
                s.keep_user(wake + period, before.unwrap_or(user));
            }
        }
        let st = &mut *state;
        st.predicted_display_time = xr::Time::from_nanos(wake + period);
        st.predicted_display_period = xr::Duration::from_nanos(period);
        st.should_render = render.into();
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn begin_frame(session: xr::Session, _info: *const xr::FrameBeginInfo) -> xr::Result {
    crate::traced!("xrBeginFrame", [session, _info], || {
        let mut rt = rt();
        let Some(s) = rt.sessions.get_mut(&session.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if !s.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        let Some(started) = s.waits.pop_front() else {
            return xr::Result::ERROR_CALL_ORDER_INVALID;
        };
        s.frame_started = started;
        FRAME_BEGUN.notify_all();
        if s.frame_begun {
            // The previous frame was never ended: it is discarded.
            return xr::Result::FRAME_DISCARDED;
        }
        s.frame_begun = true;
        let now = time::now_ns();
        s.stats.to_begin += now - s.stats.wait_returned;
        if std::env::var_os("XRMIMIC_TRACE_FRAMES").is_some() {
            xlog!("trace begin");
        }
        s.stats.begun = now;
        xr::Result::SUCCESS
    })
}

/// Logs a layer xrEndFrame leaves out because its values describe nothing to
/// draw: the first few times, then every 1000th.
fn layer_dropped(kind: &str, why: &str) {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if n <= 8 || n % 1000 == 0 {
        crate::xlog!("{kind} layer not drawn (#{n}): {why}");
    }
}

pub unsafe extern "system" fn end_frame(session: xr::Session, info: *const xr::FrameEndInfo) -> xr::Result {
    crate::traced!("xrEndFrame", [session, info], || {
        crate::needs!(info);
        let mut rt = rt();
        let h = session.into_raw();
        let Some(s) = rt.sessions.get(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if !s.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        if !s.frame_begun {
            return xr::Result::ERROR_CALL_ORDER_INVALID;
        }
        let info = &*info;
        if !BLEND_MODES.contains(&info.environment_blend_mode) {
            return xr::Result::ERROR_ENVIRONMENT_BLEND_MODE_UNSUPPORTED;
        }
        if info.display_time.as_nanos() <= 0 {
            return xr::Result::ERROR_TIME_INVALID;
        }
        if info.layer_count > MAX_LAYERS {
            return xr::Result::ERROR_LAYER_LIMIT_EXCEEDED;
        }
        // What every layer's space, pose and images must be.
        let space_ok = |space: xr::Space| rt.spaces.get(&space.into_raw()).is_some_and(|sp| sp.session == h);
        let bad_image = |sc: &gfx::SwapchainData, sub: &xr::SwapchainSubImage| {
            sub_image_error(sc.width, sc.height, sc.array_size * sc.faces, sub)
        };
        let inverted_ok = session_has_extension(&rt, h, "XR_EXT_composition_layer_inverted_alpha");
        let inverted = |f: xr::CompositionLayerFlags| inverted_ok && f.contains(xr::CompositionLayerFlags::INVERTED_ALPHA);
        // XR_KHR_composition_layer_color_scale_bias, chained on any layer.
        let color_ok = session_has_extension(&rt, h, "XR_KHR_composition_layer_color_scale_bias");
        let color = |next: *const std::ffi::c_void| -> Option<crate::shared::ScaleBias> {
            if !color_ok {
                return None;
            }
            let c = find_in_chain(next, xr::StructureType::COMPOSITION_LAYER_COLOR_SCALE_BIAS_KHR)
                as *const xr::CompositionLayerColorScaleBiasKHR;
            (!c.is_null()).then(|| {
                let (s, b) = ((*c).color_scale, (*c).color_bias);
                crate::shared::ScaleBias { scale: [s.r, s.g, s.b, s.a], bias: [b.r, b.g, b.b, b.a] }
            })
        };
        let mut blend = crate::shared::FrameBlend { env: info.environment_blend_mode.into_raw(), ..Default::default() };
        let mut eyes = Vec::new();
        // The projection layer's eye poses (STAGE space) and fields of view, and
        // the quad layers: what the headset window needs to draw quads.
        let mut views: Vec<(Pose, Fov)> = Vec::new();
        let mut quads: Vec<(gfx::EyeSource, crate::shared::QuadMeta)> = Vec::new();
        // Depth buffers chained to the projection views (XR_KHR_composition_layer_depth).
        let mut depths: Vec<(usize, gfx::EyeSource, crate::shared::DepthInfo)> = Vec::new();
        let mut layer_types = Vec::new();
        for i in 0..info.layer_count as usize {
            crate::needs!(info.layers);
            let l = *info.layers.add(i);
            if l.is_null() {
                return xr::Result::ERROR_LAYER_INVALID;
            }
            layer_types.push((*l).ty);
            let flat = match (*l).ty {
                xr::StructureType::COMPOSITION_LAYER_QUAD => {
                    let q = &*(l as *const xr::CompositionLayerQuad);
                    Some((
                        q.layer_flags,
                        q.space,
                        q.eye_visibility,
                        q.sub_image,
                        q.pose,
                        crate::shared::Shape::Quad { width: q.size.width, height: q.size.height },
                    ))
                }
                xr::StructureType::COMPOSITION_LAYER_CYLINDER_KHR => {
                    let c = &*(l as *const xr::CompositionLayerCylinderKHR);
                    let ok = c.radius.is_finite() && c.radius > 0.0 && c.central_angle > 0.0 && c.aspect_ratio > 0.0;
                    if !ok {
                        layer_dropped(
                            "cylinder",
                            &format!(
                                "radius {}, central angle {}, aspect ratio {} (all must be > 0)",
                                c.radius, c.central_angle, c.aspect_ratio
                            ),
                        );
                    }
                    ok.then(|| {
                        (
                            c.layer_flags,
                            c.space,
                            c.eye_visibility,
                            c.sub_image,
                            c.pose,
                            crate::shared::Shape::Cylinder {
                                radius: c.radius,
                                central_angle: c.central_angle.min(std::f32::consts::TAU),
                                height: xrmimic_core::math::cylinder_height(c.radius, c.central_angle, c.aspect_ratio),
                            },
                        )
                    })
                }
                xr::StructureType::COMPOSITION_LAYER_EQUIRECT2_KHR => {
                    let e = &*(l as *const xr::CompositionLayerEquirect2KHR);
                    use std::f32::consts::{FRAC_PI_2, TAU};
                    let upper = e.upper_vertical_angle.clamp(-FRAC_PI_2, FRAC_PI_2);
                    let lower = e.lower_vertical_angle.clamp(-FRAC_PI_2, FRAC_PI_2);
                    let ok = !e.radius.is_nan() && e.radius >= 0.0 && e.central_horizontal_angle > 0.0 && upper > lower;
                    if !ok {
                        layer_dropped(
                            "equirect2",
                            &format!(
                                "radius {}, central horizontal angle {}, upper vertical angle {}, lower vertical angle {}                                  (radius >= 0, horizontal angle > 0 and upper > lower needed)",
                                e.radius, e.central_horizontal_angle, e.upper_vertical_angle, e.lower_vertical_angle
                            ),
                        );
                    }
                    // 0 or +inf: a sphere at infinity, drawn far away and
                    // centred on the eye so it shows no parallax.
                    let infinite = e.radius == 0.0 || e.radius.is_infinite();
                    ok.then(|| {
                        (
                            e.layer_flags,
                            e.space,
                            e.eye_visibility,
                            e.sub_image,
                            e.pose,
                            crate::shared::Shape::Equirect {
                                radius: if infinite { xrmimic_core::math::FAR_SPHERE_RADIUS } else { e.radius },
                                h_angle: e.central_horizontal_angle.min(TAU),
                                upper,
                                lower,
                                infinite,
                                uv: [1.0, 1.0, 0.0, 0.0],
                            },
                        )
                    })
                }
                xr::StructureType::COMPOSITION_LAYER_EQUIRECT_KHR => {
                    // v1: scale and bias in texture space, drawn as the
                    // equirect2 band they amount to (math::equirect1_band).
                    let e = &*(l as *const xr::CompositionLayerEquirectKHR);
                    if !pose_ok(&e.pose) {
                        return xr::Result::ERROR_POSE_INVALID;
                    }
                    let band = xrmimic_core::math::equirect1_band([e.scale.x, e.scale.y], [e.bias.x, e.bias.y]);
                    let ok = !e.radius.is_nan() && e.radius >= 0.0 && band.is_some();
                    if !ok {
                        layer_dropped(
                            "equirect",
                            &format!(
                                "radius {}, scale {:?}, bias {:?} (radius >= 0 and some of the texture on the sphere needed)",
                                e.radius, e.scale, e.bias
                            ),
                        );
                    }
                    let infinite = e.radius == 0.0 || e.radius.is_infinite();
                    band.filter(|_| ok).map(|b| {
                        let turn = Pose::new(Quat::from_axis_angle(Vec3::new(0.0, 1.0, 0.0), b.yaw), Vec3::ZERO);
                        (
                            e.layer_flags,
                            e.space,
                            e.eye_visibility,
                            e.sub_image,
                            to_xr(&from_xr(&e.pose).compose(&turn)),
                            crate::shared::Shape::Equirect {
                                radius: if infinite { xrmimic_core::math::FAR_SPHERE_RADIUS } else { e.radius },
                                h_angle: b.h_angle,
                                upper: b.upper,
                                lower: b.lower,
                                infinite,
                                uv: b.uv,
                            },
                        )
                    })
                }
                xr::StructureType::COMPOSITION_LAYER_CUBE_KHR => {
                    let c = &*(l as *const xr::CompositionLayerCubeKHR);
                    match rt.swapchains.get(&c.swapchain.into_raw()) {
                        // Only a 6-face swapchain holds a cube map.
                        Some(sc) if sc.faces == 6 => Some((
                            c.layer_flags,
                            c.space,
                            c.eye_visibility,
                            xr::SwapchainSubImage {
                                swapchain: c.swapchain,
                                image_rect: xr::Rect2Di {
                                    offset: xr::Offset2Di { x: 0, y: 0 },
                                    extent: xr::Extent2Di { width: sc.width as i32, height: sc.height as i32 },
                                },
                                // The first face of the cube at that array index.
                                image_array_index: c.image_array_index.saturating_mul(6),
                            },
                            xr::Posef { orientation: c.orientation, position: xr::Vector3f { x: 0.0, y: 0.0, z: 0.0 } },
                            crate::shared::Shape::Cube,
                        )),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some((flags, space, eye_visibility, sub_image, pose, shape)) = flat {
                if quads.len() >= 8 {
                    continue;
                }
                let Some(sc) = rt.swapchains.get(&sub_image.swapchain.into_raw()) else {
                    return xr::Result::ERROR_HANDLE_INVALID;
                };
                let Some(idx) = sc.last_released else {
                    return xr::Result::ERROR_LAYER_INVALID;
                };
                if let Some(e) = bad_image(sc, &sub_image) {
                    return e;
                }
                if !space_ok(space) {
                    return xr::Result::ERROR_HANDLE_INVALID;
                }
                if !pose_ok(&pose) {
                    return xr::Result::ERROR_POSE_INVALID;
                }
                let Some(base) = space_pose(&rt, space.into_raw(), info.display_time) else {
                    continue; // its space is not located right now: not shown
                };
                use crate::shared::Blend;
                let dt = find_in_chain((*l).next, xr::StructureType::COMPOSITION_LAYER_DEPTH_TEST_FB)
                    as *const xr::CompositionLayerDepthTestFB;
                let depth_test = (!dt.is_null()).then(|| (*dt).compare_op.into_raw());
                let f = flags;
                let blend = if !f.contains(xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA) {
                    Blend::Opaque
                } else if f.contains(xr::CompositionLayerFlags::UNPREMULTIPLIED_ALPHA) {
                    Blend::Straight
                } else {
                    Blend::Premultiplied
                };
                quads.push((
                    gfx::eye_source(sc, idx, &sub_image),
                    crate::shared::QuadMeta {
                        pose: base.compose(&from_xr(&pose)),
                        shape,
                        left: eye_visibility != xr::EyeVisibility::RIGHT,
                        right: eye_visibility != xr::EyeVisibility::LEFT,
                        blend,
                        inverted: inverted(f),
                        depth_test,
                        color: color((*l).next),
                    },
                ));
                continue;
            }
            if (*l).ty != xr::StructureType::COMPOSITION_LAYER_PROJECTION || !eyes.is_empty() {
                continue;
            }
            let p = &*(l as *const xr::CompositionLayerProjection);
            // As many views as the session's view configuration has (a
            // quad-views session may also send just its context views).
            let n = p.view_count as usize;
            if n != 2 && n != s.view_count {
                return xr::Result::ERROR_VALIDATION_FAILURE;
            }
            crate::needs!(p.views);
            if !space_ok(p.space) {
                return xr::Result::ERROR_HANDLE_INVALID;
            }
            {
                use crate::shared::Blend;
                let f = p.layer_flags;
                blend.layer = if !f.contains(xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA) {
                    Blend::Opaque
                } else if f.contains(xr::CompositionLayerFlags::UNPREMULTIPLIED_ALPHA) {
                    Blend::Straight
                } else {
                    Blend::Premultiplied
                };
                blend.inverted = inverted(f);
                blend.color = color(p.next);
            }
            for v in 0..n {
                let view = &*p.views.add(v);
                let sub = &view.sub_image;
                let Some(sc) = rt.swapchains.get(&sub.swapchain.into_raw()) else {
                    return xr::Result::ERROR_HANDLE_INVALID;
                };
                let Some(idx) = sc.last_released else {
                    return xr::Result::ERROR_LAYER_INVALID;
                };
                if let Some(e) = bad_image(sc, sub) {
                    return e;
                }
                if !pose_ok(&view.pose) {
                    return xr::Result::ERROR_POSE_INVALID;
                }
                // A view whose field of view points up below its bottom
                // (angleUp < angleDown) says its image is upside down (Chrome
                // on Linux draws WebGL's bottom-up rows so): read it turned
                // over, with the field of view put the right way up.
                let mut eye = gfx::eye_source(sc, idx, sub);
                eye.flip = view.fov.angle_up < view.fov.angle_down;
                eyes.push(eye);
                let di = find_in_chain(view.next, xr::StructureType::COMPOSITION_LAYER_DEPTH_INFO_KHR)
                    as *const xr::CompositionLayerDepthInfoKHR;
                if !di.is_null() {
                    let d = &*di;
                    let unit = 0.0..=1.0;
                    let ok = unit.contains(&d.min_depth)
                        && unit.contains(&d.max_depth)
                        && d.min_depth < d.max_depth
                        && d.near_z >= 0.0
                        && d.far_z >= 0.0
                        && d.near_z != d.far_z;
                    if !ok {
                        return xr::Result::ERROR_VALIDATION_FAILURE;
                    }
                    let Some(dsc) = rt.swapchains.get(&d.sub_image.swapchain.into_raw()) else {
                        return xr::Result::ERROR_HANDLE_INVALID;
                    };
                    if let Some(e) = bad_image(dsc, &d.sub_image) {
                        return e;
                    }
                    if let Some(didx) = dsc.last_released {
                        let info =
                            crate::shared::DepthInfo { min: d.min_depth, max: d.max_depth, near: d.near_z, far: d.far_z };
                        // An upside-down view's depth is upside down with it.
                        let mut depth = gfx::eye_source(dsc, didx, &d.sub_image);
                        depth.flip = view.fov.angle_up < view.fov.angle_down;
                        depths.push((v, depth, info));
                    }
                }
                if let Some(base) = space_pose(&rt, p.space.into_raw(), info.display_time) {
                    let f = view.fov;
                    let (up, down) = if f.angle_up < f.angle_down { (f.angle_down, f.angle_up) } else { (f.angle_up, f.angle_down) };
                    views.push((base.compose(&from_xr(&view.pose)), Fov { left: f.angle_left, right: f.angle_right, up, down }));
                }
            }
        }
        let s = rt.sessions.get_mut(&h).unwrap();
        // No projection layer: the other layers are seen from where the eyes
        // are, over nothing (black, or the real world).
        if eyes.is_empty() {
            let device = headset::device();
            views = s.eyes_at(info.display_time.as_nanos()).into_iter().enumerate().map(|(i, p)| (p, view_fov(&device, i))).collect();
            blend.layer = crate::shared::Blend::Premultiplied;
        }
        s.frame_begun = false;
        s.frames_ended += 1;
        {
            let now = time::now_ns();
            let st = &mut s.stats;
            st.to_end += now - st.begun;
            if std::env::var_os("XRMIMIC_TRACE_FRAMES").is_some() {
                xlog!("frame {}: begin->end {:.2} ms, cycle {:.2} ms", s.frames_ended, (now - st.begun) as f64 / 1e6, (now - st.ended) as f64 / 1e6);
            }
            st.ended = now;
            st.n += 1;
            if st.n == 90 {
                let ms = |v: i64| v as f64 / st.n as f64 / 1e6;
                xlog!(
                    "frame timing over {} frames: blocked in wait {:.2} ms, wait->begin {:.2} ms, begin->end {:.2} ms, end->next wait {:.2} ms, missed vsyncs {}",
                    st.n, ms(st.blocked), ms(st.to_begin), ms(st.to_end), ms(st.to_next_wait), st.skipped
                );
                *st = FrameStats { ended: st.ended, ..Default::default() };
            }
        }
        let n = s.frames_ended;
        if crate::log::hit("endframe-detail") {
            xlog!(
                "xrEndFrame #{n}: {} layers {layer_types:?}, eye rects {:?}{}",
                info.layer_count,
                eyes.iter().map(|e| (e.rect.offset.x, e.rect.offset.y, e.rect.extent.width, e.rect.extent.height)).collect::<Vec<_>>(),
                if eyes.iter().any(|e| e.flip) { " (upside down: angleUp < angleDown)" } else { "" }
            );
        }
        if matches!(n, 1 | 10 | 100) || n % 1000 == 0 {
            xlog!("frames submitted: {n}");
        }
        if !eyes.is_empty() {
            s.frames_shown += 1;
            if s.frames_shown == 1 {
                xlog!("first frame with a projection layer: #{n}");
            }
        }
        s.gfx.submit(&eyes, &views, &quads, &depths, blend, s.frames_shown, s.frame_started);
        s.headset.frame_submitted(n, s.frames_shown);
        // Tests only: behave as if the user closed the headset window after N frames.
        if std::env::var("XRMIMIC_TEST_CLOSE_AFTER").ok().and_then(|v| v.parse::<u64>().ok()) == Some(n) {
            s.headset.request_close();
        }
        // The session's first frame: it is in step with the headset now.
        if s.state == xr::SessionState::READY {
            rt.set_state(h, xr::SessionState::SYNCHRONIZED);
            refresh_state(&mut rt, h);
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn locate_views(
    session: xr::Session,
    info: *const xr::ViewLocateInfo,
    state: *mut xr::ViewState,
    capacity: u32,
    count: *mut u32,
    views: *mut xr::View,
) -> xr::Result {
    crate::traced!("xrLocateViews", [session, info, state, capacity, count, views], || {
        crate::needs!(info, count);
        let rt = rt();
        let h = session.into_raw();
        let Some(s) = rt.sessions.get(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        let info = &*info;
        let Some(n) = view_count(&rt, s.instance, info.view_configuration_type) else {
            return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
        };
        *count = n as u32;
        if capacity == 0 {
            return xr::Result::SUCCESS;
        }
        if (capacity as usize) < n {
            return xr::Result::ERROR_SIZE_INSUFFICIENT;
        }
        crate::needs!(state, views);
        if info.display_time.as_nanos() <= 0 {
            return xr::Result::ERROR_TIME_INVALID;
        }
        let Some(base) = space_pose(&rt, info.space.into_raw(), info.display_time) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        // The field of view follows the Device tab at once, IPD with the next frame.
        let device = headset::device();
        let eyes = s.eyes_at(info.display_time.as_nanos());
        // Quad views: the focus views (2, 3) look from the eyes (0, 1).
        for i in 0..n {
            let v = &mut *views.add(i);
            v.pose = to_xr(&Pose::relative(&base, &eyes[i % 2]));
            v.fov = fov_xr(view_fov(&device, i));
        }
        (*state).view_state_flags = xr::ViewStateFlags::ORIENTATION_VALID
            | xr::ViewStateFlags::POSITION_VALID
            | xr::ViewStateFlags::ORIENTATION_TRACKED
            | xr::ViewStateFlags::POSITION_TRACKED;
        xr::Result::SUCCESS
    })
}

/// XR_KHR_visibility_mask: the simulated lenses' outline for one eye
/// (xrmimic_core::mask), from the device's field of view.
pub unsafe extern "system" fn get_visibility_mask(
    session: xr::Session,
    view_configuration_type: xr::ViewConfigurationType,
    view_index: u32,
    visibility_mask_type: xr::VisibilityMaskTypeKHR,
    visibility_mask: *mut xr::VisibilityMaskKHR,
) -> xr::Result {
    crate::traced!(
        "xrGetVisibilityMaskKHR",
        [session, view_configuration_type, view_index, visibility_mask_type, visibility_mask],
        || {
            let rt = rt();
            let h = session.into_raw();
            if !rt.sessions.contains_key(&h) {
                return xr::Result::ERROR_HANDLE_INVALID;
            }
            if !session_has_extension(&rt, h, "XR_KHR_visibility_mask") {
                return xr::Result::ERROR_FUNCTION_UNSUPPORTED;
            }
            let instance = rt.sessions[&h].instance;
            let Some(n) = view_count(&rt, instance, view_configuration_type) else {
                return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
            };
            if view_index as usize >= n || visibility_mask.is_null() {
                return xr::Result::ERROR_VALIDATION_FAILURE;
            }
            let eye = view_index as usize;
            // A focus view sits well inside the lenses: nothing of it is hidden.
            let m = if eye >= 2 {
                xrmimic_core::mask::mask(headset::device().fov(eye % 2), eye % 2, visibility_mask_type.into_raw())
                    .map(|_| xrmimic_core::mask::Mask { vertices: Vec::new(), indices: Vec::new() })
            } else {
                xrmimic_core::mask::mask(headset::device().fov(eye), eye, visibility_mask_type.into_raw())
            };
            let Some(m) = m else {
                return xr::Result::ERROR_VALIDATION_FAILURE;
            };
            let out = &mut *visibility_mask;
            out.vertex_count_output = m.vertices.len() as u32;
            out.index_count_output = m.indices.len() as u32;
            // A capacity of 0 asks for that array's size only.
            let (vc, ic) = (out.vertex_capacity_input as usize, out.index_capacity_input as usize);
            if (vc != 0 && vc < m.vertices.len()) || (ic != 0 && ic < m.indices.len()) {
                return xr::Result::ERROR_SIZE_INSUFFICIENT;
            }
            if vc != 0 {
                if out.vertices.is_null() {
                    return xr::Result::ERROR_VALIDATION_FAILURE;
                }
                for (i, v) in m.vertices.iter().enumerate() {
                    *out.vertices.add(i) = xr::Vector2f { x: v[0], y: v[1] };
                }
            }
            if ic != 0 {
                if out.indices.is_null() {
                    return xr::Result::ERROR_VALIDATION_FAILURE;
                }
                std::ptr::copy_nonoverlapping(m.indices.as_ptr(), out.indices, m.indices.len());
            }
            xr::Result::SUCCESS
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(x: i32, y: i32, width: i32, height: i32, image_array_index: u32) -> xr::SwapchainSubImage {
        let image_rect = xr::Rect2Di { offset: xr::Offset2Di { x, y }, extent: xr::Extent2Di { width, height } };
        xr::SwapchainSubImage { swapchain: xr::Swapchain::NULL, image_rect, image_array_index }
    }

    /// A 100 x 50 swapchain of two layers.
    #[test]
    fn sub_images_stay_inside_their_swapchain() {
        let error = |s| sub_image_error(100, 50, 2, &s);
        assert_eq!(error(sub(0, 0, 100, 50, 1)), None);
        assert_eq!(error(sub(60, 10, 40, 40, 0)), None);
        assert_eq!(error(sub(0, 0, 100, 50, 2)), Some(xr::Result::ERROR_VALIDATION_FAILURE));
        for s in [sub(0, 0, 101, 50, 0), sub(1, 0, 100, 50, 0), sub(0, 1, 100, 50, 0), sub(-1, 0, 10, 10, 0), sub(0, 0, -1, 10, 0), sub(i32::MAX, 0, i32::MAX, 1, 0)] {
            assert_eq!(error(s), Some(xr::Result::ERROR_SWAPCHAIN_RECT_INVALID), "{:?}", s.image_rect);
        }
    }

    #[test]
    fn poses_need_a_unit_quaternion() {
        let pose = |w: f32, x: f32| {
            let mut p = to_xr(&Pose::IDENTITY);
            (p.orientation.w, p.position.x) = (w, x);
            p
        };
        assert!(pose_ok(&pose(1.0, 2.0)) && pose_ok(&pose(1.009, 0.0)));
        assert!(!pose_ok(&pose(0.0, 0.0)), "no rotation at all: it would become NaN");
        assert!(!pose_ok(&pose(1.02, 0.0)) && !pose_ok(&pose(f32::NAN, 0.0)) && !pose_ok(&pose(1.0, f32::INFINITY)));
    }
}
