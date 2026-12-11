//! The interface, rebuilt every frame: controls are drawn by asking for them,
//! and answer what the user did to them. [`State`] is what stays from one
//! frame to the next (what is hovered, held, focused, scrolled, animating).

use crate::draw::*;
use crate::edit::{Did, Edit};
use crate::theme::{self, *};
use std::collections::HashMap;

/// Which control is which from frame to frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

impl Id {
    pub fn of(s: &str) -> Id {
        Id(s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
    }
    pub fn with(self, n: usize) -> Id {
        Id((self.0 ^ (n as u64 + 1)).wrapping_mul(0x9E3779B97F4A7C15).rotate_left(23))
    }
}

/// How big text comes out: (width, height), wrapped at `max_w` if given.
pub trait Measure {
    fn text(&mut self, text: &str, font: Font, max_w: Option<f32>) -> (f32, f32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    Enter,
    Space,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Backspace,
    Delete,
    A,
    C,
    V,
    X,
    F6,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
}

/// What happened since the last frame.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// The cursor, in logical pixels, when it is over the window.
    pub mouse: Option<(f32, f32)>,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub double: bool,
    pub right: bool,
    pub wheel: f32,
    pub keys: Vec<(Key, Mods)>,
    pub typed: String,
    /// The clipboard's text, if a paste was asked for.
    pub paste: Option<String>,
}

impl Input {
    /// Everything that happens once is over; what holds stays.
    pub fn next(&mut self) {
        *self = Input { mouse: self.mouse, down: self.down, ..Default::default() };
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
}

#[derive(Clone, Copy, Debug, Default)]
struct Spring {
    v: f32,
    speed: f32,
    seen: u64,
}

#[derive(Default)]
pub struct State {
    /// The control the button went down on.
    active: Id,
    /// The control keys go to, and whether to show it (they were used to get there).
    focus: Id,
    pub keyboard: bool,
    order: Vec<Id>,
    springs: HashMap<(Id, u8), Spring>,
    scroll: HashMap<Id, (f32, f32)>,
    edits: HashMap<Id, Edit>,
    /// How tall things came out last time (see [`Ui::tall`]).
    tall: HashMap<Id, f32>,
    /// Where the interface is, by layer: the mouse there is not the scene's.
    zones: Vec<(usize, Rect)>,
    hover_id: Id,
    hover_at: f64,
    frame: u64,
    time: f64,
    dt: f32,
    /// No animations (Windows' setting, or tests).
    pub still: bool,
    /// Solid panels instead of glass (Windows' transparency is off).
    pub opaque: bool,
    caret_at: f64,
}

impl State {
    /// The topmost interface layer under a point.
    pub fn zone(&self, p: (f32, f32)) -> Option<usize> {
        self.zones.iter().filter(|(_, r)| r.contains(p)).map(|(l, _)| *l).max()
    }
    /// Where the interface is.
    pub fn rects(&self) -> Vec<Rect> {
        self.zones.iter().map(|(_, r)| *r).collect()
    }
    /// A text field has the keys.
    pub fn typing(&self) -> bool {
        self.edits.contains_key(&self.focus)
    }
    pub fn blur(&mut self) {
        self.edits.remove(&self.focus);
        self.focus = Id::default();
        self.keyboard = false;
    }
    pub fn time(&self) -> f64 {
        self.time
    }
}

/// What the user did to a control.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Resp {
    pub hover: bool,
    pub held: bool,
    pub clicked: bool,
    pub focused: bool,
}

/// What a text field did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EditResp {
    pub changed: bool,
    /// Enter.
    pub done: bool,
    /// Escape.
    pub cancelled: bool,
    pub focused: bool,
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The one thing to do here: the blue gradient.
    Primary,
    Plain,
    Strong,
    /// No ground until hovered.
    Bare,
    Amber,
    Danger,
    /// A toggle that is on.
    On,
}

/// What a frame of interface came to.
pub struct Frame {
    pub layers: Vec<Layer>,
    pub cursor: Cursor,
    /// Text to put on the clipboard.
    pub copy: Option<String>,
    /// A paste is wanted: put the clipboard in the next frame's input.
    pub want_paste: bool,
}

pub struct Ui<'a> {
    pub st: &'a mut State,
    pub input: Input,
    measure: &'a mut dyn Measure,
    /// The window's size, in logical pixels.
    pub size: (f32, f32),
    pub layers: Vec<Layer>,
    cur: usize,
    clip: Rect,
    zones: Vec<(usize, Rect)>,
    order: Vec<Id>,
    tip: Option<(String, Rect)>,
    cursor: Cursor,
    pub copy: Option<String>,
    want_paste: bool,
    hot: Id,
}

