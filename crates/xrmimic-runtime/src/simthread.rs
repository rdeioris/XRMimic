//! The simulated user's own thread. It steps the head and controllers every
//! few milliseconds from the moment the session starts, so their motion never
//! depends on the headset window (its start-up, its vsync'd presents, or a
//! snapshot). The window, where there is one, only feeds it input.

use crate::shared::{Mutex, Shared};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use xrmimic_core::sim::{ControllerInput, InputFrame, SimState, LEFT, RIGHT};

/// Input waiting for the next step. Held state (movement axes, the keyboard
/// controller in `frame.controllers[0]`) is replaced by each update; drags and
/// wheel turns accumulate until a step takes them.
#[derive(Default)]
pub struct UserInput {
    pub frame: InputFrame,
    /// Switch which controller the keyboard drives.
    pub toggle: bool,
}

impl UserInput {
    /// Fold a new window input frame in: held state replaced, motion added.
    pub fn update(&mut self, f: &InputFrame, toggle: bool) {
        let acc = &mut self.frame;
        let old = *acc;
        *acc = *f;
        acc.mouse_dx += old.mouse_dx;
        acc.mouse_dy += old.mouse_dy;
        acc.pan_dx += old.pan_dx;
        acc.pan_dy += old.pan_dy;
        acc.zoom += old.zoom;
        acc.hand_dx += old.hand_dx;
        acc.hand_dy += old.hand_dy;
        acc.hand_push += old.hand_push;
        acc.hand_turn_dx += old.hand_turn_dx;
        acc.hand_turn_dy += old.hand_turn_dy;
        acc.hand_reset |= old.hand_reset;
        self.toggle |= toggle;
    }

    fn take(&mut self) -> (InputFrame, bool) {
        let f = self.frame;
        let a = &mut self.frame;
        a.mouse_dx = 0.0;
        a.mouse_dy = 0.0;
        a.pan_dx = 0.0;
        a.pan_dy = 0.0;
        a.zoom = 0.0;
        a.hand_dx = 0.0;
        a.hand_dy = 0.0;
        a.hand_push = 0.0;
        a.hand_turn_dx = 0.0;
        a.hand_turn_dy = 0.0;
        a.hand_reset = false;
        (f, std::mem::take(&mut self.toggle))
    }
}

fn env_f32(name: &str) -> f32 {
    std::env::var(name).ok().and_then(|s| s.parse().ok()).unwrap_or(0.0)
}

/// Steps the simulated user with everything that drives it: the window's
/// keyboard and mouse, the gamepad, the Input tab, the control API, and the
/// test hooks (XRMIMIC_TEST_TURN / _MOVE / _CONTROLLERS).
pub struct Driver {
    test_turn: f32,
    test_move: f32,
    test_controllers: bool,
}

impl Driver {
    /// Reads the test hooks; XRMIMIC_TEST_HAND_PUT puts the right controller
    /// down at x,y,z (STAGE) at once, as Ctrl + drags would.
    pub fn new(sim: &Mutex<SimState>) -> Driver {
        if let Some(p) = std::env::var("XRMIMIC_TEST_HAND_PUT").ok().and_then(|v| {
            let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (n.len() == 3).then(|| xrmimic_core::math::Vec3::new(n[0], n[1], n[2]))
        }) {
            sim.lock().unwrap().placed[RIGHT] = Some(xrmimic_core::math::Pose::new(xrmimic_core::math::Quat::IDENTITY, p));
        }
        Driver {
            test_turn: env_f32("XRMIMIC_TEST_TURN"),
            test_move: env_f32("XRMIMIC_TEST_MOVE"),
            test_controllers: std::env::var_os("XRMIMIC_TEST_CONTROLLERS").is_some(),
        }
    }

