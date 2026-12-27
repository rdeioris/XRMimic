//! Paths, action sets, actions, bindings and action state.

use crate::api::{fill, read_str};
use crate::state::*;
use crate::{time, xlog};
use openxr_sys as xr;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, CStr};
use xr::Handle as _;
use xrmimic_core::bindings::{self, Source, Value, SIMPLE_PROFILE, TOUCH_PROFILE};
use xrmimic_core::dpad::{self, DpadParams, DpadState};
use xrmimic_core::device::CONTROLLERS;
use xrmimic_core::haptics::Vibration;
use xrmimic_core::math::Pose;
use xrmimic_core::sim::{ControllerInput, SimState, LEFT, RIGHT};

const HANDS: [&str; 2] = ["/user/hand/left", "/user/hand/right"];

/// XR_EXT_eye_gaze_interaction: its profile, top-level path and one input.
pub const EYE_GAZE_EXT: &str = "XR_EXT_eye_gaze_interaction";
pub const EYE_GAZE_PROFILE: &str = "/interaction_profiles/ext/eye_gaze_interaction";
const EYES: &str = "/user/eyes_ext";
const GAZE_POSE: &str = "/user/eyes_ext/input/gaze_ext/pose";

/// The instance enabled XR_EXT_eye_gaze_interaction.
pub fn has_eye_gaze(rt: &Runtime, instance: u64) -> bool {
    rt.instances.get(&instance).is_some_and(|i| i.extensions.iter().any(|e| e == EYE_GAZE_EXT))
}

/// The eye gaze profile is in use: the instance enabled the extension and
/// the app suggested bindings for it. It sits beside the hands' profile.
fn eye_profile(rt: &Runtime, instance: u64) -> u64 {
    let id = rt.path_id(EYE_GAZE_PROFILE);
    let suggested = rt.instances.get(&instance).is_some_and(|i| i.suggested.contains_key(&id));
    if id != 0 && suggested && has_eye_gaze(rt, instance) {
        id
    } else {
        0
    }
}

/// `action` is bound to the gaze pose in the eye gaze profile.
fn gaze_bound(rt: &Runtime, s: &SessionData, action: u64) -> bool {
    let profile = eye_profile(rt, s.instance);
    let gaze = rt.path_id(GAZE_POSE);
    profile != 0
        && rt.instances[&s.instance].suggested.get(&profile).is_some_and(|l| l.iter().any(|(a, b)| *a == action && *b == gaze))
}

pub const PALM_POSE_EXT: &str = "XR_EXT_palm_pose";
pub const BINDING_MODIFICATION_EXT: &str = "XR_KHR_binding_modification";
pub const DPAD_EXT: &str = "XR_EXT_dpad_binding";
pub const PRIORITY_EXT: &str = "XR_EXT_active_action_set_priority";

fn has_ext(rt: &Runtime, instance: u64, name: &str) -> bool {
    rt.instances.get(&instance).is_some_and(|i| i.extensions.iter().any(|e| e == name))
}

/// The input source a binding path reads (its identifier, without the
/// component): `/user/hand/right/input/thumbstick/x` -> `.../input/thumbstick`.
/// Action set priorities compare bindings by this.
fn input_source(path: &str) -> &str {
    let mut slashes = path.match_indices('/').map(|(i, _)| i);
    // "", user, hand, <side>, input|output, <identifier>: the 6th slash ends it.
    match slashes.nth(5) {
        Some(i) => &path[..i],
        None => path,
    }
}

fn valid_path(s: &str) -> bool {
    s.starts_with('/')
        && !s.ends_with('/')
        && !s.contains("//")
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/-_.".contains(&b))
}

