//! The inspector's Input tab: each hand's controls, to press, pull and move
//! by hand. What is set here is held until changed, and combines with the
//! keyboard and gamepad (the larger value, any press). "Hands" (or H) puts
//! the controllers down.

use super::*;
use xrmimic_core::bindings::{hand_inputs, inputs, read, resolve, write, InputRow, Kind, Source, Value};
use xrmimic_core::device::{CONTROLLERS, HAND_PROFILES};
use xrmimic_core::dpad::{self, DpadOn};
use xrmimic_core::math::{Pose, Vec3};
use xrmimic_core::sim::ControllerInput;

/// One control of one hand.
struct Item {
    row: InputRow,
    /// "Trigger".
    name: String,
    /// "trigger/value, trigger/click".
    path: String,
    /// The app's actions on it.
    actions: String,
}

/// What the controls are for; when it changes they are made anew.
#[derive(Clone, Default, PartialEq)]
struct For {
    profile: String,
    attached: bool,
    hands: bool,
    bound: Vec<(String, String)>,
}

pub struct Panel {
    now: Option<For>,
    items: [Vec<Item>; 2],
    /// What the tab holds on each hand.
    held: [ControllerInput; 2],
    /// Tests: inputs to set once the app's profile is known.
    test: Option<String>,
}

impl Panel {
    pub fn new() -> Panel {
        Panel {
            now: None,
            items: Default::default(),
            held: [ControllerInput::default(); 2],
            test: std::env::var("XRMIMIC_TEST_INPUT").ok(),
        }
    }

    /// The profile the app's session reports (before any app attached: the
    /// device's controllers).
    fn current(shared: &Shared) -> For {
        let attached = shared.attached.load(Ordering::SeqCst);
        let hands = shared.hands.load(Ordering::SeqCst);
        let profile = if !attached && !hands {
            crate::devstore::current().controllers
        } else {
            shared.profile.lock().unwrap().clone()
        };
        For { profile, attached, hands, bound: shared.bound.lock().unwrap().clone() }
    }

    /// Every frame, whether the tab shows or not.
    pub fn tick(&mut self, shared: &Shared) {
        let now = Panel::current(shared);
        if self.now.as_ref() != Some(&now) {
            // Other actions on the same controls: what is held stays.
            let same = |a: &For| (&a.profile, a.hands, a.attached) == (&now.profile, now.hands, now.attached);
            if !self.now.as_ref().is_some_and(same) {
                self.held = [ControllerInput::default(); 2];
                self.publish(shared);
            }
            self.items = [LEFT, RIGHT].map(|h| items(&now, h));
            self.now = Some(now);
        }
        if shared.attached.load(Ordering::SeqCst) {
            if let Some(t) = self.test.take() {
                self.set_for_test(&t, shared);
            }
        }
    }

    /// Hand what is held to the simulated user.
    fn publish(&self, shared: &Shared) {
        *shared.tab_input.lock().unwrap() = self.held;
    }