    /// One step of `dt` seconds with the input gathered since the last.
    pub fn step(&self, sim: &Mutex<SimState>, shared: &Shared, dt: f32) {
        let (mut f, mut toggle) = shared.input.lock().unwrap().take();
        // The scene's keys and mouse as the control API drives them.
        {
            let (c, t) = shared.control_scene.lock().unwrap().frame(true);
            crate::sceneinput::add_frame(&mut f, &c);
            toggle |= t;
        }
        let mut s = sim.lock().unwrap();
        if toggle {
            s.toggle_active_controller();
        }
        // The keyboard drives the active controller.
        let kb = f.controllers[0];
        f.controllers = [ControllerInput::default(); 2];
        f.controllers[s.active_controller] = kb;
        {
            let pad = gamepad::state();
            for h in [LEFT, RIGHT] {
                f.controllers[h] = f.controllers[h].merge(pad.controllers[h]);
            }
            f.turn_rate += pad.turn_rate;
            f.move_forward += pad.move_forward;
            f.move_right += pad.move_right;
        }
        // Held inputs: the Input tab's, and the control API's.
        let tab = *shared.tab_input.lock().unwrap();
        let control = *shared.control_input.lock().unwrap();
        for h in [LEFT, RIGHT] {
            f.controllers[h] = f.controllers[h].merge(tab[h]).merge(control[h]);
        }
        f.turn_rate += self.test_turn;
        f.move_forward += self.test_move;
        if self.test_controllers {
            // Right: trigger fully pulled and A held. Left: stick pushed down-right, grip squeezed.
            let t = [
                ControllerInput { thumbstick: [0.5, -1.0], squeeze: 1.0, ..Default::default() },
                ControllerInput { trigger: 1.0, button_lower: true, ..Default::default() },
            ];
            for h in [LEFT, RIGHT] {
                f.controllers[h] = f.controllers[h].merge(t[h]);
            }
        }
        s.step(&f, dt);
    }
}

/// Whether a gamepad drives the user: not in automation, where one lying on
/// the desk would mix into a test, unless XRMIMIC_GAMEPAD says so (0 or 1).
fn gamepad_wanted(var: Option<String>, automated: bool) -> bool {
    match var.as_deref() {
        None | Some("") => !automated,
        Some(v) => v != "0",
    }
}

/// The simulated user's thread: steps the user every few milliseconds in
/// real time, unless the frame-stepped clock steps it per frame instead
/// (`Shared::stepped`, crate::headset); feeds the gamepad's motors.
pub fn spawn(sim: Arc<Mutex<SimState>>, shared: Arc<Shared>, driver: Arc<Driver>) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("xrmimic-user".into())
        .spawn(move || {
            let mut last = Instant::now();
            // The gamepad: read here (gilrs wants one thread), its motors
            // following the hands' haptics: strong motor, left hand.
            let mut pads = gamepad::Pads::new(gamepad_wanted(std::env::var("XRMIMIC_GAMEPAD").ok(), crate::settings::automated()));
            let mut rumble = [0.0f32; 2];
            while !shared.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(4));
                let now = Instant::now();
                let dt = (now - last).as_secs_f32().min(0.25);
                last = now;
                if !shared.stepped.load(Ordering::Relaxed) {
                    driver.step(&sim, &shared, dt);
                }
                pads.update();
                let now = shared.now();
                let h = *shared.haptics.lock().unwrap();
                let want = [LEFT, RIGHT].map(|i| h[i].amplitude(now));
                if want != rumble {
                    rumble = want;
                    pads.rumble(want);
                }
            }
            if rumble != [0.0, 0.0] {
                pads.rumble([0.0, 0.0]);
            }
        })
        .ok()
}

/// The first connected gamepad, through compushady (gilrs): mapped like a
/// pair of Touch controllers. On Windows a pad's input arrives only while a
/// window of this process has focus (the headset window counts).
mod gamepad {
    use crate::shared::Mutex;
    use compushady::utils::gamepad::{GamepadAxis as A, GamepadButton as B, GamepadState, Gamepads};
    use std::time::Duration;
    use xrmimic_core::sim::{ControllerInput, InputFrame, LEFT, RIGHT};

    /// The pad's latest frame, for whichever thread steps the user.
    static LATEST: Mutex<Option<InputFrame>> = Mutex::new(None);

    /// The pads, owned by the user's thread.
    pub struct Pads(Option<Gamepads>);

    impl Pads {
        pub fn new(wanted: bool) -> Pads {
            if !wanted {
                crate::xlog!("gamepads off (XRMIMIC_GAMEPAD=1 turns them on)");
                return Pads(None);
            }
            Pads(Gamepads::new().map_err(|e| crate::xlog!("no gamepads: {e}")).ok())
        }

        /// Read the pads; the first connected one becomes the latest frame.
        pub fn update(&mut self) {
            let Some(g) = &mut self.0 else { return };
            g.update();
            let f = g.iter().find(|p| p.connected()).map(|p| frame(&p.state())).unwrap_or_default();
            *LATEST.lock().unwrap() = Some(f);
        }

        /// The first connected pad's motors (strong, weak), 0..1; zeros stop them.
        pub fn rumble(&mut self, motors: [f32; 2]) {
            let Some(g) = &mut self.0 else { return };
            let Some(id) = g.iter().find(|p| p.connected() && p.rumble_supported()).map(|p| p.id()) else { return };
            // Renewed while the haptics change; a long hold renews it too.
            let _ = g.rumble(id, motors[0], motors[1], Duration::from_secs(10));
        }
    }

