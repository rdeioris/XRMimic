//! The keyboard and mouse on the scene (the picture, not the interface over
//! it), as the headset window's user moves: drags look around, pan, move and
//! turn the active controller; the wheel zooms; WASD/QE walk; the keys drive
//! the keyboard controller. Platform neutral: a window gives it its keys and
//! mouse as they happen, and takes an input frame for the simulated user
//! (crate::simthread::UserInput) once per frame.

use xrmimic_core::sim::{ControllerInput, InputFrame};

/// What a drag on the scene does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    Look,
    Pan,
    /// Ctrl + left drag: move the active controller.
    Hand,
    /// Ctrl + right drag: turn it.
    HandTurn,
}

/// The keys the scene knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    W,
    A,
    S,
    D,
    Q,
    E,
    I,
    J,
    K,
    L,
    F,
    G,
    M,
    H,
    P,
    R,
    One,
    Two,
    Three,
    Shift,
    Ctrl,
    Left,
    Right,
    Tab,
    F9,
}

const KEYS: usize = Key::F9 as usize + 1;

impl Key {
    /// A key by its name, as scripts and the control API give it: a letter
    /// ("w"), a digit ("1"), "shift", "ctrl", "left", "right", "tab", "f9".
    pub fn from_name(name: &str) -> Option<Key> {
        use Key::*;
        Some(match name.to_ascii_lowercase().as_str() {
            "w" => W,
            "a" => A,
            "s" => S,
            "d" => D,
            "q" => Q,
            "e" => E,
            "i" => I,
            "j" => J,
            "k" => K,
            "l" => L,
            "f" => F,
            "g" => G,
            "m" => M,
            "h" => H,
            "p" => P,
            "r" => R,
            "1" => One,
            "2" => Two,
            "3" => Three,
            "shift" => Shift,
            "ctrl" | "control" => Ctrl,
            "left" => Left,
            "right" => Right,
            "tab" => Tab,
            "f9" => F9,
            _ => return None,
        })
    }
}

impl Drag {
    /// "look", "pan", "hand" (Ctrl + left drag), "hand_turn" (Ctrl + right drag).
    pub fn from_name(name: &str) -> Option<Drag> {
        Some(match name {
            "look" => Drag::Look,
            "pan" => Drag::Pan,
            "hand" => Drag::Hand,
            "hand_turn" => Drag::HandTurn,
            _ => return None,
        })
    }
}

/// Add `more` to `into`: motion summed, held axes summed and kept in
/// [-1, 1], presses and controllers combined.
pub fn add_frame(into: &mut InputFrame, more: &InputFrame) {
    into.mouse_dx += more.mouse_dx;
    into.mouse_dy += more.mouse_dy;
    into.pan_dx += more.pan_dx;
    into.pan_dy += more.pan_dy;
    into.zoom += more.zoom;
    into.move_right = (into.move_right + more.move_right).clamp(-1.0, 1.0);
    into.move_up = (into.move_up + more.move_up).clamp(-1.0, 1.0);
    into.move_forward = (into.move_forward + more.move_forward).clamp(-1.0, 1.0);
    into.sprint |= more.sprint;
    into.turn_rate += more.turn_rate;
    for (c, m) in into.controllers.iter_mut().zip(more.controllers) {
        *c = c.merge(m);
    }
    into.hand_dx += more.hand_dx;
    into.hand_dy += more.hand_dy;
    into.hand_push += more.hand_push;
    into.hand_turn_dx += more.hand_turn_dx;
    into.hand_turn_dy += more.hand_turn_dy;
    into.hand_reset |= more.hand_reset;
}

/// A press that does something once, for the window to carry out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// H: put the controllers down / pick them up (tracked hands).
    ToggleHands,
    /// P: take the headset off / put it back on.
    Presence,
    /// F9: start or stop recording the user.
    Record,
}