    pub fn draw(&mut self, ui: &mut Ui, view: Rect, now: &Now, shared: &Shared, sim: &Mutex<SimState>) {
        let Some(at) = self.now.clone() else { return };
        let (controllers, placed, gaze, palms) = {
            let s = sim.lock().unwrap();
            (s.controllers, s.placed.map(|p| p.is_some()), (s.gaze_yaw, s.gaze_pitch), [s.palm_pose(LEFT), s.palm_pose(RIGHT)])
        };
        let haptics = *shared.haptics.lock().unwrap();
        let dpads = shared.dpad.lock().unwrap().clone();
        let time = shared.now();

        let id = Id::of("input");
        let top = ui.scroll(id, view);
        let area = view.inset_xy(13.0, 0.0);
        let mut y = view.y + 4.0 - top;

        // What is in the user's hands.
        let (title, sub) = title(&at);
        let hands_w = ui.width("Hands", Font::Small);
        let sx = area.right() - 40.0;
        let tw = sx - 10.0 - hands_w - 10.0 - area.x;
        ui.text(Rect::new(area.x, y, tw, 18.0), &title, Font::Strong, TEXT);
        ui.text(Rect::new(area.x, y + 18.0, tw, 16.0), &sub, Font::Mono, TEXT2);
        ui.text(Rect::new(sx - 10.0 - hands_w, y + 5.0, hands_w + 1.0, 24.0), "Hands", Font::Small, TEXT2);
        let resp = ui.switch(id.with(1), sx, y + 5.0, at.hands);
        ui.tip(resp, Rect::new(sx, y + 5.0, 40.0, 24.0), "Put the controllers down and use tracked hands (H)");
        if resp.clicked {
            shared.hands.fetch_xor(true, Ordering::SeqCst);
        }
        y += 34.0 + 12.0;

        // The hands, side by side, as tall as the taller.
        let mut changed = false;
        let tall = ui.tall(id.with(2), 300.0).max(ui.tall(id.with(3), 300.0));
        let cols = Rect::new(area.x, y, area.w, tall).columns(2, 10.0);
        for hand in [LEFT, RIGHT] {
            let key = id.with(1000 * (hand + 1));
            let card = cols[hand];
            let active = now.active == hand && !at.hands;
            let lit = ui.ease(key, 0, if active { 1.0 } else { 0.0 });
            ui.card(card, CARD, CARD_LINE.mix(BLUE, lit));
            let c = card.inset_xy(10.0, 0.0);
            let mut cy = card.y + 10.0;

            // Which hand; a click gives it the keys.
            let head = Rect::new(c.x, cy, c.w, 24.0);
            let resp = ui.hit(key, head);
            ui.tip(resp, head, "Drive this hand with the keys (Tab)");
            if resp.clicked && now.active != hand {
                platform::switch_hand();
            }
            ui.text(head, if hand == LEFT { "Left" } else { "Right" }, Font::Strong, TEXT);
            let (note, color) = match (placed[hand], active) {
                (true, _) => ("Put down, R returns it", AMBER),
                (false, true) => ("Keys", ICE),
                _ => ("", ICE),
            };
            ui.text_in(head, note, Font::CaptionStrong, color, Align::Right);
            cy += 30.0;

            for (i, it) in self.items[hand].iter().enumerate() {
                let iid = key.with(1 + i);
                match it.row.kind {
                    Kind::Axis => {
                        let v = read(&controllers[hand], it.row.source).as_float();
                        ui.text(Rect::new(c.x, cy, c.w - 34.0, 18.0), &it.name, Font::Body, TEXT);
                        let text = format!("{v:.2}");
                        ui.text_in(Rect::new(c.x, cy, c.w, 18.0), &text, Font::Body, TEXT2, Align::Right);
                        let r = Rect::new(c.x, cy + 18.0, c.w, 22.0);
                        if let Some(v) = ui.slider(iid, r, v) {
                            write(&mut self.held[hand], it.row.source, Value::Float(v));
                            changed = true;
                        }
                        cy += 40.0;
                        cy = under(ui, it, c, cy) + 8.0;
                    }
                    Kind::Stick => {
                        let v = read(&controllers[hand], it.row.source).as_vec2();
                        let r = Rect::new(c.x, cy, 56.0, 56.0);
                        if let Some(v) = ui.pad(iid, r, v) {
                            write(&mut self.held[hand], it.row.source, Value::Vec2(v));
                            changed = true;
                        }
                        let resp = Resp { hover: ui.input.mouse.is_some_and(|p| r.contains(p)) && !ui.input.down, ..Default::default() };
                        ui.tip(resp, r, "Drag the dot. A double click puts it back in the middle.");
                        let t = Rect::new(r.right() + 10.0, cy + 2.0, c.right() - r.right() - 10.0, 18.0);
                        ui.text(t, &it.name, Font::Body, TEXT);
                        let text = format!("{:.2}, {:.2}", v[0], v[1]);
                        ui.text(t.shifted(0.0, 18.0), &text, Font::Small, TEXT2);
                        if !it.actions.is_empty() {
                            ui.text(t.shifted(0.0, 35.0), &it.actions, Font::Caption, ICE);
                        }
                        cy += 56.0 + 10.0;
                    }
                    Kind::Button => {}
                }
            }

            // The buttons, in rows.
            let (mut x, h, gap) = (c.x, 30.0, 6.0);
            let mut any = false;
            for (i, it) in self.items[hand].iter().enumerate().filter(|(_, it)| it.row.kind == Kind::Button) {
                let on = read(&controllers[hand], it.row.source).as_bool();
                let w = (ui.width(&it.name, Font::SmallStrong) + 20.0).max(34.0).min(c.w);
                if x + w > c.right() + 0.5 && x > c.x {
                    x = c.x;
                    cy += h + gap;
                }
                let r = Rect::new(x, cy, w, h);
                let resp = key_button(ui, key.with(1 + i), r, &it.name, on);
                let tip = match it.actions.is_empty() {
                    true => it.path.clone(),
                    false => format!("{}\n{}", it.path, it.actions),
                };
                ui.tip(resp, r, &tip);
                if resp.clicked {
                    let held = read(&self.held[hand], it.row.source).as_bool();
                    write(&mut self.held[hand], it.row.source, Value::Bool(!held));
                    changed = true;
                }
                x += w + gap;
                any = true;
            }
            if any {
                cy += h + 10.0;
            }

            // What the app plays on it.
            let h = &haptics[hand];
            let amp = h.shown(time);
            ui.text(Rect::new(c.x, cy, c.w, 16.0), "Haptics", Font::Small, TEXT2);
            let state = match (amp > 0.0, h.count) {
                (true, _) => format!("{amp:.2}"),
                (false, 0) => "none yet".into(),
                (false, n) => format!("{n} sent"),
            };
            let color = if amp > 0.0 { AMBER } else { TEXT2 };
            ui.text_in(Rect::new(c.x, cy, c.w, 16.0), &state, Font::Small, color, Align::Right);
            cy += 20.0;
            ui.fill(Rect::new(c.x, cy, c.w, 4.0), 2.0, TRACK.faded(0.6));
            let w = ui.ease(key, 5, amp) * c.w;
            if w > 1.0 {
                ui.fill(Rect::new(c.x, cy, w.max(4.0), 4.0), 2.0, AMBER);
            }
            cy += 10.0;
            if let (true, Some((v, _))) = (h.count > 0, h.last) {
                let text = format!("Last: {}", v.describe());
                cy += ui.wrapped(Rect::new(c.x, cy, c.w, 0.0), &text, Font::Caption, TEXT2) + 4.0;
            }
            let (a, b) = palm(hand, &palms[hand]);
            ui.text(Rect::new(c.x, cy, c.w, 15.0), &a, Font::Caption, TEXT3);
            ui.text(Rect::new(c.x, cy + 15.0, c.w, 15.0), &b, Font::Caption, TEXT3);
            cy += 34.0;

            if self.held[hand] != ControllerInput::default() {
                cy += 2.0;
                let r = Rect::new(c.x, cy, c.w, 28.0);
                let resp = ui.button(key.with(900), r, None, "Let go of everything", Look::Plain, true);
                if resp.clicked {
                    self.held[hand] = ControllerInput::default();
                    changed = true;
                }
                cy += 28.0;
            }
            ui.set_tall(id.with(2 + hand), cy + 10.0 - card.y);
        }
        y += tall + 12.0;

        let eyes = if gaze == (0.0, 0.0) {
            "straight ahead".to_string()
        } else {
            format!("{:+.1}\u{b0} across, {:+.1}\u{b0} up", gaze.0.to_degrees(), gaze.1.to_degrees())
        };
        for (what, value) in [("Gaze", eyes), ("D-pad", dpad_text(&dpads))] {
            ui.text(Rect::new(area.x, y, 60.0, 18.0), what, Font::Small, TEXT2);
            ui.text_in(Rect::new(area.x + 60.0, y, area.w - 60.0, 18.0), &value, Font::Small, TEXT, Align::Right);
            y += 22.0;
        }
        y += 6.0;
        let note = "What you set here is held until you change it, together with the keyboard and gamepad.";
        y += ui.wrapped(Rect::new(area.x, y, area.w, 0.0), note, Font::Small, TEXT3);
        ui.scroll_end(id, view, y + 10.0);
        if changed {
            self.publish(shared);
        }
    }

