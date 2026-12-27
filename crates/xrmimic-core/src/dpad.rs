//! XR_EXT_dpad_binding: a thumbstick or trackpad read as four (or five)
//! buttons, with the parameters of XrInteractionProfileDpadBindingEXT.

use crate::sim::ControllerInput;

/// The input a dpad is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DpadOn {
    /// A thumbstick: four directions, the centre region is "none".
    Stick,
    /// A trackpad beside a stick (Index, WMR): its own values and force.
    Pad,
    /// A Vive wand's trackpad, which drives the simulated stick's values.
    PadOnStick,
}

/// The directions, as indices into [`DpadState::active`].
pub const UP: usize = 0;
pub const DOWN: usize = 1;
pub const LEFT: usize = 2;
pub const RIGHT: usize = 3;
/// Trackpads only.
pub const CENTER: usize = 4;
pub const NAMES: [&str; 5] = ["up", "down", "left", "right", "center"];

impl DpadOn {
    pub fn is_pad(self) -> bool {
        self != DpadOn::Stick
    }

    /// The input's name in a binding path.
    pub fn name(self) -> &'static str {
        if self.is_pad() {
            "trackpad"
        } else {
            "thumbstick"
        }
    }

    fn xy(self, c: &ControllerInput) -> [f32; 2] {
        match self {
            DpadOn::Stick | DpadOn::PadOnStick => c.thumbstick,
            DpadOn::Pad => c.trackpad,
        }
    }

    /// What the force thresholds are held against: a trackpad's force (1
    /// while clicked, unless set), a stick's deflection.
    fn force(self, c: &ControllerInput) -> f32 {
        match self {
            DpadOn::Stick => c.thumbstick[0].hypot(c.thumbstick[1]),
            DpadOn::Pad => c.pad_force(),
            DpadOn::PadOnStick => c.thumbstick_click as u8 as f32,
        }
    }
}

/// The direction a binding path's last segment names (`dpad_up` ..), if any;
/// `dpad_center` only on a trackpad.
pub fn direction(component: &str, pad: bool) -> Option<usize> {
    let i = NAMES.iter().position(|n| component.strip_prefix("dpad_") == Some(*n))?;
    (i != CENTER || pad).then_some(i)
}

/// XrInteractionProfileDpadBindingEXT's parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DpadParams {
    pub force_threshold: f32,
    pub force_threshold_released: f32,
    pub center_region: f32,
    pub wedge_angle: f32,
    pub is_sticky: bool,
}

impl Default for DpadParams {
    /// The values the specification says apply when the app passes none.
    fn default() -> Self {
        DpadParams {
            force_threshold: 0.5,
            force_threshold_released: 0.4,
            center_region: 0.5,
            wedge_angle: std::f32::consts::FRAC_PI_2,
            is_sticky: false,
        }
    }
}

impl DpadParams {
    /// The specification's valid usage (XR_ERROR_VALIDATION_FAILURE otherwise).
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: f32| v > 0.0 && v <= 1.0;
        if !unit(self.force_threshold) || !unit(self.force_threshold_released) {
            return Err(format!(
                "forceThreshold {} and forceThresholdReleased {} must be in (0, 1]",
                self.force_threshold, self.force_threshold_released
            ));
        }
        if self.force_threshold < self.force_threshold_released {
            return Err("forceThreshold below forceThresholdReleased".into());
        }
        if !(self.center_region > 0.0 && self.center_region < 1.0) {
            return Err(format!("centerRegion {} must be in (0, 1)", self.center_region));
        }
        if !(self.wedge_angle >= 0.0 && self.wedge_angle < std::f32::consts::PI) {
            return Err(format!("wedgeAngle {} must be in [0, pi)", self.wedge_angle));
        }
        Ok(())
    }
}