/// The scene's input between two frames.
#[derive(Default)]
pub struct Scene {
    keys: [bool; KEYS],
    mouse: [f32; 2],
    pan: [f32; 2],
    zoom: f32,
    /// The active controller's own motion (see InputFrame::hand_dx).
    hand: [f32; 5],
    hand_reset: bool,
    /// A drag in progress: what it does and the last cursor position.
    drag: Option<(Drag, f32, f32)>,
    /// Tab: the keys drive the other hand.
    toggle: bool,
}

impl Scene {
    /// A key went down (`repeat`: held, the system repeating it) or up.
    pub fn key(&mut self, key: Key, down: bool, repeat: bool) -> Option<Action> {
        self.keys[key as usize] = down;
        if !down || repeat {
            return None;
        }
        match key {
            Key::Tab => self.toggle = true,
            // R: the active controller follows the head again.
            Key::R => self.hand_reset = true,
            Key::H => return Some(Action::ToggleHands),
            Key::P => return Some(Action::Presence),
            Key::F9 => return Some(Action::Record),
            _ => {}
        }
        None
    }

    /// A button went down on the scene at `at` (pixels): a drag starts.
    /// With Ctrl the drag moves (left) or turns (right) the active controller.
    pub fn press(&mut self, left: bool, at: (f32, f32)) {
        let kind = match (left, self.keys[Key::Ctrl as usize]) {
            (true, false) => Drag::Look,
            (false, false) => Drag::Pan,
            (true, true) => Drag::Hand,
            (false, true) => Drag::HandTurn,
        };
        self.drag = Some((kind, at.0, at.1));
    }

    /// The cursor is at `at`: a drag goes on.
    pub fn moved(&mut self, at: (f32, f32)) {
        let Some((kind, lx, ly)) = self.drag else { return };
        let (dx, dy) = (at.0 - lx, at.1 - ly);
        let (to, i) = match kind {
            Drag::Look => (&mut self.mouse[..], 0),
            Drag::Pan => (&mut self.pan[..], 0),
            Drag::Hand => (&mut self.hand[..], 0),
            Drag::HandTurn => (&mut self.hand[..], 3),
        };
        to[i] += dx;
        to[i + 1] += dy;
        self.drag = Some((kind, at.0, at.1));
    }

    /// A button came up: its drag ends.
    pub fn release(&mut self, left: bool) {
        let kinds = if left { [Drag::Look, Drag::Hand] } else { [Drag::Pan, Drag::HandTurn] };
        if self.drag.is_some_and(|(k, _, _)| kinds.contains(&k)) {
            self.drag = None;
        }
    }

    /// The wheel turned (notches, away from the user positive): zoom, or with
    /// Ctrl push the active controller along the gaze.
    pub fn wheel(&mut self, notches: f32) {
        if self.keys[Key::Ctrl as usize] {
            self.hand[2] += notches;
        } else {
            self.zoom += notches;
        }
    }

    /// The window lost the keys: nothing stays held, the drag ends.
    pub fn lose(&mut self) {
        self.keys = [false; KEYS];
        self.drag = None;
    }

    /// A whole drag of (dx, dy) pixels at once, as a press, a move and a
    /// release would make it (the control API's drags).
    pub fn drag_by(&mut self, kind: Drag, dx: f32, dy: f32) {
        let (to, i) = match kind {
            Drag::Look => (&mut self.mouse[..], 0),
            Drag::Pan => (&mut self.pan[..], 0),
            Drag::Hand => (&mut self.hand[..], 0),
            Drag::HandTurn => (&mut self.hand[..], 3),
        };
        to[i] += dx;
        to[i + 1] += dy;
    }

    /// Let go of every key (the drag in progress ends too).
    pub fn release_all(&mut self) {
        self.lose();
    }