    /// Tests: "right trigger/value=0.7; right a/click=1; left thumbstick=0.5,-0.25".
    fn set_for_test(&mut self, spec: &str, shared: &Shared) {
        for item in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let Some((lhs, value)) = item.split_once('=') else { continue };
            let Some((side, path)) = lhs.trim().split_once(' ') else { continue };
            let hand = if side == "left" { LEFT } else { RIGHT };
            let nums: Vec<f32> = value.split(',').filter_map(|v| v.trim().parse().ok()).collect();
            let num = |k: usize| nums.get(k).copied().unwrap_or(0.0);
            let Some(it) = self.items[hand].iter().find(|it| it.row.paths.contains(&path.trim())) else {
                xlog!("XRMIMIC_TEST_INPUT: no {side} input {path} in this profile");
                continue;
            };
            let v = match it.row.kind {
                Kind::Button => Value::Bool(num(0) > 0.5),
                Kind::Axis => Value::Float((num(0) * 100.0).round() / 100.0),
                Kind::Stick => Value::Vec2([num(0), num(1)]),
            };
            write(&mut self.held[hand], it.row.source, v);
            xlog!("XRMIMIC_TEST_INPUT: set {side} {path} = {value}");
        }
        self.publish(shared);
    }
}

/// Under a control: its path, and the app's actions on it.
fn under(ui: &mut Ui, it: &Item, c: Rect, y: f32) -> f32 {
    ui.text(Rect::new(c.x, y, c.w, 15.0), &it.path, Font::Mono, TEXT3);
    if it.actions.is_empty() {
        return y + 15.0;
    }
    ui.text(Rect::new(c.x, y + 15.0, c.w, 15.0), &it.actions, Font::Caption, ICE);
    y + 30.0
}