    /// The pad's latest frame.
    pub fn state() -> InputFrame {
        LATEST.lock().unwrap().unwrap_or_default()
    }

    /// A pad's state as the simulated user's input.
    pub fn frame(p: &GamepadState) -> InputFrame {
        let down = |b: B| p.down >> b.0 & 1 != 0;
        let axis = |a: A| p.axes[a.0 as usize];
        let stick = |x: f32, y: f32| {
            let m = x.hypot(y);
            if m < 0.24 {
                [0.0, 0.0]
            } else {
                let s = ((m - 0.24) / 0.76).min(1.0) / m;
                [x * s, y * s]
            }
        };
        let trig = |t: f32| if t < 0.12 { 0.0 } else { t.min(1.0) };
        let squeeze = |b: B| if down(b) { 1.0 } else { 0.0 };
        let mut f = InputFrame::default();
        f.controllers[LEFT] = ControllerInput {
            thumbstick: stick(axis(A::LEFT_X), axis(A::LEFT_Y)),
            trigger: trig(axis(A::LEFT_TRIGGER)),
            squeeze: squeeze(B::LEFT_BUMPER),
            button_lower: down(B::WEST),
            button_upper: down(B::NORTH),
            thumbstick_click: down(B::LEFT_STICK),
            menu: down(B::START),
            ..Default::default()
        };
        f.controllers[RIGHT] = ControllerInput {
            thumbstick: stick(axis(A::RIGHT_X), axis(A::RIGHT_Y)),
            trigger: trig(axis(A::RIGHT_TRIGGER)),
            squeeze: squeeze(B::RIGHT_BUMPER),
            button_lower: down(B::SOUTH),
            button_upper: down(B::EAST),
            thumbstick_click: down(B::RIGHT_STICK),
            ..Default::default()
        };
        // D-pad walks and turns the head itself (the sticks belong to the app).
        f.move_forward = (down(B::DPAD_UP) as i32 - down(B::DPAD_DOWN) as i32) as f32;
        f.turn_rate = (down(B::DPAD_LEFT) as i32 - down(B::DPAD_RIGHT) as i32) as f32 * 1.5;
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_maps_like_touch_controllers() {
        use compushady::utils::gamepad::{GamepadAxis as A, GamepadButton as B, GamepadState};
        let mut p = GamepadState { connected: 1, ..Default::default() };
        for b in [B::SOUTH, B::WEST, B::LEFT_BUMPER, B::START, B::DPAD_UP, B::DPAD_RIGHT] {
            p.down |= 1 << b.0;
        }
        p.axes[A::LEFT_X.0 as usize] = 0.1; // inside the dead zone
        p.axes[A::RIGHT_Y.0 as usize] = 1.0;
        p.axes[A::LEFT_TRIGGER.0 as usize] = 0.05; // below the threshold
        p.axes[A::RIGHT_TRIGGER.0 as usize] = 0.8;
        let f = gamepad::frame(&p);
        let (l, r) = (f.controllers[LEFT], f.controllers[RIGHT]);
        assert_eq!(l.thumbstick, [0.0, 0.0]);
        assert_eq!(r.thumbstick, [0.0, 1.0]);
        assert_eq!((l.trigger, r.trigger), (0.0, 0.8));
        assert_eq!((l.squeeze, r.squeeze), (1.0, 0.0));
        assert!(l.button_lower && !l.button_upper && l.menu);
        assert!(r.button_lower && !r.button_upper);
        assert_eq!((f.move_forward, f.turn_rate), (1.0, -1.5));
        assert_eq!(gamepad::frame(&GamepadState::default()).controllers[LEFT].squeeze, 0.0);
    }

    #[test]
    fn no_gamepad_in_automation_unless_asked_for() {
        for unset in [None, Some(String::new())] {
            assert!(gamepad_wanted(unset.clone(), false) && !gamepad_wanted(unset, true));
        }
        assert!(gamepad_wanted(Some("1".into()), true) && !gamepad_wanted(Some("0".into()), false));
    }

    #[test]
    fn drags_accumulate_and_held_state_is_replaced() {
        let mut u = UserInput::default();
        u.update(&InputFrame { mouse_dx: 3.0, zoom: 1.0, move_forward: 1.0, ..Default::default() }, false);
        u.update(&InputFrame { mouse_dx: 2.0, move_forward: 0.0, ..Default::default() }, true);
        let (f, toggle) = u.take();
        assert_eq!((f.mouse_dx, f.zoom, f.move_forward), (5.0, 1.0, 0.0));
        assert!(toggle);
        let (f, toggle) = u.take();
        assert_eq!((f.mouse_dx, f.zoom), (0.0, 0.0), "taken once");
        assert!(!toggle);
    }
}