/// One dpad's state between syncs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DpadState {
    /// The input is engaged: a trackpad pressed, a stick pushed past the
    /// force threshold (and not yet back under the release threshold).
    pub engaged: bool,
    /// Up, down, left, right, center.
    pub active: [bool; 5],
    /// isSticky: the regions latched when the input engaged.
    latched: Option<[bool; 5]>,
}

/// The regions `xy` lies in: within `center_region` of the middle the centre
/// (a trackpad's dpad_center; nothing on a stick), else each direction whose
/// wedge (`wedge_angle` wide, centred on it) holds it. Wedges wider than a
/// quarter turn overlap, narrower ones leave gaps.
pub fn regions(xy: [f32; 2], p: &DpadParams, pad: bool) -> [bool; 5] {
    let mut out = [false; 5];
    let r = xy[0].hypot(xy[1]);
    if r < p.center_region {
        out[CENTER] = pad;
        return out;
    }
    let angle = xy[1].atan2(xy[0]);
    let half = p.wedge_angle / 2.0;
    use std::f32::consts::{FRAC_PI_2, PI};
    for (i, dir) in [(UP, FRAC_PI_2), (DOWN, -FRAC_PI_2), (LEFT, PI), (RIGHT, 0.0)] {
        let mut d = (angle - dir).abs() % (2.0 * PI);
        if d > PI {
            d = 2.0 * PI - d;
        }
        out[i] = p.wedge_angle > 0.0 && d <= half + 1e-6;
    }
    out
}