/// A controller's button: a key that stays down.
fn key_button(ui: &mut Ui, id: Id, r: Rect, label: &str, on: bool) -> Resp {
    let resp = ui.hit(id, r);
    let t = ui.ease(id, 0, if on { 1.0 } else { 0.0 });
    let h = ui.ease(id, 1, if resp.hover && !resp.held { 1.0 } else { 0.0 });
    let p = ui.ease(id, 2, if resp.held && resp.hover { 1.0 } else { 0.0 });
    let b = r.inset(p * 0.7);
    ui.fill(b, R_CONTROL, BUTTON.mix(BLUE.alpha(0.42), t));
    ui.fill(b, R_CONTROL, HOVER.faded(h));
    ui.text_in(r, label, Font::SmallStrong, TEXT2.mix(ICE_TEXT, t), Align::Center);
    resp
}

fn title(at: &For) -> (String, String) {
    if at.hands {
        return match HAND_PROFILES.iter().find(|(p, _, _)| *p == at.profile) {
            Some((p, _, _)) => ("Tracked hands".into(), p.to_string()),
            None if at.attached => ("Tracked hands".into(), "joints only: the app asked for no profile".into()),
            None => ("Tracked hands".into(), "no app has attached yet".into()),
        };
    }
    let name = CONTROLLERS.iter().find(|(p, _, _)| *p == at.profile).map(|(_, l, _)| *l).unwrap_or("Unknown controller");
    (name.into(), at.profile.clone())
}

/// The controls of one hand.
fn items(at: &For, hand: usize) -> Vec<Item> {
    let rows = if at.hands { hand_inputs(&at.profile, hand) } else { inputs(&at.profile, hand) };
    let side = if hand == LEFT { "/user/hand/left/" } else { "/user/hand/right/" };
    rows.into_iter()
        .map(|row| {
            let mut acts: Vec<&str> = at
                .bound
                .iter()
                .filter(|(p, _)| p.starts_with(side) && resolve(&at.profile, p).is_some_and(|(_, s)| same_input(s, row.source)))
                .map(|(_, a)| a.as_str())
                .collect();
            acts.dedup();
            let actions = if acts.is_empty() { String::new() } else { format!("\u{2192} {}", acts.join(", ")) };
            Item { name: name(&row, at.hands), path: row.paths.join(", "), actions, row }
        })
        .collect()
}

/// A binding's source belongs to a control: the same source, or a component
/// of its stick or trackpad (its axes, its dpad directions).
fn same_input(bound: Source, row: Source) -> bool {
    use Source::*;
    bound == row
        || (row == Thumbstick && matches!(bound, ThumbstickX | ThumbstickY | Dpad(DpadOn::Stick | DpadOn::PadOnStick, _)))
        || (row == Trackpad && matches!(bound, TrackpadX | TrackpadY | Dpad(DpadOn::Pad, _)))
}

