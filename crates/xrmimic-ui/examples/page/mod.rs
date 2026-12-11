//! A page of the interface kit's pieces over a stand-in for an app's picture:
//! what the demo shows and what the renderers are compared on.

use xrmimic_ui::draw::{rgb, rgba};
use xrmimic_ui::theme::*;
use xrmimic_ui::ui::Look;
use xrmimic_ui::{Align, Font, Icon, Id, Layer, Rect, Shape, State, Ui};

/// Layers: the picture, the page, a sheet over it.
pub const PICTURE: usize = 0;
pub const PAGE: usize = 1;
pub const SHEET_LAYER: usize = 2;
pub const LAYERS: usize = 3;
pub const SIZE: (f32, f32) = (900.0, 600.0);

/// Where the picture goes (logical pixels).
pub fn picture() -> Rect {
    Rect::new(40.0, 40.0, 560.0, 340.0)
}

pub struct Page {
    pub st: State,
    pub on: bool,
    pub level: f32,
    pub name: String,
    pub pick: usize,
}

impl Page {
    pub fn new() -> Page {
        let mut st = State::default();
        st.still = true;
        Page { st, on: true, level: 0.4, name: "Quest 3 simulated".into(), pick: 1 }
    }

    pub fn build(&mut self, ui: &mut Ui) {
        // The "app": bright blocks, so the glass has something to blur.
        ui.layer(PICTURE);
        let p = picture();
        let cols = [rgb(0xE0533D), rgb(0xF2C14E), rgb(0x3FA34D), rgb(0x2D8CFF), rgb(0x8E5CD9), rgb(0xF4F8FF)];
        for (i, c) in cols.iter().enumerate() {
            let w = p.w / cols.len() as f32;
            let r = Rect::new(p.x + i as f32 * w, p.y, w, p.h);
            ui.shape(Shape { fill: [*c, c.mix(rgb(0x05070B), 0.7)], ..Shape::fill(r, 0.0, *c) });
        }
        ui.shape(Shape { diagonal: true, fill: [rgba(0xFFFFFF, 0.5), rgba(0x000000, 0.0)], ..Shape::fill(p.inset(60.0), 40.0, CLEAR) });

        ui.layer(PAGE);
        // A bar over the picture's edge: glass.
        let bar = Rect::new(80.0, 330.0, 480.0, 64.0);
        ui.glass(bar, 32.0, BAR, true);
        let mut row = bar.inset_xy(14.0, 12.0);
        let b = row.cut_left(110.0, 8.0);
        ui.button(Id::of("play"), b, Some(Icon::Play), "Start", Look::Primary, true);
        let b = row.cut_left(110.0, 8.0);
        ui.button(Id::of("stop"), b, Some(Icon::Stop), "Stop", Look::Plain, true);
        let b = row.cut_left(40.0, 8.0);
        ui.button(Id::of("help"), b, Some(Icon::Help), "", Look::Bare, true);
        let s = row.cut_left(170.0, 0.0);
        if let Some(i) = ui.segmented(Id::of("seg"), s, &["Stereo", "Centre"], self.pick, (ON, ICE_TEXT), &[]) {
            self.pick = i;
        }

        // The inspector beside it.
        let panel = Rect::new(620.0, 24.0, 256.0, 552.0);
        ui.glass(panel, R_PANEL, PANEL, true);
        let mut c = panel.inset(18.0);
        ui.text(c.cut_top(30.0, 4.0), "Headset", Font::Title, TEXT);
        ui.text(c.cut_top(18.0, 10.0), "Every setting of the simulated device", Font::Small, TEXT2);
        let mut line = c.cut_top(28.0, 8.0);
        ui.text(line.cut_left(150.0, 0.0), "User presence", Font::Body, TEXT);
        if ui.switch(Id::of("sw"), line.x + line.w - 44.0, line.y + 2.0, self.on).clicked {
            self.on = !self.on;
        }
        let r = c.cut_top(24.0, 10.0);
        if let Some(v) = ui.slider(Id::of("sl"), r, self.level) {
            self.level = v;
        }
        let r = c.cut_top(30.0, 10.0);
        ui.edit(Id::of("name"), r, &mut self.name, "Name", Font::Body, false);
        let r = c.cut_top(22.0, 10.0);
        ui.checkbox(Id::of("cb"), r, true, "Hands tracked");
        let card = c.cut_top(96.0, 10.0);
        ui.card(card, CARD, CARD_LINE);
        ui.wrapped(
            card.inset(12.0),
            "Wrapped text: the frosted glass blurs what the app draws, and the interface sits on it, readable whatever is behind.",
            Font::Small,
            TEXT2,
        );
        let r = c.cut_top(16.0, 8.0);
        ui.text(r, "C:\\Users\\someone\\AppData\\Local\\XRMimic\\a very long path that is cut", Font::Mono, TEXT3);
        let r = c.cut_top(20.0, 8.0);
        ui.text_in(r, "Centred, strong", Font::Strong, ICE_TEXT, Align::Center);
        let r = c.cut_top(20.0, 8.0);
        ui.text_in(r, "Right, caption", Font::Caption, TEXT3, Align::Right);
        let mut icons = c.cut_top(24.0, 8.0);
        for icon in [Icon::Headset, Icon::Lens, Icon::Reproject, Icon::Folder, Icon::Copy, Icon::Trash, Icon::Search, Icon::Globe] {
            ui.icon(icon, icons.cut_left(20.0, 8.0), TEXT);
        }
        let mut icons = c.cut_top(24.0, 8.0);
        for icon in [Icon::Keyboard, Icon::Warning, Icon::Check, Icon::Close, Icon::Rename, Icon::Sidebar, Icon::ChevronDown, Icon::ChevronRight] {
            ui.icon(icon, icons.cut_left(20.0, 8.0), ICE);
        }
        let r = c.cut_top(16.0, 8.0);
        ui.text(r, "Ünïcödé — “quotes” → arrows ✓ ½", Font::Body, TEXT);

        // Under the picture: big type and the mark.
        ui.text(Rect::new(40.0, 410.0, 560.0, 40.0), "XRMimic", Font::Hero, TEXT);
        ui.text(Rect::new(40.0, 450.0, 560.0, 20.0), "Large: the name of a row", Font::Large, TEXT2);
        ui.mark(40.0, 490.0, 96.0, 1.0);
        let mut keys = Rect::new(160.0, 500.0, 400.0, 24.0);
        let x = keys.x;
        let w = ui.keycap(x, keys.y + 12.0, "Ctrl");
        ui.keycap(x + w + 6.0, keys.y + 12.0, "F6");
        keys.cut_left(120.0, 0.0);
        ui.badge(keys.right(), keys.y + 12.0, "BETA");

        // A small sheet over the page, its glass seeing through it.
        ui.layer(SHEET_LAYER);
        let sheet = Rect::new(380.0, 460.0, 300.0, 110.0);
        ui.glass(sheet, R_SHEET, SHEET, true);
        let mut s = sheet.inset(16.0);
        ui.text(s.cut_top(22.0, 6.0), "Sheet over everything", Font::Large, TEXT);
        ui.wrapped(s, "Its glass blurs the page under it, panel included.", Font::Small, TEXT2);
    }
}

/// Build a frame's layers with this measure.
#[allow(dead_code)]
pub fn frame(page: &mut Page, measure: &mut dyn xrmimic_ui::Measure, time: f64) -> Vec<Layer> {
    let mut st = std::mem::take(&mut page.st);
    let mut ui = Ui::new(&mut st, Default::default(), measure, SIZE, LAYERS, time);
    page.build(&mut ui);
    let f = ui.finish(SHEET_LAYER);
    page.st = st;
    f.layers
}
