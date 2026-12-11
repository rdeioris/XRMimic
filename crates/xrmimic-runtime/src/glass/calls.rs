//! The inspector's Calls tab: the OpenXR calls the app made, newest last.

use super::*;
use crate::trace::{self, Entry};

const ROW: f32 = 32.0;

pub struct Panel {
    /// The calls shown, oldest first.
    rows: Vec<Arc<Entry>>,
    last: u64,
    filter: String,
    /// What the rows were picked with.
    picked: (String, bool, bool),
    /// Follow new calls.
    live: bool,
    errors: bool,
    sel: Option<Arc<Entry>>,
    /// Frames left to bring the one just picked into view.
    reveal: u32,
}

impl Panel {
    pub fn new() -> Panel {
        Panel {
            rows: Vec::new(),
            last: 0,
            filter: String::new(),
            picked: Default::default(),
            live: true,
            errors: false,
            sel: None,
            reveal: 0,
        }
    }

    /// Pick up the calls made since (all of them again when the filter changes).
    fn update(&mut self, hide: bool) {
        let want = (self.filter.trim().to_lowercase(), hide, self.errors);
        if want != self.picked {
            self.picked = want;
            self.rows.clear();
            self.last = 0;
        } else if !self.live {
            return;
        }
        let new = trace::since(self.last);
        if let Some(e) = new.last() {
            self.last = e.seq;
        }
        let (f, hide, errors) = &self.picked;
        self.rows.extend(new.into_iter().filter(|e| shows(e, f, *hide, *errors)));
        // No more than the trace keeps.
        let over = self.rows.len().saturating_sub(trace::CAPACITY);
        self.rows.drain(..over);
    }

    pub fn draw(&mut self, ui: &mut Ui, view: Rect, hide: &mut bool) {
        let id = Id::of("calls");
        let area = view.inset_xy(13.0, 0.0);
        let mut y = view.y + 2.0;
        let field = Rect::new(area.x, y, area.w, 34.0);
        let resp = ui.edit(id.with(3), field, &mut self.filter, "Filter by name, argument or result", Font::Body, false);
        if resp.cancelled {
            self.filter.clear();
            ui.st.blur();
        }
        y += 42.0;
        let look = |on: bool| if on { Look::On } else { Look::Plain };
        let items = [
            ("Live", look(self.live)),
            ("Hide per-frame", look(*hide)),
            ("Errors only", look(self.errors)),
            ("Clear", Look::Plain),
        ];
        let (picked, end) = chips(ui, id.with(1), Rect::new(area.x, y, area.w, 0.0), &items, 28.0, 6.0);
        match picked {
            Some(0) => self.live = !self.live,
            Some(1) => *hide = !*hide,
            Some(2) => self.errors = !self.errors,
            Some(_) => {
                trace::clear();
                self.rows.clear();
                self.sel = None;
            }
            None => {}
        }
        y = end + 8.0;
        self.update(*hide);

        // Below the list: how many, and the call picked.
        let mut foot = Rect::new(area.x, y, area.w, view.bottom() - y);
        if let Some(e) = self.sel.clone() {
            let r = foot.cut_bottom(ui.tall(id.with(2), 160.0).min(foot.h * 0.5), 8.0);
            if !self.detail(ui, id.with(2), r, &e, view.h * 0.4) {
                self.sel = None;
            }
        }
        let count = foot.cut_bottom(18.0, 6.0);
        let text = match (self.live, self.rows.len()) {
            (_, 1) => "1 call".to_string(),
            (true, n) => format!("{n} calls"),
            (false, n) => format!("{n} calls, paused"),
        };
        ui.text(count, &text, Font::Small, TEXT2);

        let list = Rect::new(view.x + 5.0, foot.y, view.w - 10.0, foot.h);
        let n = self.rows.len();
        // Looking back stops the list.
        let over = ui.input.mouse.is_some_and(|p| list.contains(p));
        if over && ui.input.wheel > 0.0 {
            self.live = false;
        }
        if self.live {
            ui.scroll_to(id, n as f32 * ROW - list.h);
        }
        let mut top = ui.scroll(id, list);
        if self.reveal > 0 {
            // Its details take room below the list.
            self.reveal -= 1;
            let at = self.sel.as_ref().and_then(|s| self.rows.iter().position(|e| e.seq == s.seq));
            if let Some(low) = at.map(|i| (i + 1) as f32 * ROW - list.h).filter(|low| top < *low) {
                ui.scroll_to(id, low);
                top = ui.scroll(id, list);
            }
        }
        if n == 0 {
            let text = if self.filter.is_empty() && !self.errors { "No calls yet." } else { "No call matches." };
            ui.text_in(Rect::new(list.x, list.y + 24.0, list.w, 20.0), text, Font::Body, TEXT2, Align::Center);
        }
        let first = (top / ROW) as usize;
        for (i, e) in self.rows.iter().enumerate().skip(first).take((list.h / ROW) as usize + 2) {
            let r = Rect::new(list.x, list.y + i as f32 * ROW - top, list.w, ROW);
            let resp = ui.hit(id.with(10).with(e.seq as usize), r);
            let on = self.sel.as_ref().is_some_and(|s| s.seq == e.seq);
            if on || resp.hover {
                ui.fill(r, 8.0, if on { PICKED } else { ROW_HOVER });
            }
            let c = r.inset_xy(8.0, 0.0);
            let time = format!("{:.3}", e.t_ms);
            let tw = ui.width(&time, Font::Mono).max(66.0);
            ui.text(Rect::new(c.x, c.y, tw + 1.0, ROW), &time, Font::Mono, TEXT3);
            let (result, color) = result(e);
            let rw = ui.width(&result, Font::Mono).min(c.w * 0.45);
            ui.text_in(Rect::new(c.right() - rw - 1.0, c.y, rw + 1.0, ROW), &result, Font::Mono, color, Align::Right);
            ui.text(Rect::new(c.x + tw + 10.0, c.y, c.w - tw - rw - 20.0, ROW), e.name, Font::Body, TEXT);
            // On the press: new calls move the rows from under the mouse.
            if (resp.hover && ui.input.pressed) || (resp.clicked && ui.st.keyboard) {
                self.sel = if on { None } else { Some(e.clone()) };
                self.live = false;
                self.reveal = 4;
            }
        }
        ui.scroll_end(id, list, list.y + n as f32 * ROW - top);
    }

