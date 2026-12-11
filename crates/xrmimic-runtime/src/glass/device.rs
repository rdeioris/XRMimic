//! The inspector's Device tab: the headset XRMimic pretends to be. Fields
//! are grouped by when a change takes effect, checked as they are typed, and
//! used once applied.

use super::*;
use crate::devstore;
use xrmimic_core::device::{DeviceProfile, CONTROLLERS, OPTIONAL_EXTENSIONS};

/// Text fields: (settings key, label), in the order they are applied in.
const FIELDS: [(&str, &str); 13] = [
    ("name", "System name"),
    ("vendor_id", "Vendor ID"),
    ("eye_width", "Width per eye (px)"),
    ("eye_height", "Height per eye (px)"),
    ("refresh_rates", "Refresh rates (Hz)"),
    ("default_refresh", "Refresh rate in use (Hz)"),
    ("eye_height_m", "Eye height (m)"),
    ("ipd_mm", "Eye distance, IPD (mm)"),
    ("fov_left", "Field of view, left (\u{b0})"),
    ("fov_right", "Right (\u{b0})"),
    ("fov_up", "Up (\u{b0})"),
    ("fov_down", "Down (\u{b0})"),
    ("play_area_m", "Play area (m)"),
];

/// Groups of fields: (title, when a change takes effect, its fields).
const GROUPS: [(&str, &str, std::ops::Range<usize>); 2] =
    [("Headset", "next session", 0..7), ("Optics and room", "applies now", 7..13)];

/// The device as the tab shows it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Form {
    fields: Vec<String>,
    controllers: String,
    /// On or off, in [`OPTIONAL_EXTENSIONS`]'s order.
    extensions: Vec<bool>,
}

impl Form {
    fn of(d: &DeviceProfile) -> Form {
        let ini = d.to_ini();
        let value = |key: &str| ini.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or("").to_string();
        Form {
            fields: FIELDS.iter().map(|(k, _)| value(k)).collect(),
            controllers: d.controllers.clone(),
            extensions: OPTIONAL_EXTENSIONS.iter().map(|(n, _, _)| d.extensions.iter().any(|e| e == n)).collect(),
        }
    }

    /// The device this makes, or what is wrong with each field.
    fn read(&self, from: &DeviceProfile) -> Result<DeviceProfile, Vec<(usize, String)>> {
        let mut d = from.clone();
        let mut bad = Vec::new();
        for (i, (key, _)) in FIELDS.iter().enumerate() {
            if let Err(e) = d.set(key, self.fields[i].trim()) {
                let e = e.strip_prefix(&format!("{key}: ")).unwrap_or(&e);
                bad.push((i, capital(e)));
            }
        }
        if !bad.is_empty() {
            return Err(bad);
        }
        d.controllers = self.controllers.clone();
        d.extensions =
            OPTIONAL_EXTENSIONS.iter().zip(&self.extensions).filter(|(_, on)| **on).map(|((n, _, _), _)| n.to_string()).collect();
        // A preset, if it comes out as one.
        d.preset = "custom".into();
        Ok(DeviceProfile::presets().into_iter().find(|p| Form::of(p) == *self).unwrap_or(d))
    }
}

pub struct Panel {
    form: Form,
    /// The device in use, as the form shows it.
    used: Form,
    /// The device store's generation last shown.
    seen: u64,
    search: String,
}

/// Tests: apply a preset, as its chip and Apply would.
pub fn apply_preset(id: &str) {
    if let Some(p) = DeviceProfile::preset_by_id(id) {
        apply(p);
    }
}

fn apply(d: DeviceProfile) {
    let text = format!("{}, {} x {} per eye", d.name, d.eye_width, d.eye_height);
    let more = if devstore::current().extensions != d.extensions { ". Extensions change when the app starts again." } else { "" };
    match devstore::set(d) {
        Ok(Some(_)) => notify::post(Note::new("Device changed", format!("{text}{more}"))),
        Ok(None) => notify::post(Note::new("Device changed", format!("{text}, for this run only{more}"))),
        Err(e) => notify::post(Note::error("The device is in use but was not saved", e)),
    }
}

impl Panel {
    pub fn new() -> Panel {
        Panel { form: Form::default(), used: Form::default(), seen: 0, search: String::new() }
    }

    /// Show the device in use.
    pub fn load(&mut self) {
        self.seen = devstore::generation();
        self.used = Form::of(&devstore::current());
        self.form = self.used.clone();
    }