/// What people call it.
fn name(row: &InputRow, hands: bool) -> String {
    use Source::*;
    let first = row.paths.first().copied().unwrap_or("");
    let what = first.split('/').next().unwrap_or(first);
    let pad = what == "trackpad";
    let letter = what.to_uppercase();
    match row.source {
        TriggerValue if hands => "Pinch".into(),
        SqueezeValue if hands => "Grasp".into(),
        TriggerValue if what == "select" => "Select".into(),
        TriggerValue => "Trigger".into(),
        TriggerTouch => "Trigger touch".into(),
        SqueezeValue => "Grip".into(),
        SqueezeForce => "Grip force".into(),
        Thumbstick if pad => "Trackpad".into(),
        Thumbstick => "Thumbstick".into(),
        ThumbstickClick if pad => "Pad click".into(),
        ThumbstickTouch if pad => "Pad touch".into(),
        ThumbstickClick => "Stick click".into(),
        ThumbstickTouch => "Stick touch".into(),
        Trackpad => "Trackpad".into(),
        TrackpadClick => "Pad click".into(),
        TrackpadForce => "Pad force".into(),
        TrackpadTouch => "Pad touch".into(),
        ButtonLowerClick | ButtonUpperClick => letter,
        ButtonLowerTouch | ButtonUpperTouch => format!("{letter} touch"),
        Menu if what == "system" => "System".into(),
        Menu => "Menu".into(),
        ThumbrestTouch => "Thumb rest".into(),
        HandHidden => "Out of view".into(),
        FingerCurl(i) => ["Thumb", "Index", "Middle", "Ring", "Little"][(i as usize).min(4)].into(),
        _ => first.into(),
    }
}

/// Which way a direction (STAGE) mostly points, in words.
fn heading(v: Vec3) -> &'static str {
    let a = [v.x.abs(), v.y.abs(), v.z.abs()];
    let pick = |yes: bool, a, b| if yes { a } else { b };
    if a[0] >= a[1] && a[0] >= a[2] {
        pick(v.x > 0.0, "right", "left")
    } else if a[1] >= a[2] {
        pick(v.y > 0.0, "up", "down")
    } else {
        pick(v.z < 0.0, "ahead", "back")
    }
}

/// Where the palm is and which way it faces (along +X on the left hand, -X
/// on the right: XR_EXT_palm_pose).
fn palm(hand: usize, p: &Pose) -> (String, String) {
    let side = if hand == LEFT { 1.0 } else { -1.0 };
    let faces = heading(p.orientation.rotate(Vec3::new(side, 0.0, 0.0)));
    let fingers = heading(p.orientation.rotate(Vec3::new(0.0, 0.0, -1.0)));
    let o = p.position;
    (format!("Palm {:.2}, {:.2}, {:.2} m", o.x, o.y, o.z), format!("faces {faces}, fingers {fingers}"))
}

/// The dpads the app reads and which of their directions are pressed.
fn dpad_text(dpads: &[(usize, &'static str, [bool; 5])]) -> String {
    if dpads.is_empty() {
        return "none bound".into();
    }
    let part = |(hand, input, active): &(usize, &str, [bool; 5])| {
        let on: Vec<&str> = dpad::NAMES.iter().zip(active).filter(|(_, a)| **a).map(|(n, _)| *n).collect();
        let side = if *hand == LEFT { "left" } else { "right" };
        format!("{side} {input} {}", if on.is_empty() { "-".into() } else { on.join("+") })
    };
    dpads.iter().map(part).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_of_every_profile_has_a_name() {
        for hands in [false, true] {
            let profiles: Vec<&str> =
                if hands { HAND_PROFILES.iter().map(|p| p.0).collect() } else { CONTROLLERS.iter().map(|p| p.0).collect() };
            for p in profiles {
                for hand in [LEFT, RIGHT] {
                    let list = items(&For { profile: p.into(), hands, ..Default::default() }, hand);
                    assert!(!list.is_empty(), "{p}");
                    let mut names: Vec<&str> = list.iter().map(|i| i.name.as_str()).collect();
                    assert!(names.iter().all(|n| !n.is_empty() && !n.contains('/')), "{p}: {names:?}");
                    names.sort();
                    let n = names.len();
                    names.dedup();
                    assert_eq!(names.len(), n, "{p}: two controls with one name: {names:?}");
                }
            }
        }
    }

    #[test]
    fn the_apps_actions_show_on_their_controls() {
        let at = For {
            profile: CONTROLLERS[0].0.into(),
            bound: vec![
                ("/user/hand/right/input/trigger/value".into(), "grab".into()),
                ("/user/hand/right/input/thumbstick/x".into(), "turn".into()),
                ("/user/hand/left/input/trigger/value".into(), "other".into()),
            ],
            ..Default::default()
        };
        let list = items(&at, RIGHT);
        let acts = |n: &str| list.iter().find(|i| i.name == n).unwrap().actions.clone();
        assert_eq!(acts("Trigger"), "\u{2192} grab");
        assert_eq!(acts("Thumbstick"), "\u{2192} turn");
        assert_eq!(acts("Grip"), "");
    }
}