/// The dpad after one sync, from the input now and the state before.
///
/// It engages at `force_threshold` or more and lets go under
/// `force_threshold_released` (the hysteresis). A click is a trackpad's full
/// force. A stick's deflection is its force, and never engages within
/// `center_region`, where every direction is inactive. With `is_sticky` the
/// regions first entered stay active until the input lets go.
pub fn step(p: &DpadParams, on: DpadOn, c: &ControllerInput, prev: &DpadState) -> DpadState {
    let xy = on.xy(c);
    let threshold = if prev.engaged { p.force_threshold_released } else { p.force_threshold };
    let engaged = on.force(c) >= threshold && (on.is_pad() || xy[0].hypot(xy[1]) >= p.center_region);
    if !engaged {
        return DpadState::default();
    }
    let now = regions(xy, p, on.is_pad());
    if !p.is_sticky {
        return DpadState { engaged, active: now, latched: None };
    }
    let latched = prev.latched.or_else(|| now.iter().any(|a| *a).then_some(now));
    DpadState { engaged, active: latched.unwrap_or([false; 5]), latched }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stick(x: f32, y: f32) -> ControllerInput {
        ControllerInput { thumbstick: [x, y], ..Default::default() }
    }

    #[test]
    fn defaults_and_validation_follow_the_spec() {
        let d = DpadParams::default();
        assert!(d.validate().is_ok());
        let bad = |f: fn(&mut DpadParams)| {
            let mut p = DpadParams::default();
            f(&mut p);
            p.validate().is_err()
        };
        assert!(bad(|p| p.force_threshold = 0.0));
        assert!(bad(|p| p.force_threshold_released = 1.5));
        assert!(bad(|p| p.force_threshold = 0.3), "below the release threshold");
        assert!(bad(|p| p.center_region = 1.0));
        assert!(bad(|p| p.wedge_angle = std::f32::consts::PI));
        assert!(!bad(|p| p.wedge_angle = 0.0));
        assert_eq!(direction("dpad_up", false), Some(UP));
        assert_eq!(direction("dpad_center", false), None, "a stick has no centre");
        assert_eq!(direction("dpad_center", true), Some(CENTER));
        assert_eq!(direction("click", true), None);
    }

    #[test]
    fn a_stick_engages_past_the_threshold_and_lets_go_under_the_release() {
        let p = DpadParams { force_threshold: 0.8, force_threshold_released: 0.5, center_region: 0.2, ..Default::default() };
        let s0 = DpadState::default();
        let s = step(&p, DpadOn::Stick, &stick(0.0, 0.7), &s0);
        assert!(!s.engaged && !s.active[UP], "under the threshold");
        let s = step(&p, DpadOn::Stick, &stick(0.0, 0.9), &s);
        assert!(s.active[UP] && !s.active[LEFT]);
        let s = step(&p, DpadOn::Stick, &stick(0.0, 0.6), &s);
        assert!(s.active[UP], "held above the release threshold");
        let s = step(&p, DpadOn::Stick, &stick(0.0, 0.4), &s);
        assert_eq!(s, DpadState::default(), "released under it");
        // The centre region wins over the thresholds.
        let p = DpadParams { center_region: 0.6, ..Default::default() };
        assert!(!step(&p, DpadOn::Stick, &stick(0.55, 0.0), &s0).active[RIGHT]);
    }

    #[test]
    fn wedges_overlap_or_leave_gaps() {
        let diag = [0.7, 0.7];
        let wide = DpadParams { wedge_angle: 2.0, ..Default::default() };
        let r = regions(diag, &wide, false);
        assert!(r[UP] && r[RIGHT] && !r[LEFT] && !r[DOWN]);
        let narrow = DpadParams { wedge_angle: 1.0, ..Default::default() };
        assert_eq!(regions(diag, &narrow, false), [false; 5]);
        assert!(regions([-0.9, 0.1], &narrow, false)[LEFT]);
        assert!(regions([0.0, -0.9], &DpadParams::default(), false)[DOWN]);
    }

    #[test]
    fn sticky_keeps_the_first_region_until_released() {
        let p = DpadParams { is_sticky: true, ..Default::default() };
        let s = step(&p, DpadOn::Stick, &stick(0.0, 0.9), &DpadState::default());
        assert!(s.active[UP]);
        let s = step(&p, DpadOn::Stick, &stick(0.9, 0.0), &s);
        assert!(s.active[UP] && !s.active[RIGHT], "latched on up");
        let s = step(&p, DpadOn::Stick, &stick(0.0, 0.1), &s);
        assert!(!s.active.iter().any(|a| *a), "back in the centre: released");
        let s = step(&p, DpadOn::Stick, &stick(0.9, 0.0), &s);
        assert!(s.active[RIGHT] && !s.active[UP]);
    }

    #[test]
    fn a_trackpad_needs_its_click_and_has_a_centre() {
        let p = DpadParams::default();
        let touch = ControllerInput { trackpad: [0.1, 0.0], ..Default::default() };
        assert!(!step(&p, DpadOn::Pad, &touch, &DpadState::default()).engaged);
        let click = ControllerInput { trackpad_click: true, ..touch };
        assert!(step(&p, DpadOn::Pad, &click, &DpadState::default()).active[CENTER]);
        let left = ControllerInput { trackpad: [-0.8, 0.0], trackpad_click: true, ..Default::default() };
        assert!(step(&p, DpadOn::Pad, &left, &DpadState::default()).active[LEFT]);
        // A force in place of the click: the thresholds hold it.
        let pressed = |force| ControllerInput { trackpad: [0.0, 0.9], trackpad_force: Some(force), ..Default::default() };
        let s = step(&p, DpadOn::Pad, &pressed(0.45), &DpadState::default());
        assert!(!s.engaged, "too light");
        let s = step(&p, DpadOn::Pad, &pressed(0.6), &s);
        assert!(s.active[UP]);
        let s = step(&p, DpadOn::Pad, &pressed(0.45), &s);
        assert!(s.active[UP], "held above the release threshold");
        assert!(!step(&p, DpadOn::Pad, &pressed(0.3), &s).engaged);
        // A Vive wand's pad is the stick's values and click.
        let vive = ControllerInput { thumbstick: [0.0, -0.8], thumbstick_click: true, ..Default::default() };
        assert!(step(&p, DpadOn::PadOnStick, &vive, &DpadState::default()).active[DOWN]);
    }
}