    /// Every frame: the device may change elsewhere (the control API).
    pub fn sync(&mut self) {
        if devstore::generation() != self.seen {
            self.load();
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, view: Rect) {
        let id = Id::of("device");
        let read = self.form.read(&devstore::current());
        let bad = read.as_ref().err().cloned().unwrap_or_default();
        let dirty = self.form != self.used;

        // What is not applied yet says so at the bottom.
        let up = ui.spring(id, 0, if dirty { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        const FOOT: f32 = 58.0;
        let list = Rect::new(view.x, view.y, view.w, view.h - (FOOT - 8.0) * up);
        let top = ui.scroll(id, list);
        let area = list.inset_xy(13.0, 0.0);
        let mut y = list.y + 4.0 - top;

        // The presets.
        let presets = DeviceProfile::presets();
        let at = presets.iter().position(|p| Form::of(p) == self.form);
        let look = |on: bool| if on { Look::On } else { Look::Plain };
        let items: Vec<(&str, Look)> = presets.iter().enumerate().map(|(i, p)| (short(p), look(at == Some(i)))).collect();
        let (picked, end) = chips(ui, id.with(1), Rect::new(area.x, y, area.w, 0.0), &items, 30.0, 6.0);
        if let Some(i) = picked {
            self.form = Form::of(&presets[i]);
            ui.st.blur();
        }
        y = end + 12.0;

        for (g, (name, when, fields)) in GROUPS.into_iter().enumerate() {
            let gid = id.with(10 + g);
            let h = ui.tall(gid, 260.0);
            let card = Rect::new(area.x, y, area.w, h);
            ui.card(card, CARD, CARD_LINE);
            head(ui, card, name, when);
            let cols = card.inset_xy(12.0, 0.0).columns(2, 10.0);
            let mut cy = card.y + 44.0;
            for pair in fields.collect::<Vec<_>>().chunks(2) {
                let mut tall: f32 = 0.0;
                for (k, &f) in pair.iter().enumerate() {
                    let col = cols[k];
                    let wrong = bad.iter().find(|(i, _)| *i == f).map(|(_, e)| e.as_str());
                    ui.text(Rect::new(col.x, cy, col.w, 16.0), FIELDS[f].1, Font::Small, TEXT2);
                    let r = Rect::new(col.x, cy + 20.0, col.w, 32.0);
                    let resp = ui.edit(id.with(100 + f), r, &mut self.form.fields[f], "", Font::Body, wrong.is_some());
                    if resp.cancelled {
                        self.form.fields[f] = self.used.fields[f].clone();
                        ui.st.blur();
                    }
                    if resp.done {
                        ui.st.blur();
                    }
                    let mut h = 52.0;
                    if let Some(e) = wrong {
                        h += 4.0 + ui.wrapped(Rect::new(col.x, cy + 56.0, col.w, 0.0), e, Font::Small, RED_TEXT);
                    }
                    tall = tall.max(h);
                }
                cy += tall + 10.0;
            }
            ui.set_tall(gid, cy + 2.0 - card.y);
            y += h + 12.0;
        }

        // The controllers.
        let gid = id.with(20);
        let h = ui.tall(gid, 160.0);
        let card = Rect::new(area.x, y, area.w, h);
        ui.card(card, CARD, CARD_LINE);
        head(ui, card, "Controllers", "next session");
        let items: Vec<(&str, Look)> = CONTROLLERS.iter().map(|(p, l, _)| (*l, look(*p == self.form.controllers))).collect();
        let (picked, end) = chips(ui, id.with(2), Rect::new(card.x + 12.0, card.y + 44.0, card.w - 24.0, 0.0), &items, 30.0, 6.0);
        if let Some(i) = picked {
            self.form.controllers = CONTROLLERS[i].0.into();
        }
        ui.set_tall(gid, end + 12.0 - card.y);
        y += h + 12.0;

        // The extensions.
        let gid = id.with(21);
        let h = ui.tall(gid, 600.0);
        let card = Rect::new(area.x, y, area.w, h);
        ui.card(card, CARD, CARD_LINE);
        head(ui, card, "Extensions", "next app launch");
        let c = card.inset_xy(12.0, 0.0);
        let mut cy = card.y + 44.0;
        let on = self.form.extensions.iter().filter(|on| **on).count();
        let hint = format!("Search {} extensions, {on} on", OPTIONAL_EXTENSIONS.len());
        let resp = ui.edit(id.with(3), Rect::new(c.x, cy, c.w, 32.0), &mut self.search, &hint, Font::Body, false);
        if resp.cancelled {
            self.search.clear();
            ui.st.blur();
        }
        cy += 32.0 + 10.0;
        let want = self.search.trim().to_lowercase();
        let mut shown = 0;
        for (i, (name, _, what)) in OPTIONAL_EXTENSIONS.iter().enumerate() {
            if !name.to_lowercase().contains(&want) && !what.to_lowercase().contains(&want) {
                continue;
            }
            shown += 1;
            let row = Rect::new(c.x - 6.0, cy, c.w + 12.0, 42.0);
            // The whole row is the switch.
            let rid = id.with(300 + i);
            let resp = ui.hit(rid.with(1), Rect::new(row.x, cy, row.w - 50.0, row.h));
            let hover = ui.ease(rid, 9, if resp.hover { 1.0 } else { 0.0 });
            ui.fill(row, R_CONTROL, ROW_HOVER.faded(hover));
            let tw = c.w - 52.0;
            let what = capital(what);
            ui.text(Rect::new(c.x, cy + 3.0, tw, 18.0), &what, Font::Body, TEXT);
            ui.text(Rect::new(c.x, cy + 21.0, tw, 16.0), name, Font::Mono, TEXT3);
            if ui.width(&what, Font::Body) > tw {
                ui.tip(resp, row, &what);
            }
            let sw = ui.switch(rid, c.right() - 40.0, cy + 9.0, self.form.extensions[i]);
            if resp.clicked || sw.clicked {
                self.form.extensions[i] = !self.form.extensions[i];
            }
            cy += 44.0;
        }
        if shown == 0 {
            ui.text(Rect::new(c.x, cy, c.w, 20.0), "No extension has this in its name.", Font::Small, TEXT2);
            cy += 24.0;
        }
        ui.set_tall(gid, cy + 8.0 - card.y);
        y += h;
        ui.scroll_end(id, list, y + 10.0);

        if up > 0.02 {
            let r = Rect::new(view.x, view.bottom() + 8.0 - FOOT * up, view.w, FOOT);
            ui.fill(Rect::new(view.x, r.y, view.w, 1.0), 0.0, LINE);
            let text = if bad.is_empty() { "Not in use until you apply." } else { "Fix the fields in red first." };
            let c = r.inset_xy(15.0, 0.0);
            let aw = ui.button_w(false, "Apply", 34.0) + 8.0;
            let rw = ui.button_w(false, "Revert", 34.0);
            let apply_r = Rect::new(c.right() - aw, r.y + 11.0, aw, 34.0);
            let revert_r = Rect::new(apply_r.x - 8.0 - rw, r.y + 11.0, rw, 34.0);
            let tw = revert_r.x - 10.0 - c.x;
            ui.text(Rect::new(c.x, r.y + 10.0, tw, 18.0), "Unsaved changes", Font::Strong, TEXT);
            ui.text(Rect::new(c.x, r.y + 28.0, tw, 16.0), text, Font::Small, TEXT2);
            if ui.button(id.with(5), revert_r, None, "Revert", Look::Plain, dirty).clicked {
                self.form = self.used.clone();
                ui.st.blur();
            }
            if ui.button(id.with(6), apply_r, None, "Apply", Look::Primary, dirty && bad.is_empty()).clicked {
                if let Ok(d) = read {
                    apply(d);
                    ui.st.blur();
                }
            }
        }
    }
}

/// A card's title and when its changes take effect.
fn head(ui: &mut Ui, card: Rect, title: &str, when: &str) {
    ui.text(Rect::new(card.x + 12.0, card.y + 12.0, card.w * 0.5, 20.0), title, Font::Strong, TEXT);
    ui.badge(card.right() - 12.0, card.y + 22.0, when);
}

/// What a preset's chip says.
fn short(p: &DeviceProfile) -> &'static str {
    match p.preset.as_str() {
        "quest2" => "Quest 2",
        "quest3" => "Quest 3",
        "questpro" => "Quest Pro",
        "index" => "Index",
        "vivepro2" => "Vive Pro 2",
        "varjoxr4" => "Varjo XR-4",
        "reverbg2" => "Reverb G2",
        _ => "Other",
    }
}

/// Starting with a capital.
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_comes_back_from_the_form() {
        for p in DeviceProfile::presets() {
            let f = Form::of(&p);
            assert!(f.fields.iter().all(|v| !v.is_empty()), "{f:?}");
            assert_eq!(f.read(&DeviceProfile::quest2()).unwrap().preset, p.preset);
            assert_ne!(short(&p), "Other", "{}", p.preset);
        }
    }

    #[test]
    fn a_wrong_field_says_what_is_wrong() {
        let mut f = Form::of(&DeviceProfile::quest2());
        let ipd = FIELDS.iter().position(|(k, _)| *k == "ipd_mm").unwrap();
        f.fields[ipd] = "120".into();
        let bad = f.read(&DeviceProfile::quest2()).unwrap_err();
        assert_eq!(bad, [(ipd, "120 is out of range (40 to 90)".to_string())]);
        f.fields[ipd] = "64".into();
        let d = f.read(&DeviceProfile::quest2()).unwrap();
        assert_eq!((d.preset.as_str(), d.ipd), ("custom", 0.064));
    }

    #[test]
    fn every_field_is_in_one_group() {
        let mut all: Vec<usize> = GROUPS.iter().flat_map(|g| g.2.clone()).collect();
        all.sort();
        assert_eq!(all, (0..FIELDS.len()).collect::<Vec<_>>());
    }
}