    /// The keys held, by name.
    pub fn held(&self) -> Vec<&'static str> {
        const NAMES: [&str; KEYS] = [
            "w", "a", "s", "d", "q", "e", "i", "j", "k", "l", "f", "g", "m", "h", "p", "r", "1", "2", "3", "shift", "ctrl",
            "left", "right", "tab", "f9",
        ];
        (0..KEYS).filter(|&i| self.keys[i]).map(|i| NAMES[i]).collect()
    }

    /// A drag on the scene is going on.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// This frame's input for the simulated user (keyboard controller in slot
    /// 0, the caller's sink moves it to the active one) and whether the keys
    /// change hands; the motion since the last frame is taken. Unfocused, the
    /// frame is empty (motion still taken).
    pub fn frame(&mut self, focused: bool) -> (InputFrame, bool) {
        let f = if focused { self.input_frame() } else { InputFrame::default() };
        self.mouse = [0.0; 2];
        self.pan = [0.0; 2];
        self.zoom = 0.0;
        self.hand = [0.0; 5];
        self.hand_reset = false;
        (f, std::mem::take(&mut self.toggle))
    }

    fn input_frame(&self) -> InputFrame {
        let k = |key: Key| self.keys[key as usize];
        let axis = |pos: Key, neg: Key| (k(pos) as i32 - k(neg) as i32) as f32;
        let mut f = InputFrame {
            mouse_dx: self.mouse[0],
            mouse_dy: self.mouse[1],
            pan_dx: self.pan[0],
            pan_dy: self.pan[1],
            zoom: self.zoom,
            hand_dx: self.hand[0],
            hand_dy: self.hand[1],
            hand_push: self.hand[2],
            hand_turn_dx: self.hand[3],
            hand_turn_dy: self.hand[4],
            hand_reset: self.hand_reset,
            move_forward: axis(Key::W, Key::S),
            move_right: axis(Key::D, Key::A),
            move_up: axis(Key::E, Key::Q),
            sprint: k(Key::Shift),
            turn_rate: axis(Key::Left, Key::Right) * 1.5,
            ..Default::default()
        };
        f.controllers[0] = ControllerInput {
            thumbstick: [axis(Key::L, Key::J), axis(Key::I, Key::K)],
            trigger: if k(Key::F) { 1.0 } else { 0.0 },
            squeeze: if k(Key::G) { 1.0 } else { 0.0 },
            button_lower: k(Key::One),
            button_upper: k(Key::Two),
            thumbstick_click: k(Key::Three),
            menu: k(Key::M),
            ..Default::default()
        };
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_drags_by_name() {
        // Every name a script or the control API can hold comes back as itself.
        let names = [
            "w", "a", "s", "d", "q", "e", "i", "j", "k", "l", "f", "g", "m", "h", "p", "r", "1", "2", "3", "shift", "ctrl",
            "left", "right", "tab", "f9",
        ];
        for n in names {
            let mut s = Scene::default();
            s.key(Key::from_name(n).unwrap_or_else(|| panic!("{n}")), true, false);
            assert_eq!(s.held(), vec![n]);
        }
        assert_eq!(Key::from_name("Control"), Key::from_name("ctrl"));
        assert!(Key::from_name("nokey").is_none());
        let mut s = Scene::default();
        s.key(Key::W, true, false);
        s.drag_by(Drag::from_name("look").unwrap(), 10.0, -4.0);
        s.drag_by(Drag::from_name("hand_turn").unwrap(), 2.0, 0.0);
        assert!(Drag::from_name("spin").is_none());
        let (f, _) = s.frame(true);
        assert_eq!((f.mouse_dx, f.mouse_dy, f.hand_turn_dx, f.move_forward), (10.0, -4.0, 2.0, 1.0));
        // The drag is taken by the frame; the key stays held until released.
        let (f, _) = s.frame(true);
        assert_eq!((f.mouse_dx, f.move_forward), (0.0, 1.0));
        s.release_all();
        assert!(s.held().is_empty());
        let mut sum = InputFrame { move_forward: 1.0, ..Default::default() };
        add_frame(&mut sum, &InputFrame { mouse_dx: 3.0, sprint: true, ..Default::default() });
        assert_eq!((sum.move_forward, sum.mouse_dx, sum.sprint), (1.0, 3.0, true));
    }

    #[test]
    fn drags_look_pan_and_move_the_hand() {
        let mut s = Scene::default();
        s.press(true, (10.0, 10.0));
        s.moved((14.0, 7.0));
        s.moved((20.0, 5.0));
        let (f, _) = s.frame(true);
        assert_eq!((f.mouse_dx, f.mouse_dy), (10.0, -5.0));
        let (f, _) = s.frame(true);
        assert_eq!((f.mouse_dx, f.mouse_dy), (0.0, 0.0), "motion is taken once");
        // A right button coming up does not end a left drag.
        s.release(false);
        assert!(s.dragging());
        s.release(true);
        assert!(!s.dragging());
        s.moved((40.0, 40.0));
        assert_eq!(s.frame(true).0.mouse_dx, 0.0);

        s.press(false, (0.0, 0.0));
        s.moved((3.0, 4.0));
        let f = s.frame(true).0;
        assert_eq!((f.pan_dx, f.pan_dy, f.mouse_dx), (3.0, 4.0, 0.0));
        s.release(false);

        s.key(Key::Ctrl, true, false);
        s.press(true, (0.0, 0.0));
        s.moved((2.0, 1.0));
        s.release(true);
        s.press(false, (0.0, 0.0));
        s.moved((-1.0, 5.0));
        s.wheel(2.0);
        let f = s.frame(true).0;
        assert_eq!([f.hand_dx, f.hand_dy, f.hand_push, f.hand_turn_dx, f.hand_turn_dy], [2.0, 1.0, 2.0, -1.0, 5.0]);
        s.key(Key::Ctrl, false, false);
        s.wheel(-1.0);
        assert_eq!(s.frame(true).0.zoom, -1.0);
    }

    #[test]
    fn keys_walk_and_drive_the_controller() {
        let mut s = Scene::default();
        for k in [Key::W, Key::D, Key::Q, Key::Shift, Key::Left, Key::L, Key::K, Key::F, Key::Two, Key::M] {
            assert_eq!(s.key(k, true, false), None);
        }
        let (f, toggle) = s.frame(true);
        assert_eq!((f.move_forward, f.move_right, f.move_up, f.sprint, f.turn_rate), (1.0, 1.0, -1.0, true, 1.5));
        let c = f.controllers[0];
        assert_eq!((c.thumbstick, c.trigger, c.squeeze), ([1.0, -1.0], 1.0, 0.0));
        assert!(c.button_upper && c.menu && !c.button_lower && !c.thumbstick_click && !toggle);
        // Held keys stay held from frame to frame, until they come up.
        assert_eq!(s.frame(true).0.move_forward, 1.0);
        s.key(Key::W, false, false);
        assert_eq!(s.frame(true).0.move_forward, 0.0);
        // Unfocused: nothing moves.
        assert_eq!(s.frame(false).0.move_right, 0.0);
        s.lose();
        assert_eq!(s.frame(true).0.move_right, 0.0);
    }

    #[test]
    fn presses_act_once() {
        let mut s = Scene::default();
        assert_eq!(s.key(Key::H, true, false), Some(Action::ToggleHands));
        assert_eq!(s.key(Key::H, true, true), None, "a repeat does nothing");
        assert_eq!(s.key(Key::P, true, false), Some(Action::Presence));
        assert_eq!(s.key(Key::F9, true, false), Some(Action::Record));
        s.key(Key::Tab, true, false);
        s.key(Key::Tab, true, true);
        s.key(Key::R, true, false);
        let (f, toggle) = s.frame(true);
        assert!(toggle && f.hand_reset);
        let (f, toggle) = s.frame(true);
        assert!(!toggle && !f.hand_reset);
    }
}
