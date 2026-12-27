//! The runtime's objects, behind one global lock.

use crate::gfx::{SessionGfx, SwapchainData};
use crate::headset::Headset;
use openxr_sys as xr;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;
use xrmimic_core::bindings::Value;
use xrmimic_core::dpad::{DpadOn, DpadParams, DpadState};
use xrmimic_core::haptics::Vibration;
use xrmimic_core::math::Pose;
use xrmimic_core::sim::{ControllerInput, SimState};

/// What is left of ending a session: stopping its headset, then freeing its
/// graphics. Run it after letting go of the runtime.
pub type Stop = Box<dyn FnOnce() + Send>;

pub enum Event {
    SessionState { session: u64, state: xr::SessionState, time: i64 },
    ProfileChanged { session: u64 },
    /// From display time `time` on a reference space starts elsewhere (the user
    /// recentered; `previous`: its new origin in the old one), or STAGE's
    /// bounds are new (its origin stays).
    SpaceChanged { session: u64, space: xr::ReferenceSpaceType, time: i64, previous: Pose },
    /// XR_EXT_user_presence: the user put the headset on or took it off.
    UserPresence { session: u64, present: bool },
    /// The field of view changed: so did this view's visibility mask.
    VisibilityMaskChanged { session: u64, view: u32 },
}

/// XR_EXT_dpad_binding: what an app asked of one input in one action set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DpadBinding {
    pub params: DpadParams,
    pub on_haptic: Option<Vibration>,
    pub off_haptic: Option<Vibration>,
}

/// A dpad being read: its action set, hand and input.
pub type DpadKey = (u64, usize, DpadOn);

pub struct InstanceData {
    pub events: VecDeque<Event>,
    pub app_name: String,
    pub api_version: xr::Version,
    /// XrApplicationInfo::engineName ("Chromium" for Chrome and its kin).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub engine: String,
    pub extensions: Vec<String>,
    /// The app asked for a graphics API's requirements (xrCreateSession wants that first).
    pub requirements_asked: bool,
    /// Suggested bindings per interaction profile path: (action, binding path).
    pub suggested: HashMap<u64, Vec<(u64, u64)>>,
    /// XR_EXT_dpad_binding: (profile, input path, action set) -> the app's
    /// dpad parameters; inputs without one use the specification's defaults.
    pub dpad: HashMap<(u64, u64, u64), DpadBinding>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpaceKind {
    Reference(xr::ReferenceSpaceType),
    Action { action: u64, subaction: u64 },
}

pub struct SpaceData {
    pub session: u64,
    pub kind: SpaceKind,
    pub offset: Pose,
}

#[allow(dead_code)]
pub struct ActionSetData {
    pub instance: u64,
    pub name: String,
    pub localized: String,
    pub attached: bool,
    /// XrActionSetCreateInfo::priority: the higher set takes an input both bind.
    pub priority: u32,
}

pub struct ActionData {
    pub set: u64,
    pub name: String,
    pub localized: String,
    pub ty: xr::ActionType,
    pub subactions: Vec<u64>,
}

/// An input action's value for one subaction path, as of a sync.
#[derive(Clone, Copy, Debug)]
pub struct ActionState {
    pub value: Value,
    /// It differs from the sync before.
    pub changed: bool,
    /// When it last changed (XrTime).
    pub time: i64,
}

/// What the last xrSyncActions saw, and worked out from it.
#[derive(Default)]
pub struct Snapshot {
    pub controllers: [ControllerInput; 2],
    pub gaze_tracked: bool,
    /// The input actions active since that sync: (action, subaction path or 0).
    pub states: HashMap<(u64, u64), ActionState>,
    /// The controllers switched off when the interaction profile was last
    /// looked at (crate::input::refresh_profile, also between syncs).
    pub off: [bool; 2],
}

pub struct SessionData {
    pub instance: u64,
    pub state: xr::SessionState,
    pub running: bool,
    pub exit_requested: bool,
    pub gfx: SessionGfx,
    /// The simulated headset: device, user, frame clock, window (crate::headset).
    pub headset: Box<dyn Headset>,
    pub last_wake: i64,
    pub frame_begun: bool,
    /// When each frame let through xrWaitFrame and not begun yet started, and
    /// when the one xrBeginFrame began last did (crate::time).
    pub waits: VecDeque<i64>,
    pub frame_started: i64,
    /// The user at the display times of the last frames, oldest first.
    pub users: VecDeque<(i64, SimState)>,
    /// The user when the app was last told where LOCAL and STAGE start.
    pub told: SimState,
    pub stats: FrameStats,
    pub frames_ended: u64,
    /// Frames that carried a projection layer (the app's first ones may not).
    pub frames_shown: u64,
    pub attached_sets: Vec<u64>,
    /// Current interaction profile path (0 = none).
    pub profile: u64,
    /// Whether `profile` was chosen for tracked hands.
    pub hands: bool,
    pub snapshot: Snapshot,
    /// The last sync's active action sets, each for one top-level user path
    /// or all (0). None if the session was not focused.
    pub active_sets: Vec<(u64, u64)>,
    /// Bindings (action, binding path) a higher-priority active action set
    /// took from this sync on: as if they did not exist.
    pub suppressed: HashSet<(u64, u64)>,
    /// XR_EXT_dpad_binding: each dpad read at the last sync.
    pub dpad: HashMap<DpadKey, DpadState>,
    /// XR_EXT_user_presence: whether the user wore the headset when last
    /// looked at (None while the session is not running).
    pub presence: Option<bool>,
    /// The play area the app was last told about (STAGE's bounds).
    pub stage_bounds: [f32; 2],
    /// The field of view the app's visibility masks were made from (the left eye's).
    pub mask_fov: xrmimic_core::math::Fov,
    /// Views in the session's primary view configuration: 2 (stereo), or 4
    /// (XR_VARJO_quad_views: two context views, then two focus views).
    pub view_count: usize,
}

/// Frames whose user is kept: an app locates for the frame it draws while
/// another thread waits for the next.
const USERS: usize = 8;

impl SessionData {
    /// Keep the user of the frame shown at `time`.
    pub fn keep_user(&mut self, time: i64, user: SimState) {
        if self.users.len() >= USERS {
            self.users.pop_front();
        }
        self.users.push_back((time, user));
    }