impl<'a> Ui<'a> {
    pub fn new(
        st: &'a mut State,
        input: Input,
        measure: &'a mut dyn Measure,
        size: (f32, f32),
        layers: usize,
        time: f64,
    ) -> Ui<'a> {
        st.dt = ((time - st.time) as f32).clamp(0.0, 0.05);
        st.time = time;
        st.frame += 1;
        let mut ui = Ui {
            st,
            input,
            measure,
            size,
            layers: (0..layers).map(|_| Layer::new()).collect(),
            cur: 0,
            clip: Rect::EVERYWHERE,
            zones: Vec::new(),
            order: Vec::new(),
            tip: None,
            cursor: Cursor::Arrow,
            copy: None,
            want_paste: false,
            hot: Id::default(),
        };
        if ui.input.pressed {
            ui.st.keyboard = false;
        }
        ui.navigate();
        ui
    }

    /// F6 gives the keys to the interface and takes them back; then Tab goes
    /// from control to control.
    fn navigate(&mut self) {
        let keys = self.input.keys.clone();
        for (k, m) in keys {
            let n = self.st.order.len();
            match k {
                Key::F6 if self.st.keyboard => self.st.blur(),
                Key::F6 if n > 0 => {
                    self.st.focus = self.st.order[0];
                    self.st.keyboard = true;
                }
                Key::Tab if n > 0 && (self.st.keyboard || self.st.typing()) => {
                    let at = self.st.order.iter().position(|i| *i == self.st.focus);
                    let to = match at {
                        Some(i) if m.shift => (i + n - 1) % n,
                        Some(i) => (i + 1) % n,
                        None => 0,
                    };
                    self.st.edits.remove(&self.st.focus);
                    self.st.focus = self.st.order[to];
                    self.st.keyboard = true;
                }
                Key::Escape if self.st.keyboard && !self.st.typing() => self.st.blur(),
                _ => {}
            }
        }
    }

    /// The end of the frame: what to draw.
    pub fn finish(mut self, tip_layer: usize) -> Frame {
        if let Some((text, r)) = self.tip.take() {
            self.cur = tip_layer;
            let (w, h) = self.measure.text(&text, Font::Small, Some(300.0));
            let (w, h) = (w.ceil() + 20.0, h.ceil() + 12.0);
            let x = (r.center().0 - w * 0.5).clamp(8.0, (self.size.0 - w - 8.0).max(8.0));
            let below = r.bottom() + 8.0;
            let y = if below + h > self.size.1 - 8.0 { r.y - 8.0 - h } else { below };
            let b = Rect::new(x, y, w, h);
            self.pane(b, 10.0, SHEET, true);
            self.wrapped(Rect::new(x + 10.0, y + 6.0, w - 19.0, h), &text, Font::Small, TEXT);
        }
        // A click on nothing takes the keys from a field.
        if self.input.pressed && self.hot == Id::default() && self.st.focus != Id::default() {
            self.st.blur();
        }
        if !self.input.down || self.input.released {
            self.st.active = Id::default();
        }
        // A control that is gone does not keep the keys.
        if self.st.focus != Id::default() && !self.order.contains(&self.st.focus) {
            self.st.blur();
        }
        self.st.order = std::mem::take(&mut self.order);
        self.st.zones = std::mem::take(&mut self.zones);
        if self.hot != self.st.hover_id {
            self.st.hover_id = self.hot;
            self.st.hover_at = self.st.time;
        }
        if self.input.pressed {
            self.st.hover_at = f64::MAX / 4.0; // no tip after a click, until it leaves
        }
        if self.st.frame.is_multiple_of(600) {
            let f = self.st.frame;
            self.st.springs.retain(|_, s| f - s.seen < 600);
        }
        Frame { layers: self.layers, cursor: self.cursor, copy: self.copy, want_paste: self.want_paste }
    }

    // ------------------------------------------------------------ places

    /// Draw on this layer from here on.
    pub fn layer(&mut self, i: usize) {
        self.cur = i;
    }
    /// How much the current layer shows, and how far it is moved.
    pub fn enter(&mut self, alpha: f32, dx: f32, dy: f32) {
        let l = &mut self.layers[self.cur];
        l.alpha = alpha.clamp(0.0, 1.0);
        l.offset = (dx, dy);
    }
    /// The interface is here: the mouse in it is not the scene's.
    pub fn zone(&mut self, r: Rect) {
        self.zones.push((self.cur, r));
    }
    pub fn time(&self) -> f64 {
        self.st.time
    }
    pub fn width(&mut self, text: &str, font: Font) -> f32 {
        self.measure.text(text, font, None).0.ceil()
    }
    pub fn height(&mut self, text: &str, font: Font, w: f32) -> f32 {
        self.measure.text(text, font, Some(w)).1.ceil()
    }

    /// A value on its way to `to`: quick, no overshoot.
    pub fn ease(&mut self, id: Id, n: u8, to: f32) -> f32 {
        let (still, dt, frame) = (self.st.still, self.st.dt, self.st.frame);
        let s = self.st.springs.entry((id, n)).or_insert(Spring { v: to, speed: 0.0, seen: frame });
        s.seen = frame;
        s.v = if still || (s.v - to).abs() < 0.002 { to } else { s.v + (to - s.v) * (1.0 - (-dt / 0.055).exp()) };
        s.v
    }
    /// The same with a little spring in it.
    pub fn spring(&mut self, id: Id, n: u8, to: f32) -> f32 {
        let (still, dt, frame) = (self.st.still, self.st.dt, self.st.frame);
        let s = self.st.springs.entry((id, n)).or_insert(Spring { v: to, speed: 0.0, seen: frame });
        s.seen = frame;
        if still || ((s.v - to).abs() < 0.001 && s.speed.abs() < 0.01) {
            *s = Spring { v: to, speed: 0.0, seen: frame };
        } else {
            // Small steps: stable whatever the frame rate.
            let n = (dt / 0.004).ceil().max(1.0);
            for _ in 0..n as usize {
                let h = dt / n;
                s.speed += ((to - s.v) * 520.0 - s.speed * 34.0) * h;
                s.v += s.speed * h;
            }
        }
        s.v
    }
    /// A value starting from `from` the first time (something coming in).
    pub fn arrive(&mut self, id: Id, from: f32, to: f32) -> f32 {
        let f = self.st.frame;
        // Gone for a while: it comes in again.
        if self.st.springs.get(&(id, 200)).is_none_or(|s| f - s.seen > 1) {
            let v = if self.st.still { to } else { from };
            self.st.springs.insert((id, 200), Spring { v, speed: 0.0, seen: f });
        }
        self.spring(id, 200, to)
    }

    /// How tall something was when it was last drawn (`guess` before that):
    /// its ground is drawn before its contents say.
    pub fn tall(&self, id: Id, guess: f32) -> f32 {
        self.st.tall.get(&id).copied().unwrap_or(guess)
    }
    pub fn set_tall(&mut self, id: Id, h: f32) {
        self.st.tall.insert(id, h);
    }

    // ------------------------------------------------------------ drawing

    pub fn shape(&mut self, mut s: Shape) {
        s.clip = s.clip.intersect(self.clip);
        // A shadow reaches past its shape.
        let m = s.shadow.0 + s.shadow.1.abs();
        if s.rect.inset(-m).intersect(s.clip).is_empty() {
            return;
        }
        self.layers[self.cur].shapes.push(s);
    }
    pub fn fill(&mut self, r: Rect, radius: f32, c: Color) {
        if c.0[3] > 0.0 {
            self.shape(Shape::fill(r, radius, c));
        }
    }
    pub fn line(&mut self, r: Rect, radius: f32, c: Color, w: f32) {
        self.shape(Shape { line: c, line_w: w, ..Shape::fill(r, radius, CLEAR) });
    }
    /// A pane of glass (or, without transparency, a solid one); the mouse on
    /// it is the interface's.
    pub fn glass(&mut self, r: Rect, radius: f32, g: theme::Glass, smooth: bool) {
        self.pane(r, radius, g, smooth);
        self.zone(r);
    }
    fn pane(&mut self, r: Rect, radius: f32, g: theme::Glass, smooth: bool) {
        let mut s = Shape {
            fill: [g.top, g.bottom],
            glass: Some((g.blur, g.saturation, g.tint)),
            line: GLASS_LINE,
            line_w: 1.0,
            light: GLASS_LIGHT,
            shadow: g.shadow,
            smooth,
            ..Shape::fill(r, radius, CLEAR)
        };
        if self.st.opaque {
            s.glass = None;
            s.fill = [SURFACE, SURFACE];
        }
        self.shape(s);
    }
    /// Only the shadow of something, on another layer (moved as the current
    /// one is): for what must not darken what is between the two.
    pub fn shadow(&mut self, layer: usize, r: Rect, radius: f32, shadow: (f32, f32, f32)) {
        let l = &self.layers[self.cur];
        let (dx, dy, alpha) = (l.offset.0, l.offset.1, l.alpha);
        let was = std::mem::replace(&mut self.cur, layer);
        let shadow = (shadow.0, shadow.1, shadow.2 * alpha);
        self.shape(Shape { shadow, ..Shape::fill(r.shifted(dx, dy), radius, CLEAR) });
        self.cur = was;
    }
    /// A card on a panel.
    pub fn card(&mut self, r: Rect, fill: Color, line: Color) {
        self.shape(Shape { line, line_w: 1.0, smooth: true, ..Shape::fill(r, R_CARD, fill) });
    }
    pub fn text(&mut self, r: Rect, text: &str, font: Font, color: Color) {
        self.put(r, text, font, color, Align::Left, false);
    }
    pub fn text_in(&mut self, r: Rect, text: &str, font: Font, color: Color, align: Align) {
        self.put(r, text, font, color, align, false);
    }
    /// Text on as many lines as it takes; returns how tall it came out.
    pub fn wrapped(&mut self, r: Rect, text: &str, font: Font, color: Color) -> f32 {
        let h = self.height(text, font, r.w);
        self.put(Rect::new(r.x, r.y, r.w, h), text, font, color, Align::Left, true);
        h
    }
    fn put(&mut self, rect: Rect, text: &str, font: Font, color: Color, align: Align, wrap: bool) {
        if text.is_empty() || rect.intersect(self.clip).is_empty() {
            return;
        }
        let clip = self.clip;
        self.layers[self.cur].ink.push(Ink::Text { text: text.to_string(), rect, font, color, align, wrap, clip });
    }
    pub fn icon(&mut self, icon: Icon, rect: Rect, color: Color) {
        if rect.intersect(self.clip).is_empty() {
            return;
        }
        let clip = self.clip;
        self.layers[self.cur].ink.push(Ink::Icon { icon, rect, color, clip });
    }
    /// XRMimic's mark, `w` wide.
    pub fn mark(&mut self, x: f32, y: f32, w: f32, alpha: f32) {
        let r = Rect::new(x, y, w, w * 142.0 / 292.0);
        self.icon(Icon::Mark, r, BLUE.faded(alpha));
        self.icon(Icon::MarkEyes, r, TEXT.faded(alpha));
    }

    // ------------------------------------------------------------ controls

    /// What the mouse and keys do to a control here.
    pub fn hit(&mut self, id: Id, r: Rect) -> Resp {
        self.order.push(id);
        let seen = r.intersect(self.clip);
        let over =
            self.input.mouse.is_some_and(|p| seen.contains(p) && self.st.zone(p).is_none_or(|l| l <= self.cur));
        let free = self.st.active == Id::default() || self.st.active == id;
        let hover = over && free;
        if hover {
            self.hot = id;
            self.cursor = Cursor::Hand;
        }
        if hover && self.input.pressed {
            self.st.active = id;
            if self.st.focus != id {
                self.st.edits.remove(&self.st.focus);
                self.st.focus = id;
            }
        }
        let held = self.st.active == id && (self.input.down || self.input.released);
        let focused = self.st.focus == id;
        let key = focused
            && self.st.keyboard
            && !self.st.edits.contains_key(&id)
            && self.input.keys.iter().any(|(k, _)| matches!(k, Key::Enter | Key::Space));
        let clicked = (held && over && self.input.released) || key;
        if focused && self.st.keyboard {
            self.line(r.inset(-3.0), (r.h * 0.5 + 3.0).min(14.0), ICE, 2.0);
        }
        Resp { hover, held, clicked, focused }
    }

    /// Say what a control does when the mouse rests on it.
    pub fn tip(&mut self, resp: Resp, r: Rect, text: &str) {
        let rested = self.hot == self.st.hover_id && self.st.time - self.st.hover_at > 0.55;
        if (resp.hover && !resp.held && rested) || (resp.focused && self.st.keyboard) {
            self.tip = Some((text.to_string(), r));
        }
    }

    /// A button with a label, an icon, or both.
    pub fn button(&mut self, id: Id, r: Rect, icon: Option<Icon>, label: &str, look: Look, enabled: bool) -> Resp {
        let resp = if enabled { self.hit(id, r) } else { Resp::default() };
        let h = self.ease(id, 0, if resp.hover && !resp.held { 1.0 } else { 0.0 });
        let p = self.ease(id, 1, if resp.held && resp.hover { 1.0 } else { 0.0 });
        let dim = if enabled { 1.0 } else { 0.42 };
        let radius = r.h * 0.5;
        let b = r.inset(p * 0.7);
        let (fill, ink, line) = match look {
            Look::Primary => ([BLUE, ICE], SPACE, CLEAR),
            Look::Plain => ([BUTTON, BUTTON], TEXT, CLEAR),
            Look::Strong => ([BUTTON_STRONG, BUTTON_STRONG], TEXT, CLEAR),
            Look::Bare => ([CLEAR, CLEAR], TEXT, CLEAR),
            Look::Amber => ([AMBER, AMBER], AMBER_INK, CLEAR),
            Look::Danger => ([RED.alpha(0.22), RED.alpha(0.22)], RED_SOFT, RED.alpha(0.55)),
            Look::On => ([ON, ON], ICE_TEXT, CLEAR),
        };
        if look != Look::Bare {
            self.shape(Shape {
                fill: [fill[0].faded(dim), fill[1].faded(dim)],
                diagonal: look == Look::Primary,
                line: line.faded(dim),
                line_w: if line.0[3] > 0.0 { 1.0 } else { 0.0 },
                ..Shape::fill(b, radius, CLEAR)
            });
        }
        let glow = if matches!(look, Look::Primary | Look::Amber) { rgba(0xFFFFFF, 0.16) } else { HOVER };
        self.fill(b, radius, glow.faded((h + p * 0.5).min(1.0)));
        let ink = ink.faded(dim);
        let font = match (r.h < 31.0, matches!(look, Look::Plain)) {
            (true, true) => Font::Small,
            (true, false) => Font::SmallStrong,
            (false, true) => Font::Body,
            (false, false) => Font::Strong,
        };
        match (icon, label.is_empty()) {
            (Some(i), true) => {
                let s = if r.h >= 34.0 { 18.0 } else { 15.0 };
                self.icon(i, r.middle(s, s), ink);
            }
            (Some(i), false) => {
                let s = if r.h < 31.0 { 14.0 } else { 16.0 };
                let w = self.width(label, font);
                let x = r.x + (r.w - w - s - 6.0) * 0.5;
                self.icon(i, Rect::new(x, r.y + (r.h - s) * 0.5, s, s), ink);
                self.text(Rect::new(x + s + 6.0, r.y, w + 2.0, r.h), label, font, ink);
            }
            (None, _) => self.text_in(r, label, font, ink, Align::Center),
        }
        resp
    }

    /// How wide a button with this in it wants to be.
    pub fn button_w(&mut self, icon: bool, label: &str, h: f32) -> f32 {
        let font = if h < 31.0 { Font::SmallStrong } else { Font::Strong };
        let pad = if h < 31.0 { 24.0 } else { 28.0 };
        self.width(label, font) + pad + if icon { 20.0 } else { 0.0 }
    }

    /// One of several, side by side in a trough; returns the one picked.
    /// `on`: the picked one's ground and ink.
    pub fn segmented(
        &mut self,
        id: Id,
        r: Rect,
        labels: &[&str],
        at: usize,
        on: (Color, Color),
        tips: &[&str],
    ) -> Option<usize> {
        self.fill(r, r.h * 0.5, FILL);
        let inner = r.inset(2.0);
        let want: Vec<f32> = labels.iter().map(|l| self.width(l, Font::Strong) + 1.0).collect();
        let spare = (inner.w - want.iter().sum::<f32>()) / labels.len() as f32;
        let mut x = inner.x;
        let cells: Vec<Rect> = want
            .iter()
            .map(|w| {
                let c = Rect::new(x, inner.y, w + spare, inner.h);
                x += w + spare;
                c
            })
            .collect();
        let target = cells[at.min(cells.len() - 1)];
        let (hx, hw) = (self.spring(id, 10, target.x - inner.x), self.ease(id, 11, target.w));
        self.fill(Rect::new(inner.x + hx, inner.y, hw, inner.h), inner.h * 0.5, on.0);
        let mut picked = None;
        for (i, c) in cells.iter().enumerate() {
            let resp = self.hit(id.with(i), *c);
            let h = self.ease(id.with(i), 0, if resp.hover && i != at { 1.0 } else { 0.0 });
            self.fill(*c, c.h * 0.5, ROW_HOVER.faded(h));
            let color = if i == at { on.1 } else { TEXT2.mix(TEXT, h) };
            self.text_in(*c, labels[i], Font::Strong, color, Align::Center);
            if let Some(t) = tips.get(i) {
                self.tip(resp, *c, t);
            }
            if resp.clicked && i != at {
                picked = Some(i);
            }
        }
        picked
    }

    /// A switch, 40 by 24 at `x`, `y`.
    pub fn switch(&mut self, id: Id, x: f32, y: f32, on: bool) -> Resp {
        let r = Rect::new(x, y, 40.0, 24.0);
        let resp = self.hit(id, r);
        let t = self.spring(id, 0, if on { 1.0 } else { 0.0 });
        self.fill(r, 12.0, OFF.mix(BLUE, t.clamp(0.0, 1.0)));
        let stretch = self.ease(id, 1, if resp.held { 3.0 } else { 0.0 });
        let kx = x + 3.0 + t * (16.0 - stretch);
        self.fill(Rect::new(kx, y + 3.0, 18.0 + stretch, 18.0), 9.0, TEXT);
        resp
    }

    /// A slider from 0 to 1: the new value while it is dragged.
    pub fn slider(&mut self, id: Id, r: Rect, v: f32) -> Option<f32> {
        let resp = self.hit(id, r);
        let mut new = None;
        if resp.held {
            if let Some((mx, _)) = self.input.mouse {
                new = Some(((mx - r.x - 8.0) / (r.w - 16.0)).clamp(0.0, 1.0));
            }
        }
        if resp.focused && self.st.keyboard {
            for (k, _) in &self.input.keys {
                match k {
                    Key::Left | Key::Down => new = Some((v - 0.05).max(0.0)),
                    Key::Right | Key::Up => new = Some((v + 0.05).min(1.0)),
                    _ => {}
                }
            }
        }
        let v = new.unwrap_or(v).clamp(0.0, 1.0);
        let cy = r.center().1;
        let x = r.x + 8.0 + v * (r.w - 16.0);
        self.fill(Rect::new(r.x, cy - 2.0, r.w, 4.0), 2.0, TRACK);
        self.fill(Rect::new(r.x, cy - 2.0, x - r.x, 4.0), 2.0, BLUE);
        let g = self.ease(id, 0, if resp.hover || resp.held { 1.0 } else { 0.0 });
        self.shape(Shape {
            shadow: (6.0, 1.0, 0.4),
            ..Shape::fill(Rect::new(x - 8.0, cy - 8.0, 16.0, 16.0).inset(-g), 9.0, TEXT)
        });
        new
    }

    /// A stick: drag the dot. It stays where it is let go; a right click or a
    /// double click puts it back in the middle.
    pub fn pad(&mut self, id: Id, r: Rect, v: [f32; 2]) -> Option<[f32; 2]> {
        let resp = self.hit(id, r);
        let h = self.ease(id, 0, if resp.hover { 1.0 } else { 0.0 });
        self.shape(Shape { line: FIELD_LINE.mix(ICE, h * 0.6), line_w: 1.0, ..Shape::fill(r, r.w * 0.5, FILL) });
        let reach = r.w * 0.5 - 8.0;
        let (cx, cy) = r.center();
        let mut new = None;
        if resp.held {
            if let Some((mx, my)) = self.input.mouse {
                let (x, y) = ((mx - cx) / reach, -(my - cy) / reach);
                let m = x.hypot(y).max(1.0);
                new = Some([x / m, y / m]);
            }
        }
        if resp.hover && (self.input.right || self.input.double) {
            new = Some([0.0, 0.0]);
        }
        let v = new.unwrap_or(v);
        let (dx, dy) = (self.spring(id, 3, v[0]), self.spring(id, 4, v[1]));
        let (dx, dy) = if resp.held { (v[0], v[1]) } else { (dx, dy) };
        self.fill(Rect::new(cx + dx * reach - 7.0, cy - dy * reach - 7.0, 14.0, 14.0), 7.0, BLUE);
        new
    }

    /// A line of text to edit. `text` is what it holds; it changes as you type.
    pub fn edit(&mut self, id: Id, r: Rect, text: &mut String, placeholder: &str, font: Font, bad: bool) -> EditResp {
        let resp = self.hit(id, r);
        let mut out = EditResp { focused: resp.focused, ..Default::default() };
        if resp.hover {
            self.cursor = Cursor::Text;
        }
        let pad = 10.0;
        let inner = r.inset_xy(pad, 0.0);
        if resp.focused && !self.st.edits.contains_key(&id) {
            let mut e = Edit::new(text);
            if self.st.keyboard {
                e.select_all();
            }
            self.st.edits.insert(id, e);
            self.st.caret_at = self.st.time;
        }
        if let Some(mut e) = self.st.edits.remove(&id) {
            // Changed from outside (a reset): start from that.
            if e.text() != *text {
                e = Edit::new(text);
            }
            if self.input.double && resp.hover {
                e.select_all();
            } else if resp.held && resp.hover {
                if let Some((mx, _)) = self.input.mouse {
                    let mut best = (f32::MAX, 0);
                    for i in 0..=e.len() {
                        let x = inner.x + self.width_to(&e, i, font);
                        if (x - mx).abs() < best.0 {
                            best = ((x - mx).abs(), i);
                        }
                    }
                    e.place(best.1, !self.input.pressed);
                    self.st.caret_at = self.st.time;
                }
            }
            for (k, m) in self.input.keys.clone() {
                match k {
                    Key::Enter => out.done = true,
                    Key::Escape => out.cancelled = true,
                    _ => match e.key(k, m) {
                        Did::Changed => out.changed = true,
                        Did::Copy(t, cut) => {
                            self.copy = Some(t);
                            out.changed |= cut;
                        }
                        Did::Paste => self.want_paste = true,
                        Did::Moved => {}
                        Did::Nothing => continue,
                    },
                }
                self.st.caret_at = self.st.time;
            }
            let typed = std::mem::take(&mut self.input.typed);
            let pasted = self.input.paste.take().unwrap_or_default();
            for t in [typed, pasted] {
                if !t.is_empty() && e.insert(&t) {
                    out.changed = true;
                    self.st.caret_at = self.st.time;
                }
            }
            if out.changed {
                *text = e.text();
            }
            self.st.edits.insert(id, e);
        }
        let focus = self.ease(id, 0, if resp.focused { 1.0 } else { 0.0 });
        let line = if bad { RED_TEXT } else { FIELD_LINE.mix(ICE, focus) };
        self.shape(Shape { line, line_w: 1.0, smooth: true, ..Shape::fill(r, R_CONTROL, FIELD) });
        let was = self.clip;
        self.clip = self.clip.intersect(r.inset_xy(pad - 2.0, 1.0));
        match self.st.edits.get(&id).cloned() {
            Some(e) if resp.focused => {
                let (a, b) = e.selection();
                let caret = self.width_to(&e, e.caret(), font);
                // Keep the caret in sight.
                let shift = (caret - inner.w).max(0.0);
                let x0 = inner.x - shift;
                let h = font.line();
                let y = r.center().1 - h * 0.5;
                if a != b {
                    let (xa, xb) = (self.width_to(&e, a, font), self.width_to(&e, b, font));
                    self.fill(Rect::new(x0 + xa, y, xb - xa, h), 3.0, BLUE.alpha(0.55));
                }
                self.put(Rect::new(x0, r.y, 4000.0, r.h), &e.text(), font, TEXT, Align::Left, false);
                let on = self.st.still || ((self.st.time - self.st.caret_at) % 1.06) < 0.56;
                if on {
                    self.fill(Rect::new(x0 + caret, y, 1.5, h), 0.5, ICE);
                }
            }
            _ => {
                let (t, c) = if text.is_empty() { (placeholder, TEXT3) } else { (text.as_str(), TEXT) };
                let t = t.to_string();
                self.put(inner, &t, font, c, Align::Left, false);
            }
        }
        self.clip = was;
        out
    }

    /// How far along the first `i` characters reach.
    fn width_to(&mut self, e: &Edit, i: usize, font: Font) -> f32 {
        if i == 0 {
            return 0.0;
        }
        // A trailing space measures as nothing: close it with a bar and take that off.
        let t = e.before(i);
        let bar = self.measure.text("|", font, None).0;
        self.measure.text(&format!("{t}|"), font, None).0 - bar
    }

    /// Give a text field the keys, its text selected.
    pub fn focus_edit(&mut self, id: Id, text: &str) {
        let mut e = Edit::new(text);
        e.select_all();
        self.st.edits.remove(&self.st.focus);
        self.st.focus = id;
        self.st.edits.insert(id, e);
        self.st.caret_at = self.st.time;
        // It is drawn from the next frame on: do not lose the keys meanwhile.
        self.order.push(id);
    }

    /// A box to tick, with its label.
    pub fn checkbox(&mut self, id: Id, r: Rect, on: bool, label: &str) -> Resp {
        let resp = self.hit(id, r);
        let b = Rect::new(r.x, r.y + (r.h - 16.0) * 0.5, 16.0, 16.0);
        let t = self.ease(id, 0, if on { 1.0 } else { 0.0 });
        self.shape(Shape { line: FIELD_LINE.mix(BLUE, t), line_w: 1.0, ..Shape::fill(b, 5.0, FIELD.mix(BLUE, t)) });
        if on {
            self.icon(Icon::Check, b.inset(1.5), SPACE);
        }
        self.text(Rect::new(r.x + 24.0, r.y, r.w - 24.0, r.h), label, Font::Body, TEXT2);
        resp
    }

    /// How wide a key's cap is.
    pub fn key_w(&mut self, label: &str) -> f32 {
        self.width(label, Font::MonoStrong) + 14.0
    }
    /// A key, as on a keyboard, from `x`, around `cy`; returns its width.
    pub fn keycap(&mut self, x: f32, cy: f32, label: &str) -> f32 {
        let w = self.key_w(label);
        let r = Rect::new(x, cy - 10.0, w, 20.0);
        self.fill(r, 6.0, KEY);
        self.text_in(r, label, Font::MonoStrong, TEXT, Align::Center);
        w
    }

    /// A small pill saying something ("next session").
    pub fn badge(&mut self, right: f32, cy: f32, text: &str) {
        let w = self.width(text, Font::Caption) + 17.0;
        let r = Rect::new(right - w, cy - 10.0, w, 20.0);
        self.line(r, 10.0, FIELD_LINE, 1.0);
        self.text_in(r, text, Font::Caption, TEXT2, Align::Center);
    }

    /// A sheet with keys and what they do, by group, over everything; true:
    /// close it.
    pub fn shortcuts(&mut self, id: Id, groups: &[(&str, &[(&str, &str)])]) -> bool {
        let (w, h) = self.size;
        let all = Rect::new(0.0, 0.0, w, h);
        self.fill(all, 0.0, VEIL);
        self.zone(all);
        let come = self.arrive(id, 0.0, 1.0);
        let rows = groups.iter().map(|(_, k)| k.len()).max().unwrap_or(0) as f32;
        let r = all.middle(820.0f32.min(w - 32.0), 22.0 + 32.0 + 16.0 + 26.0 + rows * 28.0 + 18.0);
        let r = r.shifted(0.0, (1.0 - come) * 10.0);
        let mut closed = self.input.pressed && self.input.mouse.is_some_and(|p| !r.contains(p));
        self.glass(r, R_SHEET, SHEET, true);
        let inner = r.inset(22.0);
        self.text(Rect::new(inner.x, inner.y, inner.w - 40.0, 32.0), "Shortcuts", Font::Title, TEXT);
        let close = Rect::new(inner.right() - 32.0, inner.y, 32.0, 32.0);
        closed |= self.button(id.with(1), close, Some(Icon::Close), "", Look::Plain, true).clicked;
        let cols = Rect::new(inner.x, inner.y + 48.0, inner.w, inner.h - 48.0).columns(groups.len(), 28.0);
        for ((title, keys), c) in groups.iter().zip(cols) {
            self.text(Rect::new(c.x, c.y, c.w, 18.0), title, Font::Strong, ICE);
            for (i, (what, key)) in keys.iter().enumerate() {
                let y = c.y + 26.0 + i as f32 * 28.0;
                let kw = self.key_w(key);
                self.text(Rect::new(c.x, y, c.w - kw - 8.0, 24.0), what, Font::Body, TEXT2);
                self.keycap(c.right() - kw, y + 12.0, key);
            }
        }
        closed
    }

    /// The end of a path, which tells it from others like it, in this width.
    pub fn path_end(&mut self, path: &str, font: Font, w: f32) -> String {
        let mut end = path;
        let mut shown = path.to_string();
        while self.width(&shown, font) > w {
            let Some((at, _)) = end.char_indices().skip(1).find(|(_, c)| matches!(c, '\\' | '/')) else { break };
            end = &end[at..];
            shown = format!("\u{2026}{end}");
        }
        shown
    }

    /// Scroll what follows inside `r`; returns how far down it is scrolled.
    /// Close with [`Ui::scroll_end`].
    pub fn scroll(&mut self, id: Id, r: Rect) -> f32 {
        let over =
            self.input.mouse.is_some_and(|p| r.contains(p) && self.st.zone(p).is_none_or(|l| l <= self.cur));
        let wheel = if over { self.input.wheel } else { 0.0 };
        let (dt, still) = (self.st.dt, self.st.still);
        let s = self.st.scroll.entry(id).or_default();
        s.1 = (s.1 - wheel * 64.0).max(0.0);
        s.0 = if still || (s.0 - s.1).abs() < 0.5 { s.1 } else { s.0 + (s.1 - s.0) * (1.0 - (-dt / 0.06).exp()) };
        self.clip = r;
        s.0.round()
    }
    /// `bottom`: where the scrolled content ended (as drawn).
    pub fn scroll_end(&mut self, id: Id, r: Rect, bottom: f32) {
        self.clip = Rect::EVERYWHERE;
        let s = self.st.scroll.entry(id).or_default();
        let content = bottom + s.0.round() - r.y;
        let most = (content - r.h).max(0.0);
        s.1 = s.1.min(most);
        s.0 = s.0.min(most);
        let at = s.0;
        if most > 1.0 {
            let h = (r.h * r.h / content).max(28.0);
            let y = r.y + (r.h - h) * (at / most);
            self.fill(Rect::new(r.right() - 5.0, y, 3.0, h), 1.5, rgba(0xFFFFFF, 0.28));
        }
    }
    /// Scroll straight to the end (a list that follows). `most`: how far that is.
    pub fn scroll_to(&mut self, id: Id, most: f32) {
        self.st.scroll.insert(id, (most.max(0.0), most.max(0.0)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mono;
    impl Measure for Mono {
        fn text(&mut self, t: &str, f: Font, _: Option<f32>) -> (f32, f32) {
            (t.chars().count() as f32 * f.spec().0 * 0.5, f.line())
        }
    }

    fn at(x: f32, y: f32) -> Input {
        Input { mouse: Some((x, y)), ..Default::default() }
    }

    #[test]
    fn a_click_is_a_press_and_a_release_on_the_same_control() {
        let (mut st, r) = (State { still: true, ..Default::default() }, Rect::new(0.0, 0.0, 100.0, 30.0));
        let id = Id::of("b");
        let mut go = |input: Input, t: f64| {
            let mut m = Mono;
            let mut ui = Ui::new(&mut st, input, &mut m, (800.0, 600.0), 2, t);
            let resp = ui.button(id, r, None, "Go", Look::Plain, true);
            ui.finish(1);
            resp.clicked
        };
        assert!(!go(Input { pressed: true, down: true, ..at(10.0, 10.0) }, 0.0));
        assert!(go(Input { released: true, ..at(12.0, 10.0) }, 0.1));
        // Pressed here, let go elsewhere; pressed elsewhere, let go here.
        assert!(!go(Input { pressed: true, down: true, ..at(10.0, 10.0) }, 0.2));
        assert!(!go(Input { released: true, ..at(300.0, 10.0) }, 0.3));
        assert!(!go(Input { pressed: true, down: true, ..at(300.0, 10.0) }, 0.4));
        assert!(!go(Input { released: true, ..at(10.0, 10.0) }, 0.5));
    }

    #[test]
    fn what_is_on_top_gets_the_click() {
        let mut st = State { still: true, ..Default::default() };
        let r = Rect::new(0.0, 0.0, 100.0, 30.0);
        let mut go = |input: Input| {
            let mut m = Mono;
            let mut ui = Ui::new(&mut st, input, &mut m, (800.0, 600.0), 3, 0.0);
            let under = ui.button(Id::of("under"), r, None, "Under", Look::Plain, true);
            ui.layer(1);
            ui.glass(Rect::new(0.0, 0.0, 200.0, 200.0), 8.0, SHEET, true);
            let over = ui.button(Id::of("over"), r, None, "Over", Look::Plain, true);
            ui.finish(2);
            (under.clicked, over.clicked)
        };
        go(at(10.0, 10.0));
        go(Input { pressed: true, down: true, ..at(10.0, 10.0) });
        assert_eq!(go(Input { released: true, ..at(10.0, 10.0) }), (false, true));
    }

    #[test]
    fn tab_reaches_controls_and_enter_presses_them() {
        let mut st = State { still: true, ..Default::default() };
        let mut go = |keys: &[Key]| {
            let mut m = Mono;
            let input = Input { keys: keys.iter().map(|k| (*k, Mods::default())).collect(), ..Default::default() };
            let mut ui = Ui::new(&mut st, input, &mut m, (800.0, 600.0), 1, 0.0);
            let a = ui.button(Id::of("a"), Rect::new(0.0, 0.0, 50.0, 30.0), None, "A", Look::Plain, true).clicked;
            let b = ui.button(Id::of("b"), Rect::new(60.0, 0.0, 50.0, 30.0), None, "B", Look::Plain, true).clicked;
            ui.finish(0);
            (a, b)
        };
        // The app's keys stay the app's until F6.
        go(&[]);
        assert_eq!(go(&[Key::Tab]), (false, false));
        assert_eq!(go(&[Key::Enter]), (false, false));
        go(&[Key::F6]);
        go(&[Key::Tab]);
        assert_eq!(go(&[Key::Enter]), (false, true));
        go(&[Key::Escape]);
        assert_eq!(go(&[Key::Enter]), (false, false));
    }

    #[test]
    fn a_field_types() {
        let mut st = State { still: true, ..Default::default() };
        let mut text = "90".to_string();
        let r = Rect::new(0.0, 0.0, 100.0, 34.0);
        let mut go = |input: Input, text: &mut String| {
            let mut m = Mono;
            let mut ui = Ui::new(&mut st, input, &mut m, (800.0, 600.0), 1, 0.0);
            let resp = ui.edit(Id::of("hz"), r, text, "", Font::Body, false);
            ui.finish(0);
            resp
        };
        go(Input { pressed: true, down: true, ..at(95.0, 10.0) }, &mut text);
        go(Input { released: true, ..at(95.0, 10.0) }, &mut text);
        assert!(go(Input { typed: "0".into(), ..at(95.0, 10.0) }, &mut text).changed);
        assert_eq!(text, "900");
        let k = |k| Input { keys: vec![(k, Mods::default())], ..Default::default() };
        assert!(go(k(Key::Backspace), &mut text).changed);
        assert_eq!(text, "90");
        assert!(go(k(Key::Enter), &mut text).done);
        // A click elsewhere takes the keys away.
        go(Input { pressed: true, down: true, ..at(500.0, 500.0) }, &mut text);
        assert!(!go(Input { typed: "5".into(), ..Default::default() }, &mut text).changed);
    }

    #[test]
    fn springs_settle() {
        let mut st = State::default();
        let mut m = Mono;
        let mut v = 0.0;
        for i in 0..120 {
            let mut ui = Ui::new(&mut st, Input::default(), &mut m, (1.0, 1.0), 1, i as f64 / 90.0);
            v = ui.spring(Id::of("s"), 0, if i == 0 { 0.0 } else { 1.0 });
            ui.finish(0);
        }
        assert!((v - 1.0).abs() < 0.01, "{v}");
    }

    #[test]
    fn scrolling_stops_at_the_end() {
        let mut st = State { still: true, ..Default::default() };
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut go = |wheel: f32| {
            let mut m = Mono;
            let mut ui = Ui::new(&mut st, Input { wheel, ..at(5.0, 5.0) }, &mut m, (100.0, 100.0), 1, 0.0);
            let y = ui.scroll(Id::of("s"), r);
            ui.scroll_end(Id::of("s"), r, 250.0 - y);
            ui.finish(0);
            y
        };
        go(-10.0);
        assert_eq!(go(0.0), 150.0);
        go(100.0);
        assert_eq!(go(0.0), 0.0);
    }
}