    /// One call in full; false: closed.
    fn detail(&mut self, ui: &mut Ui, id: Id, r: Rect, e: &Entry, most: f32) -> bool {
        ui.card(r, rgba(0xFFFFFF, 0.06), rgba(0xFFFFFF, 0.12));
        let c = r.inset(12.0);
        let close = Rect::new(c.right() - 28.0, c.y - 2.0, 28.0, 28.0);
        let closed = ui.button(id.with(1), close, Some(Icon::Close), "", Look::Bare, true).clicked;
        let cw = ui.button_w(true, "Copy", 28.0);
        let copy = Rect::new(close.x - 6.0 - cw, c.y - 2.0, cw, 28.0);
        if ui.button(id.with(2), copy, Some(Icon::Copy), "Copy", Look::Plain, true).clicked {
            ui.copy = Some(e.line());
        }
        ui.text(Rect::new(c.x, c.y, copy.x - 8.0 - c.x, 24.0), e.name, Font::Strong, TEXT);
        let (_, color) = result(e);
        let line = format!("{:?}, {} \u{b5}s, thread {}", e.result, e.dur_us, e.thread);
        ui.text(Rect::new(c.x, c.y + 28.0, c.w, 16.0), &line, Font::Mono, color);
        let body = Rect::new(c.x, c.y + 50.0, c.w + 8.0, (c.h - 50.0).max(0.0));
        let top = ui.scroll(id, body);
        let mut y = body.y - top;
        for (what, text) in [("", &e.args), ("Returned", &e.outs)] {
            if text.is_empty() {
                continue;
            }
            if !what.is_empty() {
                y += 6.0;
                ui.text(Rect::new(c.x, y, c.w, 16.0), what, Font::Caption, TEXT3);
                y += 17.0;
            }
            // A line an argument.
            let text = text.replace(", ", ",\n");
            y += ui.wrapped(Rect::new(c.x, y, c.w - 6.0, 0.0), &text, Font::Mono, TEXT2);
        }
        ui.scroll_end(id, body, y);
        // As drawn, the card's edges and head, and all of the text.
        ui.set_tall(id, (12.0 + 50.0 + (y + top - body.y) + 12.0).min(most));
        !closed
    }
}

/// A call is in the list: the filter (lower case) is in its name, arguments,
/// outputs or result.
fn shows(e: &Entry, f: &str, hide: bool, errors: bool) -> bool {
    if (hide && e.per_frame()) || (errors && e.result.into_raw() >= 0) {
        return false;
    }
    let has = |s: &str| s.to_lowercase().contains(f);
    f.is_empty() || has(e.name) || has(&e.args) || has(&e.outs) || has(&format!("{:?}", e.result))
}

/// What a row says on the right: how long it took, or what went wrong.
fn result(e: &Entry) -> (String, Color) {
    if e.result.into_raw() < 0 {
        (format!("{:?}", e.result), RED_TEXT)
    } else {
        (format!("{} \u{b5}s", e.dur_us), TEXT3)
    }
}