    /// The frame whose display time is nearest to `time`; None: later than the
    /// last one (or none yet).
    pub fn frame_at(&self, time: i64) -> Option<usize> {
        let (last, _) = self.users.back()?;
        if time > last + self.headset.period_ns() / 2 {
            return None;
        }
        (0..self.users.len()).min_by_key(|&i| (self.users[i].0 - time).abs())
    }

    /// The user at `time`: as of that frame, or as of now past the last one.
    pub fn user_at(&self, time: i64) -> SimState {
        self.frame_at(time).map(|i| self.users[i].1.clone()).unwrap_or_else(|| self.headset.user())
    }

    /// Both eyes' poses (STAGE space) at `time`.
    pub fn eyes_at(&self, time: i64) -> [Pose; 2] {
        let user = self.user_at(time);
        [user.eye_pose(0), user.eye_pose(1)]
    }
}

/// Where frame time goes, summed over a window of frames (ns).
#[derive(Default)]
pub struct FrameStats {
    pub wait_called: i64,
    pub wait_returned: i64,
    pub begun: i64,
    pub ended: i64,
    pub blocked: i64,
    pub to_begin: i64,
    pub to_end: i64,
    pub to_next_wait: i64,
    pub skipped: i64,
    pub n: i64,
}

pub struct Runtime {
    next_handle: u64,
    pub instances: HashMap<u64, InstanceData>,
    pub sessions: HashMap<u64, SessionData>,
    pub spaces: HashMap<u64, SpaceData>,
    pub swapchains: HashMap<u64, SwapchainData>,
    pub action_sets: HashMap<u64, ActionSetData>,
    pub actions: HashMap<u64, ActionData>,
    /// XR_EXT_hand_tracking: tracker -> (session, hand).
    pub trackers: HashMap<u64, (u64, usize)>,
    paths: Vec<String>,
    path_ids: HashMap<String, u64>,
}

static RUNTIME: LazyLock<Mutex<Runtime>> = LazyLock::new(|| {
    Mutex::new(Runtime {
        next_handle: 1,
        instances: HashMap::new(),
        sessions: HashMap::new(),
        spaces: HashMap::new(),
        swapchains: HashMap::new(),
        action_sets: HashMap::new(),
        actions: HashMap::new(),
        trackers: HashMap::new(),
        paths: Vec::new(),
        path_ids: HashMap::new(),
    })
});

/// The runtime if nobody holds it right now (for the call trace, which must never block).
pub fn try_rt() -> Option<MutexGuard<'static, Runtime>> {
    RUNTIME.try_lock().ok()
}

