//! The Deep Space palette and the measures everything is built from.

use crate::draw::{rgb, rgba, Color};

/// The ground every window stands on.
pub const SPACE: Color = rgb(0x05070B);
/// The tint of the glass.
pub const SURFACE: Color = rgb(0x0E1520);
/// Actions, and controls that are on.
pub const BLUE: Color = rgb(0x2D8CFF);
/// State, selection, the light on the glass.
pub const ICE: Color = rgb(0x7BC0FF);
/// The label of a control that is on.
pub const ICE_TEXT: Color = rgb(0xCBE6FF);
/// Main text.
pub const TEXT: Color = rgb(0xF4F8FF);
/// Labels and explanations.
pub const TEXT2: Color = rgb(0xBCC9DD);
/// Paths and times: the quietest text.
pub const TEXT3: Color = rgb(0xA6B6CD);
/// Recording and errors, and nothing else.
pub const RED: Color = rgb(0xFF453A);
pub const RED_TEXT: Color = rgb(0xFF9D98);
pub const RED_SOFT: Color = rgb(0xFFE7E5);
/// Warnings.
pub const AMBER: Color = rgb(0xFFC857);
pub const AMBER_INK: Color = rgb(0x1A1400);

pub const CLEAR: Color = rgba(0x000000, 0.0);
pub const HOVER: Color = rgba(0xFFFFFF, 0.10);
pub const ROW_HOVER: Color = rgba(0xFFFFFF, 0.06);
pub const FILL: Color = rgba(0xFFFFFF, 0.07);
pub const BUTTON: Color = rgba(0xFFFFFF, 0.09);
pub const BUTTON_STRONG: Color = rgba(0xFFFFFF, 0.14);
pub const CARD: Color = rgba(0xFFFFFF, 0.05);
pub const CARD_LINE: Color = rgba(0xFFFFFF, 0.10);
pub const LINE: Color = rgba(0xFFFFFF, 0.13);
pub const FIELD: Color = rgba(0x05070B, 0.45);
pub const FIELD_LINE: Color = rgba(0xFFFFFF, 0.16);
pub const PICKED: Color = rgba(0x7BC0FF, 0.24);
/// A control that is on, behind its icy label.
pub const ON: Color = rgba(0x2D8CFF, 0.18);
pub const TRACK: Color = rgba(0xFFFFFF, 0.18);
pub const OFF: Color = rgba(0xFFFFFF, 0.24);
pub const KEY: Color = rgba(0xFFFFFF, 0.12);
pub const VEIL: Color = rgba(0x020306, 0.55);

/// Spacing.
pub const GAP: f32 = 12.0;
pub const R_SHEET: f32 = 28.0;
pub const R_PANEL: f32 = 24.0;
pub const R_POPOVER: f32 = 22.0;
pub const R_TOAST: f32 = 18.0;
pub const R_CARD: f32 = 16.0;
pub const R_CONTROL: f32 = 10.0;

/// How a pane of glass looks: how far it blurs what is behind it, the tint
/// over the blur, and the icy gradient over the tint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// Blur radius, in logical pixels.
    pub blur: f32,
    pub saturation: f32,
    pub tint: Color,
    pub top: Color,
    pub bottom: Color,
    pub shadow: (f32, f32, f32),
}

/// The floating bars.
pub const BAR: Glass = Glass {
    blur: 28.0,
    saturation: 1.7,
    tint: rgba(0x0E1520, 0.48),
    top: rgba(0x7BC0FF, 0.17),
    bottom: rgba(0x7BC0FF, 0.04),
    shadow: (36.0, 12.0, 0.40),
};
/// The inspector and notices.
pub const PANEL: Glass = Glass {
    blur: 40.0,
    saturation: 1.7,
    tint: rgba(0x0E1520, 0.60),
    top: rgba(0x7BC0FF, 0.13),
    bottom: rgba(0x7BC0FF, 0.03),
    shadow: (48.0, 18.0, 0.45),
};
/// Popovers and sheets.
pub const SHEET: Glass = Glass {
    blur: 60.0,
    saturation: 1.6,
    tint: rgba(0x090D15, 0.80),
    top: rgba(0x7BC0FF, 0.13),
    bottom: rgba(0x7BC0FF, 0.03),
    shadow: (80.0, 30.0, 0.60),
};
pub const GLASS_LINE: Color = rgba(0xA0CDFF, 0.20);
pub const GLASS_LIGHT: Color = rgba(0xD2E8FF, 0.30);

/// The brightest a glass pane's backdrop may be: as bright as this grey
/// (0..1, as encoded), so text on it stays readable whatever the app draws.
pub const GLASS_MAX_GREY: f32 = 0.30;

/// WCAG relative luminance.
pub fn luminance(c: Color) -> f32 {
    let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * f(c.0[0]) + 0.7152 * f(c.0[1]) + 0.0722 * f(c.0[2])
}

/// WCAG contrast ratio of two opaque colours.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The brightest glass can get under text: the brightest backdrop the
    /// shader lets through, then the tint, then the gradient's bright end.
    fn brightest(g: Glass) -> Color {
        let v = GLASS_MAX_GREY;
        g.top.over(g.tint.over(Color([v, v, v, 1.0])))
    }

    #[test]
    fn text_is_readable_on_the_brightest_glass() {
        for g in [BAR, PANEL, SHEET] {
            let b = brightest(g);
            assert!(contrast(TEXT, b) >= 7.0, "text {:.2}", contrast(TEXT, b));
            assert!(contrast(TEXT2, b) >= 4.5, "secondary {:.2}", contrast(TEXT2, b));
        }
        // Quiet text only goes on panels and sheets, inside cards too.
        for g in [PANEL, SHEET] {
            let b = CARD.over(brightest(g));
            assert!(contrast(TEXT3, b) >= 4.5, "quiet {:.2}", contrast(TEXT3, b));
            assert!(contrast(ICE, b) >= 4.5, "ice {:.2}", contrast(ICE, b));
            assert!(contrast(RED_TEXT, b) >= 4.5, "error {:.2}", contrast(RED_TEXT, b));
        }
    }

    #[test]
    fn buttons_are_readable() {
        assert!(contrast(SPACE, BLUE) >= 4.5);
        assert!(contrast(SPACE, ICE) >= 4.5);
        assert!(contrast(AMBER_INK, AMBER) >= 4.5);
        let on = ON.over(brightest(BAR));
        assert!(contrast(ICE_TEXT, on) >= 4.5, "{:.2}", contrast(ICE_TEXT, on));
    }
}