pub unsafe extern "system" fn string_to_path(
    instance: xr::Instance,
    s: *const c_char,
    out: *mut xr::Path,
) -> xr::Result {
    crate::traced!("xrStringToPath", [instance, s, out], || {
        crate::needs!(s, out);
        let mut rt = rt();
        if !rt.instances.contains_key(&instance.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let s = CStr::from_ptr(s).to_string_lossy();
        if !valid_path(&s) {
            return xr::Result::ERROR_PATH_FORMAT_INVALID;
        }
        *out = xr::Path::from_raw(rt.intern(&s));
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn path_to_string(
    instance: xr::Instance,
    path: xr::Path,
    capacity: u32,
    count: *mut u32,
    buf: *mut c_char,
) -> xr::Result {
    crate::traced!("xrPathToString", [instance, path, capacity, count, buf], || {
        let rt = rt();
        if !rt.instances.contains_key(&instance.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let Some(s) = rt.path_str(path.into_raw()) else {
            return xr::Result::ERROR_PATH_INVALID;
        };
        let mut bytes: Vec<c_char> = s.bytes().map(|b| b as c_char).collect();
        bytes.push(0);
        fill(capacity, count, buf, &bytes)
    })
}

pub unsafe extern "system" fn create_action_set(
    instance: xr::Instance,
    info: *const xr::ActionSetCreateInfo,
    out: *mut xr::ActionSet,
) -> xr::Result {
    crate::traced!("xrCreateActionSet", [instance, info, out], || {
        crate::needs!(info, out);
        let mut rt = rt();
        if !rt.instances.contains_key(&instance.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let name = read_str(&(*info).action_set_name);
        let priority = (*info).priority;
        xlog!("action set '{name}' priority {priority}");
        let h = rt.new_handle();
        rt.action_sets.insert(h, ActionSetData { instance: instance.into_raw(), name, attached: false, priority });
        *out = xr::ActionSet::from_raw(h);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn destroy_action_set(set: xr::ActionSet) -> xr::Result {
    crate::traced!("xrDestroyActionSet", [set], || {
        let mut rt = rt();
        if rt.action_sets.remove(&set.into_raw()).is_none() {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        rt.actions.retain(|_, a| a.set != set.into_raw());
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn create_action(
    set: xr::ActionSet,
    info: *const xr::ActionCreateInfo,
    out: *mut xr::Action,
) -> xr::Result {
    crate::traced!("xrCreateAction", [set, info, out], || {
        crate::needs!(info, out);
        let mut rt = rt();
        let Some(s) = rt.action_sets.get(&set.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if s.attached {
            return xr::Result::ERROR_ACTIONSETS_ALREADY_ATTACHED;
        }
        let info = &*info;
        if info.count_subaction_paths > 0 {
            crate::needs!(info.subaction_paths);
        }
        let name = read_str(&info.action_name);
        let subactions: Vec<u64> =
            (0..info.count_subaction_paths as usize).map(|i| (*info.subaction_paths.add(i)).into_raw()).collect();
        let subs: Vec<String> = subactions.iter().filter_map(|p| rt.path_str(*p)).map(String::from).collect();
        xlog!("action '{name}' {:?} subactions {subs:?}", info.action_type);
        let h = rt.new_handle();
        rt.actions.insert(h, ActionData { set: set.into_raw(), name, ty: info.action_type, subactions });
        *out = xr::Action::from_raw(h);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn destroy_action(action: xr::Action) -> xr::Result {
    crate::traced!("xrDestroyAction", [action], || {
        if rt().actions.remove(&action.into_raw()).is_some() {
            xr::Result::SUCCESS
        } else {
            xr::Result::ERROR_HANDLE_INVALID
        }
    })
}

pub unsafe extern "system" fn suggest_bindings(
    instance: xr::Instance,
    info: *const xr::InteractionProfileSuggestedBinding,
) -> xr::Result {
    crate::traced!("xrSuggestInteractionProfileBindings", [instance, info], || {
        crate::needs!(info);
        let mut rt = rt();
        let info = &*info;
        let profile = info.interaction_profile.into_raw();
        let pname = rt.path_str(profile).unwrap_or("?").to_string();
        let inst = instance.into_raw();
        if pname == EYE_GAZE_PROFILE && !has_eye_gaze(&rt, inst) {
            xlog!("suggested {pname} without {EYE_GAZE_EXT} enabled: refused");
            return xr::Result::ERROR_PATH_UNSUPPORTED;
        }
        let mut list = Vec::new();
        let mut names = Vec::new();
        for i in 0..info.count_suggested_bindings as usize {
            crate::needs!(info.suggested_bindings);
            let b = &*info.suggested_bindings.add(i);
            let path = rt.path_str(b.binding.into_raw()).unwrap_or("?").to_string();
            let aname = rt.actions.get(&b.action.into_raw()).map(|a| a.name.clone()).unwrap_or_default();
            if CONTROLLERS.iter().any(|(p, _, _)| *p == pname) && bindings::resolve(&pname, &path).is_none() {
                xlog!("  unresolved binding {aname} -> {path}");
            }
            if pname == EYE_GAZE_PROFILE && path != GAZE_POSE {
                xlog!("  {path} is not in {pname} (only {GAZE_POSE}): refused");
                return xr::Result::ERROR_PATH_UNSUPPORTED;
            }
            // Paths an extension adds exist only when the app enabled it.
            let source = bindings::resolve(&pname, &path).map(|(_, s)| s);
            if path.contains("/input/palm_ext/") && source == Some(Source::PalmPose) && !has_ext(&rt, inst, PALM_POSE_EXT) {
                xlog!("  {path} needs {PALM_POSE_EXT}: refused");
                return xr::Result::ERROR_PATH_UNSUPPORTED;
            }
            if matches!(source, Some(Source::Dpad(..))) && !has_ext(&rt, inst, DPAD_EXT) {
                xlog!("  {path} needs {DPAD_EXT}: refused");
                return xr::Result::ERROR_PATH_UNSUPPORTED;
            }
            names.push(format!("{aname}={path}"));
            list.push((b.action.into_raw(), b.binding.into_raw()));
        }
        let dpads = match binding_modifications(&rt, inst, &pname, info) {
            Ok(d) => d,
            Err(e) => return e,
        };
        xlog!("suggested {pname}: {}", names.join(", "));
        let Some(data) = rt.instances.get_mut(&inst) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        // Other vendors' profiles are accepted and ignored, as a real runtime would.
        data.suggested.insert(profile, list);
        // A new suggestion for the profile replaces its dpads too.
        data.dpad.retain(|(p, _, _), _| *p != profile);
        for (input, set, d) in dpads {
            data.dpad.insert((profile, input, set), d);
        }
        xr::Result::SUCCESS
    })
}

/// XR_KHR_binding_modification's XrBindingModificationsKHR on a suggestion,
/// validated, and the XR_EXT_dpad_binding entries in it: (input path, action
/// set, parameters). Chained structures of extensions the app did not enable
/// are ignored, as the specification asks.
unsafe fn binding_modifications(
    rt: &Runtime,
    instance: u64,
    profile: &str,
    info: &xr::InteractionProfileSuggestedBinding,
) -> Result<Vec<(u64, u64, DpadBinding)>, xr::Result> {
    if !has_ext(rt, instance, BINDING_MODIFICATION_EXT) {
        return Ok(Vec::new());
    }
    let m = crate::api::find_in_chain(info.next, xr::StructureType::BINDING_MODIFICATIONS_KHR) as *const xr::BindingModificationsKHR;
    if m.is_null() {
        return Ok(Vec::new());
    }
    let m = &*m;
    if m.binding_modification_count > 0 && m.binding_modifications.is_null() {
        xlog!("  XrBindingModificationsKHR: {} modifications, no array", m.binding_modification_count);
        return Err(xr::Result::ERROR_VALIDATION_FAILURE);
    }
    let mut out: Vec<(u64, u64, DpadBinding)> = Vec::new();
    for i in 0..m.binding_modification_count as usize {
        let b = *m.binding_modifications.add(i);
        if b.is_null() {
            xlog!("  XrBindingModificationsKHR: modification {i} is NULL");
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        if (*b).ty != xr::StructureType::INTERACTION_PROFILE_DPAD_BINDING_EXT || !has_ext(rt, instance, DPAD_EXT) {
            continue;
        }
        let d = &*(b as *const xr::InteractionProfileDpadBindingEXT);
        let set = d.action_set.into_raw();
        if rt.action_sets.get(&set).is_none_or(|a| a.instance != instance) {
            return Err(xr::Result::ERROR_HANDLE_INVALID);
        }
        let path = rt.path_str(d.binding.into_raw()).unwrap_or("").to_string();
        // The input itself, no component: a stick or trackpad of this profile.
        let input = bindings::resolve(profile, &format!("{path}/dpad_up")).map(|(_, s)| s);
        let known = xrmimic_core::device::CONTROLLERS.iter().any(|(p, _, _)| *p == profile);
        if known && !matches!(input, Some(Source::Dpad(..))) {
            xlog!("  dpad binding on {path}: not a thumbstick or trackpad of {profile}");
            return Err(xr::Result::ERROR_PATH_UNSUPPORTED);
        }
        let params = DpadParams {
            force_threshold: d.force_threshold,
            force_threshold_released: d.force_threshold_released,
            center_region: d.center_region,
            wedge_angle: d.wedge_angle,
            is_sticky: d.is_sticky.into(),
        };
        if let Err(e) = params.validate() {
            xlog!("  dpad binding on {path}: {e}");
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        let haptic = |h: *const xr::HapticBaseHeader| -> Result<Option<Vibration>, xr::Result> {
            if h.is_null() {
                return Ok(None);
            }
            if (*h).ty != xr::StructureType::HAPTIC_VIBRATION {
                return Err(xr::Result::ERROR_VALIDATION_FAILURE);
            }
            let v = &*(h as *const xr::HapticVibration);
            Ok(Some(Vibration::from_xr(v.duration.as_nanos(), v.frequency, v.amplitude)))
        };
        let binding = DpadBinding { params, on_haptic: haptic(d.on_haptic)?, off_haptic: haptic(d.off_haptic)? };
        let id = d.binding.into_raw();
        if out.iter().any(|(p, s, _)| *p == id && *s == set) {
            xlog!("  two dpad bindings on {path} for one action set");
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        xlog!("  dpad on {path}: {params:?}");
        out.push((id, set, binding));
    }
    Ok(out)
}

pub unsafe extern "system" fn attach_action_sets(
    session: xr::Session,
    info: *const xr::SessionActionSetsAttachInfo,
) -> xr::Result {
    crate::traced!("xrAttachSessionActionSets", [session, info], || {
        crate::needs!(info);
        let mut rt = rt();
        let h = session.into_raw();
        let info = &*info;
        if info.count_action_sets > 0 {
            crate::needs!(info.action_sets);
        }
        let sets: Vec<u64> = (0..info.count_action_sets as usize).map(|i| (*info.action_sets.add(i)).into_raw()).collect();
        let Some(s) = rt.sessions.get(&h) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if !s.attached_sets.is_empty() {
            return xr::Result::ERROR_ACTIONSETS_ALREADY_ATTACHED;
        }
        let instance = s.instance;
        for set in &sets {
            if let Some(a) = rt.action_sets.get_mut(set) {
                a.attached = true;
            }
        }
        let _ = instance;
        xlog!("attached {} action sets", sets.len());
        rt.sessions.get_mut(&h).unwrap().attached_sets = sets;
        refresh_profile(&mut rt, h, true);
        xr::Result::SUCCESS
    })
}

/// The interaction profile a session should report now. Tracked hands: the
/// first hand profile the app suggested bindings for (else none). Controllers:
/// the device's if the app suggested bindings for them, else the closest the
/// app does know: Touch, then the simple controller.
fn choose_profile(rt: &Runtime, instance: u64, hands: bool) -> u64 {
    let suggested = &rt.instances[&instance].suggested;
    let pick = |list: &[&str]| list.iter().map(|p| rt.path_id(p)).find(|id| *id != 0 && suggested.contains_key(id)).unwrap_or(0);
    if hands {
        let names: Vec<&str> = xrmimic_core::device::HAND_PROFILES.iter().map(|(p, _, _)| *p).collect();
        return pick(&names);
    }
    let wanted = crate::headset::device().controllers;
    let profile = pick(&[wanted.as_str(), TOUCH_PROFILE, SIMPLE_PROFILE]);
    if rt.path_id(&wanted) != profile {
        xlog!("the app suggested no bindings for {wanted}; reporting {}", rt.path_str(profile).unwrap_or("none"));
    }
    profile
}

/// Set the session's interaction profile to what it should report now (at
/// attach, and when the controllers are put down or picked up). On a change
/// the app gets XR_TYPE_EVENT_DATA_INTERACTION_PROFILE_CHANGED and the Input
/// tab the new profile and the app's actions bound in it.
pub fn refresh_profile(rt: &mut Runtime, h: u64, initial: bool) {
    let Some(s) = rt.sessions.get(&h) else { return };
    if s.attached_sets.is_empty() {
        return;
    }
    let hands = s.headset.hands();
    if !initial && hands == s.hands {
        return;
    }
    let instance = s.instance;
    let profile = choose_profile(rt, instance, hands);
    let bound: Vec<(String, String)> = rt.instances[&instance]
        .suggested
        .get(&profile)
        .map(|list| {
            list.iter()
                .filter_map(|(action, path)| {
                    let name = rt.actions.get(action)?.name.clone();
                    Some((rt.path_str(*path)?.to_string(), name))
                })
                .collect()
        })
        .unwrap_or_default();
    let name = rt.path_str(profile).unwrap_or("").to_string();
    xlog!(
        "{}; interaction profile {}",
        if hands { "hands in use" } else { "controllers in use" },
        if name.is_empty() { "none" } else { &name }
    );
    let s = rt.sessions.get_mut(&h).unwrap();
    let changed = s.profile != profile;
    s.hands = hands;
    s.profile = profile;
    s.headset.report_profile(&name, bound);
    let eyes = initial && eye_profile(rt, instance) != 0;
    if changed || (initial && profile != 0) || eyes {
        rt.push_event(instance, Event::ProfileChanged { session: h });
    }
}

pub unsafe extern "system" fn current_interaction_profile(
    session: xr::Session,
    top: xr::Path,
    out: *mut xr::InteractionProfileState,
) -> xr::Result {
    crate::traced!("xrGetCurrentInteractionProfile", [session, top, out], || {
        crate::needs!(out);
        let rt = rt();
        let Some(s) = rt.sessions.get(&session.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if s.attached_sets.is_empty() {
            return xr::Result::ERROR_ACTIONSET_NOT_ATTACHED;
        }
        let user = rt.path_str(top.into_raw()).unwrap_or("");
        let p = if HANDS.contains(&user) {
            s.profile
        } else if user == EYES && has_eye_gaze(&rt, s.instance) {
            eye_profile(&rt, s.instance)
        } else {
            0
        };
        (*out).interaction_profile = xr::Path::from_raw(p);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn sync_actions(session: xr::Session, info: *const xr::ActionsSyncInfo) -> xr::Result {
    crate::traced!("xrSyncActions", [session, info], || {
        crate::needs!(info);
        let mut rt = rt();
        refresh_profile(&mut rt, session.into_raw(), false);
        let Some(s) = rt.sessions.get_mut(&session.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        if s.attached_sets.is_empty() {
            return xr::Result::ERROR_ACTIONSET_NOT_ATTACHED;
        }
        let info = &*info;
        if info.count_active_action_sets > 0 {
            crate::needs!(info.active_action_sets);
        }
        let active: Vec<u64> =
            (0..info.count_active_action_sets as usize).map(|i| (*info.active_action_sets.add(i)).action_set.into_raw()).collect();
        let instance = s.instance;
        // XR_EXT_active_action_set_priority: this sync's priorities.
        let mut overrides: HashMap<u64, u32> = HashMap::new();
        if has_ext(&rt, instance, PRIORITY_EXT) {
            let p = crate::api::find_in_chain(info.next, xr::StructureType::ACTIVE_ACTION_SET_PRIORITIES_EXT)
                as *const xr::ActiveActionSetPrioritiesEXT;
            if !p.is_null() {
                let p = &*p;
                if p.action_set_priority_count > 0 && p.action_set_priorities.is_null() {
                    return xr::Result::ERROR_VALIDATION_FAILURE;
                }
                for i in 0..p.action_set_priority_count as usize {
                    let e = &*p.action_set_priorities.add(i);
                    let set = e.action_set.into_raw();
                    if overrides.insert(set, e.priority_override).is_some() {
                        xlog!("xrSyncActions: an action set's priority given twice");
                        return xr::Result::ERROR_VALIDATION_FAILURE;
                    }
                }
                // Priorities of sets that are not active are ignored.
                overrides.retain(|set, _| active.contains(set));
            }
        }
        let priority = |set: u64| overrides.get(&set).copied().or_else(|| rt.action_sets.get(&set).map(|a| a.priority)).unwrap_or(0);
        let s = &rt.sessions[&session.into_raw()];
        let suppressed = suppressed_bindings(&rt, s, &active, &priority);
        let s = rt.sessions.get_mut(&session.into_raw()).unwrap();
        s.active_sets = active;
        s.suppressed = suppressed;
        s.previous = s.snapshot;
        s.snapshot = s.headset.user().controllers;
        s.sync_time = time::now_ns();
        sync_dpads(&mut rt, session.into_raw());
        let s = &rt.sessions[&session.into_raw()];
        if s.state != xr::SessionState::FOCUSED {
            return xr::Result::SESSION_NOT_FOCUSED;
        }
        xr::Result::SUCCESS
    })
}

/// The bindings of the current profile that lose their input to a
/// higher-priority active action set binding the same input source (the same
/// identifier, whatever the component). Sets of equal priority share it.
fn suppressed_bindings(rt: &Runtime, s: &SessionData, active: &[u64], priority: &dyn Fn(u64) -> u32) -> HashSet<(u64, u64)> {
    let Some(list) = rt.instances.get(&s.instance).and_then(|i| i.suggested.get(&s.profile)) else {
        return HashSet::new();
    };
    // (action, binding, input source, priority) of the active sets' bindings.
    let bound: Vec<(u64, u64, &str, u32)> = list
        .iter()
        .filter_map(|(a, b)| {
            let set = rt.actions.get(a)?.set;
            active.contains(&set).then_some(())?;
            Some((*a, *b, input_source(rt.path_str(*b)?), priority(set)))
        })
        .collect();
    let mut top: HashMap<&str, u32> = HashMap::new();
    for (_, _, src, p) in &bound {
        let t = top.entry(src).or_insert(*p);
        *t = (*t).max(*p);
    }
    bound.iter().filter(|(_, _, src, p)| *p < top[src]).map(|(a, b, _, _)| (*a, *b)).collect()
}

/// XR_EXT_dpad_binding at a sync: each dpad an active, unsuppressed binding
/// reads steps on from its state at the sync before (thresholds, stickiness),
/// and its on and off haptics play where a bound direction turned on or off.
fn sync_dpads(rt: &mut Runtime, h: u64) {
    let s = &rt.sessions[&h];
    let Some(profile) = rt.path_str(s.profile) else { return };
    let inst = &rt.instances[&s.instance];
    let Some(list) = inst.suggested.get(&s.profile) else { return };
    // Each dpad read, and the directions bound on it.
    let mut wanted: HashMap<DpadKey, (DpadBinding, [bool; 5])> = HashMap::new();
    for (a, b) in list {
        let Some(set) = rt.actions.get(a).map(|x| x.set) else { continue };
        if !s.active_sets.contains(&set) || s.suppressed.contains(&(*a, *b)) {
            continue;
        }
        let Some(path) = rt.path_str(*b) else { continue };
        let Some((hand, Source::Dpad(on, dir))) = bindings::resolve(profile, path) else { continue };
        let input = path.rsplit_once('/').map(|(p, _)| rt.path_id(p)).unwrap_or(0);
        let binding = inst.dpad.get(&(s.profile, input, set)).copied().unwrap_or(DpadBinding {
            params: DpadParams::default(),
            on_haptic: None,
            off_haptic: None,
        });
        wanted.entry((set, hand, on)).or_insert((binding, [false; 5])).1[dir as usize] = true;
    }
    let mut next = HashMap::new();
    let mut buzz: Vec<(usize, Vibration)> = Vec::new();
    for (key, (binding, dirs)) in &wanted {
        let before = s.dpad.get(key).copied().unwrap_or_default();
        let now = dpad::step(&binding.params, key.2, &s.snapshot[key.1], &before);
        for d in 0..5 {
            if !dirs[d] || before.active[d] == now.active[d] {
                continue;
            }
            if let Some(v) = if now.active[d] { binding.on_haptic } else { binding.off_haptic } {
                buzz.push((key.1, v));
            }
        }
        next.insert(*key, now);
    }
    let shown: Vec<(usize, &'static str, [bool; 5])> = {
        let mut v: Vec<_> = next.iter().map(|((_, hand, on), st)| (*hand, on.name(), st.active)).collect();
        v.sort_by_key(|(hand, name, _)| (*hand, *name));
        v
    };
    let s = rt.sessions.get_mut(&h).unwrap();
    s.dpad_prev = std::mem::replace(&mut s.dpad, next);
    s.headset.report_dpad(shown);
    let now = time::now_ns();
    for (hand, v) in buzz {
        s.headset.haptic(hand, Some(v), now);
        xlog!("dpad haptic: {} hand {}", if hand == LEFT { "left" } else { "right" }, v.describe());
    }
}

fn hand_of(rt: &Runtime, path: u64) -> Option<usize> {
    match rt.path_str(path)? {
        "/user/hand/left" => Some(LEFT),
        "/user/hand/right" => Some(RIGHT),
        _ => None,
    }
}

/// Sources bound to `action` for `hand` (None = either hand) in the current profile.
fn sources(rt: &Runtime, s: &SessionData, action: u64, hand: Option<usize>) -> Vec<(usize, Source)> {
    let Some(profile) = rt.path_str(s.profile) else { return Vec::new() };
    let Some(list) = rt.instances.get(&s.instance).and_then(|i| i.suggested.get(&s.profile)) else {
        return Vec::new();
    };
    list.iter()
        .filter(|(a, b)| *a == action && !s.suppressed.contains(&(*a, *b)))
        .filter_map(|(_, b)| bindings::resolve(profile, rt.path_str(*b)?))
        .filter(|(h, _)| hand.is_none_or(|w| w == *h))
        .collect()
}

struct Lookup {
    action: u64,
    subaction: u64,
    hand: Option<usize>,
    /// The subaction path is /user/eyes_ext: no hand's sources.
    eyes: bool,
    active: bool,
}

/// Validate an action state query; Err is the result to return.
fn lookup(rt: &Runtime, s: &SessionData, info: &xr::ActionStateGetInfo, ty: &[xr::ActionType]) -> Result<Lookup, xr::Result> {
    let action = info.action.into_raw();
    let Some(a) = rt.actions.get(&action) else {
        return Err(xr::Result::ERROR_HANDLE_INVALID);
    };
    if !ty.contains(&a.ty) {
        return Err(xr::Result::ERROR_ACTION_TYPE_MISMATCH);
    }
    if !s.attached_sets.contains(&a.set) {
        return Err(xr::Result::ERROR_ACTIONSET_NOT_ATTACHED);
    }
    let sub = info.subaction_path.into_raw();
    let eyes = sub != 0 && rt.path_str(sub) == Some(EYES);
    let hand = if sub == 0 {
        None
    } else {
        if !a.subactions.contains(&sub) {
            return Err(xr::Result::ERROR_PATH_UNSUPPORTED);
        }
        if eyes {
            None
        } else {
            Some(hand_of(rt, sub).ok_or(xr::Result::ERROR_PATH_UNSUPPORTED)?)
        }
    };
    let active = s.active_sets.contains(&a.set) && s.state == xr::SessionState::FOCUSED;
    Ok(Lookup { action, subaction: sub, hand, eyes, active })
}

/// Current and previous value, combined over all bound sources.
fn values(rt: &Runtime, s: &SessionData, l: &Lookup, combine: fn(Value, Value) -> Value) -> Option<(Value, Value)> {
    if l.eyes {
        return None;
    }
    let set = rt.actions.get(&l.action)?.set;
    let src = sources(rt, s, l.action, l.hand);
    // Dpads keep state between syncs (thresholds, stickiness): read theirs.
    let read = |c: &[ControllerInput; 2], dpads: &HashMap<DpadKey, DpadState>| {
        src.iter()
            .filter(|(_, s)| !s.is_pose())
            .map(|(h, s)| match s {
                Source::Dpad(on, dir) => Value::Bool(dpads.get(&(set, *h, *on)).is_some_and(|d| d.active[*dir as usize])),
                _ => bindings::read(&c[*h], *s),
            })
            .reduce(combine)
    };
    Some((read(&s.snapshot, &s.dpad)?, read(&s.previous, &s.dpad_prev)?))
}

fn change_time(s: &mut SessionData, l: &Lookup, changed: bool) -> xr::Time {
    let key = (l.action, l.subaction);
    if changed {
        s.change_times.insert(key, s.sync_time);
    }
    xr::Time::from_nanos(s.change_times.get(&key).copied().unwrap_or(0))
}

macro_rules! state_query {
    ($name:literal, $session:ident, $info:ident, $out:ident, $types:expr, |$rt:ident, $s:ident, $l:ident| $body:block) => {
        crate::traced!($name, [$session, $info, $out], || {
            crate::needs!($info, $out);
            let mut guard_rt = rt();
            let h = $session.into_raw();
            let Some(sess) = guard_rt.sessions.get(&h) else {
                return xr::Result::ERROR_HANDLE_INVALID;
            };
            let l = match lookup(&guard_rt, sess, &*$info, $types) {
                Ok(l) => l,
                Err(e) => return e,
            };
            let $rt: &mut Runtime = &mut guard_rt;
            let $l = l;
            let $s = h;
            $body
        })
    };
}

pub unsafe extern "system" fn action_state_boolean(
    session: xr::Session,
    info: *const xr::ActionStateGetInfo,
    out: *mut xr::ActionStateBoolean,
) -> xr::Result {
    state_query!("xrGetActionStateBoolean", session, info, out, &[xr::ActionType::BOOLEAN_INPUT], |rt, h, l| {
        let o = &mut *out;
        let v = if l.active { values(rt, &rt.sessions[&h], &l, |a, b| Value::Bool(a.as_bool() || b.as_bool())) } else { None };
        let s = rt.sessions.get_mut(&h).unwrap();
        match v {
            Some((cur, prev)) => {
                let changed = cur.as_bool() != prev.as_bool();
                o.current_state = cur.as_bool().into();
                o.changed_since_last_sync = changed.into();
                o.last_change_time = change_time(s, &l, changed);
                o.is_active = xr::TRUE;
            }
            None => {
                o.current_state = xr::FALSE;
                o.changed_since_last_sync = xr::FALSE;
                o.last_change_time = xr::Time::from_nanos(0);
                o.is_active = xr::FALSE;
            }
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn action_state_float(
    session: xr::Session,
    info: *const xr::ActionStateGetInfo,
    out: *mut xr::ActionStateFloat,
) -> xr::Result {
    state_query!("xrGetActionStateFloat", session, info, out, &[xr::ActionType::FLOAT_INPUT], |rt, h, l| {
        let o = &mut *out;
        let v = if l.active {
            values(rt, &rt.sessions[&h], &l, |a, b| {
                if a.as_float().abs() >= b.as_float().abs() { Value::Float(a.as_float()) } else { Value::Float(b.as_float()) }
            })
        } else {
            None
        };
        let s = rt.sessions.get_mut(&h).unwrap();
        match v {
            Some((cur, prev)) => {
                let changed = cur.as_float() != prev.as_float();
                o.current_state = cur.as_float();
                o.changed_since_last_sync = changed.into();
                o.last_change_time = change_time(s, &l, changed);
                o.is_active = xr::TRUE;
            }
            None => {
                o.current_state = 0.0;
                o.changed_since_last_sync = xr::FALSE;
                o.last_change_time = xr::Time::from_nanos(0);
                o.is_active = xr::FALSE;
            }
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn action_state_vector2f(
    session: xr::Session,
    info: *const xr::ActionStateGetInfo,
    out: *mut xr::ActionStateVector2f,
) -> xr::Result {
    state_query!("xrGetActionStateVector2f", session, info, out, &[xr::ActionType::VECTOR2F_INPUT], |rt, h, l| {
        let o = &mut *out;
        let v = if l.active {
            values(rt, &rt.sessions[&h], &l, |a, b| {
                let (x, y) = (a.as_vec2(), b.as_vec2());
                if x[0].hypot(x[1]) >= y[0].hypot(y[1]) { Value::Vec2(x) } else { Value::Vec2(y) }
            })
        } else {
            None
        };
        let s = rt.sessions.get_mut(&h).unwrap();
        match v {
            Some((cur, prev)) => {
                let (c, p) = (cur.as_vec2(), prev.as_vec2());
                let changed = c != p;
                o.current_state = xr::Vector2f { x: c[0], y: c[1] };
                o.changed_since_last_sync = changed.into();
                o.last_change_time = change_time(s, &l, changed);
                o.is_active = xr::TRUE;
            }
            None => {
                o.current_state = xr::Vector2f { x: 0.0, y: 0.0 };
                o.changed_since_last_sync = xr::FALSE;
                o.last_change_time = xr::Time::from_nanos(0);
                o.is_active = xr::FALSE;
            }
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn action_state_pose(
    session: xr::Session,
    info: *const xr::ActionStateGetInfo,
    out: *mut xr::ActionStatePose,
) -> xr::Result {
    state_query!("xrGetActionStatePose", session, info, out, &[xr::ActionType::POSE_INPUT], |rt, h, l| {
        let s = &rt.sessions[&h];
        let bound = if l.eyes {
            gaze_bound(rt, s, l.action)
        } else {
            sources(rt, s, l.action, l.hand).iter().any(|(_, src)| src.is_pose())
                || (l.hand.is_none() && gaze_bound(rt, s, l.action))
        };
        (*out).is_active = (l.active && bound).into();
        xr::Result::SUCCESS
    })
}

/// What a pose action's space follows.
#[derive(Clone, Copy, PartialEq)]
pub enum PoseSource {
    Hand(usize, Source),
    /// XR_EXT_eye_gaze_interaction's gaze pose.
    Gaze,
}

/// What a pose action follows for its subaction path (0: a hand's pose
/// first, else the gaze), if bound and its set is active.
pub fn pose_source(rt: &Runtime, s: &SessionData, action: u64, subaction: u64) -> Option<PoseSource> {
    // Without focus the app gets no input, poses included.
    if s.state != xr::SessionState::FOCUSED {
        return None;
    }
    if !s.active_sets.iter().any(|set| rt.actions.get(&action).is_some_and(|a| a.set == *set)) {
        return None;
    }
    let eyes = subaction != 0 && rt.path_str(subaction) == Some(EYES);
    if !eyes {
        let hand = if subaction == 0 { None } else { Some(hand_of(rt, subaction)?) };
        if let Some((h, src)) = sources(rt, s, action, hand).into_iter().find(|(_, src)| src.is_pose()) {
            return Some(PoseSource::Hand(h, src));
        }
        if hand.is_some() {
            return None;
        }
    }
    gaze_bound(rt, s, action).then_some(PoseSource::Gaze)
}

/// Pose (in STAGE space) of a pose action for its subaction path.
pub fn action_pose(rt: &Runtime, s: &SessionData, sim: &SimState, action: u64, subaction: u64) -> Option<Pose> {
    Some(match pose_source(rt, s, action, subaction)? {
        PoseSource::Gaze => sim.gaze_pose(),
        PoseSource::Hand(h, Source::GripPose) => sim.grip_pose(h),
        PoseSource::Hand(h, Source::PalmPose) => sim.palm_pose(h),
        PoseSource::Hand(h, Source::PinchPose) => crate::handtrack::pinch_and_poke(sim, h).0,
        PoseSource::Hand(h, Source::PokePose) => crate::handtrack::pinch_and_poke(sim, h).1,
        PoseSource::Hand(h, _) => sim.aim_pose(h),
    })
}

pub unsafe extern "system" fn create_action_space(
    session: xr::Session,
    info: *const xr::ActionSpaceCreateInfo,
    out: *mut xr::Space,
) -> xr::Result {
    crate::traced!("xrCreateActionSpace", [session, info, out], || {
        crate::needs!(info, out);
        let mut rt = rt();
        let h = session.into_raw();
        if !rt.sessions.contains_key(&h) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let info = &*info;
        let action = info.action.into_raw();
        match rt.actions.get(&action) {
            None => return xr::Result::ERROR_HANDLE_INVALID,
            Some(a) if a.ty != xr::ActionType::POSE_INPUT => return xr::Result::ERROR_ACTION_TYPE_MISMATCH,
            _ => {}
        }
        if !crate::api::pose_ok(&info.pose_in_action_space) {
            return xr::Result::ERROR_POSE_INVALID;
        }
        let id = rt.new_handle();
        rt.spaces.insert(
            id,
            SpaceData {
                session: h,
                kind: SpaceKind::Action { action, subaction: info.subaction_path.into_raw() },
                offset: crate::api::from_xr(&info.pose_in_action_space),
            },
        );
        *out = xr::Space::from_raw(id);
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn enumerate_bound_sources(
    session: xr::Session,
    info: *const xr::BoundSourcesForActionEnumerateInfo,
    capacity: u32,
    count: *mut u32,
    out: *mut xr::Path,
) -> xr::Result {
    crate::traced!("xrEnumerateBoundSourcesForAction", [session, info, capacity, count, out], || {
        crate::needs!(info);
        let rt = rt();
        let Some(s) = rt.sessions.get(&session.into_raw()) else {
            return xr::Result::ERROR_HANDLE_INVALID;
        };
        let action = (*info).action.into_raw();
        let mut paths: Vec<xr::Path> = rt
            .instances
            .get(&s.instance)
            .and_then(|i| i.suggested.get(&s.profile))
            .map(|l| {
                l.iter()
                    .filter(|(a, b)| *a == action && !s.suppressed.contains(&(*a, *b)))
                    .map(|(_, b)| xr::Path::from_raw(*b))
                    .collect()
            })
            .unwrap_or_default();
        if gaze_bound(&rt, s, action) {
            paths.push(xr::Path::from_raw(rt.path_id(GAZE_POSE)));
        }
        fill(capacity, count, out, &paths)
    })
}

pub unsafe extern "system" fn input_source_name(
    session: xr::Session,
    info: *const xr::InputSourceLocalizedNameGetInfo,
    capacity: u32,
    count: *mut u32,
    buf: *mut c_char,
) -> xr::Result {
    crate::traced!("xrGetInputSourceLocalizedName", [session, info, capacity, count, buf], || {
        crate::needs!(info);
        let rt = rt();
        if !rt.sessions.contains_key(&session.into_raw()) {
            return xr::Result::ERROR_HANDLE_INVALID;
        }
        let s = rt.path_str((*info).source_path.into_raw()).unwrap_or("").to_string();
        let mut bytes: Vec<c_char> = s.bytes().map(|b| b as c_char).collect();
        bytes.push(0);
        fill(capacity, count, buf, &bytes)
    })
}

/// The hands a haptic action reaches: those its bindings in the current
/// profile send to (`output/haptic`), limited to the subaction path if given.
unsafe fn haptic_hands(rt: &Runtime, session: u64, info: &xr::HapticActionInfo) -> Result<Vec<usize>, xr::Result> {
    let Some(s) = rt.sessions.get(&session) else {
        return Err(xr::Result::ERROR_HANDLE_INVALID);
    };
    let action = info.action.into_raw();
    let Some(a) = rt.actions.get(&action) else {
        return Err(xr::Result::ERROR_HANDLE_INVALID);
    };
    if a.ty != xr::ActionType::VIBRATION_OUTPUT {
        return Err(xr::Result::ERROR_ACTION_TYPE_MISMATCH);
    }
    if !s.attached_sets.contains(&a.set) {
        return Err(xr::Result::ERROR_ACTIONSET_NOT_ATTACHED);
    }
    let sub = info.subaction_path.into_raw();
    let hand = if sub == 0 {
        None
    } else {
        if !a.subactions.contains(&sub) {
            return Err(xr::Result::ERROR_PATH_UNSUPPORTED);
        }
        Some(hand_of(rt, sub).ok_or(xr::Result::ERROR_PATH_UNSUPPORTED)?)
    };
    let mut hands: Vec<usize> =
        sources(rt, s, action, hand).into_iter().filter(|(_, src)| *src == Source::Haptic).map(|(h, _)| h).collect();
    hands.sort();
    hands.dedup();
    Ok(hands)
}

pub unsafe extern "system" fn apply_haptic(
    session: xr::Session,
    info: *const xr::HapticActionInfo,
    haptic: *const xr::HapticBaseHeader,
) -> xr::Result {
    crate::traced!("xrApplyHapticFeedback", [session, info, haptic], || {
        crate::needs!(info, haptic);
        let rt = rt();
        let h = session.into_raw();
        let hands = match haptic_hands(&rt, h, &*info) {
            Ok(hands) => hands,
            Err(e) => return e,
        };
        if (*haptic).ty != xr::StructureType::HAPTIC_VIBRATION {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        let s = &rt.sessions[&h];
        if s.state != xr::SessionState::FOCUSED {
            return xr::Result::SESSION_NOT_FOCUSED;
        }
        let x = &*(haptic as *const xr::HapticVibration);
        let v = Vibration::from_xr(x.duration.as_nanos(), x.frequency, x.amplitude);
        let now = crate::time::now_ns();
        for &hand in &hands {
            s.headset.haptic(hand, Some(v), now);
            xlog!("haptic: {} hand {}", if hand == LEFT { "left" } else { "right" }, v.describe());
        }
        xr::Result::SUCCESS
    })
}

pub unsafe extern "system" fn stop_haptic(session: xr::Session, info: *const xr::HapticActionInfo) -> xr::Result {
    crate::traced!("xrStopHapticFeedback", [session, info], || {
        crate::needs!(info);
        let rt = rt();
        let h = session.into_raw();
        let hands = match haptic_hands(&rt, h, &*info) {
            Ok(hands) => hands,
            Err(e) => return e,
        };
        let s = &rt.sessions[&h];
        if s.state != xr::SessionState::FOCUSED {
            return xr::Result::SESSION_NOT_FOCUSED;
        }
        let now = crate::time::now_ns();
        for &hand in &hands {
            if s.headset.haptic(hand, None, now) {
                xlog!("haptic: {} hand stopped", if hand == LEFT { "left" } else { "right" });
            }
        }
        xr::Result::SUCCESS
    })
}