pub fn rt() -> MutexGuard<'static, Runtime> {
    RUNTIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notified when a frame begins, and when a session stops or goes.
pub static FRAME_BEGUN: Condvar = Condvar::new();

/// The runtime once xrWaitFrame may hand out `session`'s next frame: when the
/// app has begun the last one, or the session no longer runs.
pub fn frame_turn(session: u64) -> MutexGuard<'static, Runtime> {
    let mut g = rt();
    let mut said = false;
    while g.sessions.get(&session).is_some_and(|s| s.running && !s.waits.is_empty()) {
        let (back, wait) = FRAME_BEGUN.wait_timeout(g, Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner());
        g = back;
        if wait.timed_out() && !said {
            said = true;
            crate::xlog!("xrWaitFrame waits: the app has not called xrBeginFrame for the frame before");
        }
    }
    g
}

impl Runtime {
    pub fn new_handle(&mut self) -> u64 {
        let h = self.next_handle;
        self.next_handle += 1;
        h
    }

    pub fn intern(&mut self, s: &str) -> u64 {
        if let Some(&id) = self.path_ids.get(s) {
            return id;
        }
        self.paths.push(s.to_string());
        let id = self.paths.len() as u64;
        self.path_ids.insert(s.to_string(), id);
        id
    }

    pub fn path_str(&self, id: u64) -> Option<&str> {
        if id == 0 {
            return None;
        }
        self.paths.get(id as usize - 1).map(|s| s.as_str())
    }

    pub fn path_id(&self, s: &str) -> u64 {
        self.path_ids.get(s).copied().unwrap_or(0)
    }

    pub fn push_event(&mut self, instance: u64, e: Event) {
        if let Some(i) = self.instances.get_mut(&instance) {
            i.events.push_back(e);
        }
    }

    /// Move a session to `state` and queue the event.
    pub fn set_state(&mut self, session: u64, state: xr::SessionState) {
        let Some(s) = self.sessions.get_mut(&session) else { return };
        if s.state == state {
            return;
        }
        s.state = state;
        s.headset.report_state(crate::control::state_name(state), s.running);
        let (instance, time) = (s.instance, s.headset.now());
        crate::xlog!("session {session} -> {state:?}");
        self.push_event(instance, Event::SessionState { session, state, time });
    }

    /// Everything a destroyed instance owned goes with it. Its sessions' ends
    /// come back, to run as those of [`Runtime::drop_session`].
    pub fn drop_instance(&mut self, instance: u64) -> Vec<Stop> {
        let sessions: Vec<u64> =
            self.sessions.iter().filter(|(_, s)| s.instance == instance).map(|(k, _)| *k).collect();
        let stops = sessions.into_iter().filter_map(|s| self.drop_session(s)).collect();
        let sets: Vec<u64> =
            self.action_sets.iter().filter(|(_, a)| a.instance == instance).map(|(k, _)| *k).collect();
        for set in sets {
            self.action_sets.remove(&set);
            self.actions.retain(|_, a| a.set != set);
        }
        self.instances.remove(&instance);
        stops
    }

    /// Forget a session (None: there is none). What comes back joins its
    /// headset's threads and frees its graphics.
    pub fn drop_session(&mut self, session: u64) -> Option<Stop> {
        let mut s = self.sessions.remove(&session)?;
        FRAME_BEGUN.notify_all();
        // Events the app never polled must not reach its next session: Chrome
        // treats a stale EXITING as the end of whatever session it has now.
        for inst in self.instances.values_mut() {
            inst.events.retain(|e| match e {
                Event::SessionState { session: s, .. }
                | Event::ProfileChanged { session: s }
                | Event::SpaceChanged { session: s, .. }
                | Event::UserPresence { session: s, .. }
                | Event::VisibilityMaskChanged { session: s, .. } => *s != session,
            });
        }
        crate::control::unregister(session, s.headset.control().states());
        self.spaces.retain(|_, s| s.session != session);
        // Our copies of the app's images end before the images go.
        s.gfx.finish();
        self.swapchains.retain(|_, s| s.session != session);
        self.trackers.retain(|_, (s, _)| *s != session);
        let stop = s.headset.shutdown();
        Some(Box::new(move || {
            if let Some(stop) = stop {
                stop();
            }
            // Only now: the window reads the session's textures until it stops.
            drop(s);
        }))
    }
}
