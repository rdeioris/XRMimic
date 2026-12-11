//! The inspector's Library tab: recordings and scripts, to run again.

use super::*;
use crate::{record, script};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

struct File {
    path: PathBuf,
    name: String,
    modified: SystemTime,
    /// A recording's frames.
    frames: Option<u64>,
}

pub struct Panel {
    files: Vec<File>,
    /// Why the folder cannot be read.
    error: Option<String>,
    looked: f64,
    /// A file being renamed, and to what.
    rename: Option<(PathBuf, String)>,
    /// A file about to be deleted.
    delete: Option<PathBuf>,
    /// What is running, and since when.
    run: Option<(String, f64)>,
    /// What the last run from here came to.
    last: Option<(String, serde_json::Value)>,
}

impl Panel {
    pub fn new() -> Panel {
        Panel { files: Vec::new(), error: None, looked: -10.0, rename: None, delete: None, run: None, last: None }
    }

    /// Run a recording or script.
    pub fn replay(&mut self, path: &Path) {
        let body = serde_json::json!({ "path": path, "async": true });
        match script::run_request(&body) {
            Ok(_) => {
                self.run = Some((file_name(path), -1.0));
                self.last = None;
            }
            Err(e) => notify::post(Note::error("It did not start", e.message())),
        }
    }

    fn look(&mut self) {
        let dir = record::folder();
        match std::fs::read_dir(&dir) {
            Ok(list) => {
                self.error = None;
                let mut files: Vec<File> = list
                    .flatten()
                    .map(|e| (e.path(), e.metadata()))
                    .filter(|(p, _)| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("rhai")))
                    .map(|(path, meta)| {
                        let modified = meta.and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                        // Read again only when it changed.
                        let known = self.files.iter().find(|f| f.path == path && f.modified == modified);
                        let frames = known.map(|f| f.frames).unwrap_or_else(|| frames(&path));
                        File { name: file_name(&path), path, modified, frames }
                    })
                    .collect();
                files.sort_by_key(|f| std::cmp::Reverse(f.modified));
                self.files = files;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.error = None;
                self.files.clear();
            }
            // An app's sandbox (Chrome's) may keep it out of reach.
            Err(e) => self.error = Some(format!("{} cannot be read from this app: {e}", dir.display())),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, view: Rect) {
        let time = ui.time();
        if time - self.looked > 1.0 {
            self.looked = time;
            self.look();
        }
        self.follow(time);
        let id = Id::of("library");
        let top = ui.scroll(id, view);
        let area = view.inset_xy(13.0, 0.0);
        let mut y = view.y + 2.0 - top;

        let dir = record::folder();
        let bw = ui.button_w(true, "Open folder", 30.0);
        let br = Rect::new(area.right() - bw, y, bw, 30.0);
        ui.text(Rect::new(area.x, y, area.w - bw - 10.0, 30.0), &tail(&dir), Font::Mono, TEXT2);
        if ui.button(id.with(1), br, Some(Icon::Folder), "Open folder", Look::Plain, true).clicked {
            let _ = std::fs::create_dir_all(&dir);
            open(dir, false);
        }
        y += 42.0;

        if let Some((name, since)) = self.run.clone() {
            self.running(ui, id, Rect::new(area.x, y, area.w, 68.0), &name, time - since);
            y += 68.0 + 12.0;
        } else if let Some((name, report)) = self.last.clone() {
            y += self.result(ui, id, area, y, &name, &report) + 12.0;
        }

        if let Some(e) = self.error.clone() {
            y += ui.wrapped(Rect::new(area.x, y, area.w, 0.0), &e, Font::Body, TEXT2);
        } else if self.files.is_empty() {
            let r = Rect::new(area.x, y + 24.0, area.w, 20.0);
            ui.text_in(r, "No recordings yet", Font::Strong, TEXT, Align::Center);
            let hint = "Press Record (F9), use the headset, press it again: it appears here, ready to replay.";
            let w = (area.w - 40.0).min(280.0);
            let h = ui.wrapped(Rect::new(area.x + (area.w - w) * 0.5, y + 50.0, w, 0.0), hint, Font::Small, TEXT2);
            y += 60.0 + h;
        }
        let files = std::mem::take(&mut self.files);
        for f in &files {
            y += self.row(ui, id, area, y, f) + 2.0;
        }
        self.files = files;
        ui.scroll_end(id, view, y + 10.0);
    }

    /// The recording being replayed.
    fn running(&mut self, ui: &mut Ui, id: Id, card: Rect, name: &str, time: f64) {
        ui.card(card, BLUE.alpha(0.13), BLUE.alpha(0.5));
        let c = card.inset_xy(12.0, 0.0);
        let sw = ui.button_w(true, "Stop", 30.0);
        let stop = Rect::new(c.right() - sw, c.y + 12.0, sw, 30.0);
        let tw = stop.x - 10.0 - c.x;
        ui.text(Rect::new(c.x, c.y + 9.0, tw, 18.0), "Replaying", Font::Strong, TEXT);
        let line = format!("{name}, {}", clock(time.max(0.0) as u64));
        ui.text(Rect::new(c.x, c.y + 28.0, tw, 16.0), &line, Font::Small, TEXT2);
        if ui.button(id.with(2), stop, Some(Icon::Stop), "Stop", Look::Strong, true).clicked {
            script::cancel();
        }
        // A script does not say how far it is: something that moves.
        let t = if ui.st.still { 0.5 } else { (time * 0.6).fract() as f32 };
        let bar = Rect::new(c.x, c.y + 54.0, c.w, 4.0);
        ui.fill(bar, 2.0, rgba(0xFFFFFF, 0.14));
        let (a, b) = ((t * 1.4 - 0.4).clamp(0.0, 1.0), (t * 1.4).clamp(0.0, 1.0));
        if b > a {
            ui.fill(Rect::new(bar.x + a * bar.w, bar.y, (b - a) * bar.w, 4.0), 2.0, BLUE);
        }
    }

    /// What the last run came to; returns how tall.
    fn result(&mut self, ui: &mut Ui, id: Id, area: Rect, y: f32, name: &str, report: &serde_json::Value) -> f32 {
        let passed = report["passed"].as_bool() == Some(true);
        let error = report["error"].as_str().unwrap_or("");
        let (head, color) = match (passed, error) {
            (true, _) => ("Done", ICE),
            (false, "stopped") => ("Stopped", TEXT),
            (false, _) => ("Failed", RED_TEXT),
        };
        let n = |k: &str| report[k].as_u64().unwrap_or(0);
        let mut text = format!("{name}, {} frames", n("frames"));
        if n("checks") > 0 {
            text += &format!(", {} of {} checks passed", n("checks").saturating_sub(n("failed")), n("checks"));
        }
        if !passed && !error.is_empty() && error != "stopped" {
            text += &format!(". {error}");
        }
        let th = ui.height(&text, Font::Small, area.w - 58.0);
        let card = Rect::new(area.x, y, area.w, 44.0 + th);
        ui.card(card, rgba(0xFFFFFF, 0.06), rgba(0xFFFFFF, 0.12));
        ui.text(Rect::new(card.x + 12.0, y + 12.0, 200.0, 18.0), head, Font::Strong, color);
        ui.wrapped(Rect::new(card.x + 12.0, y + 32.0, area.w - 58.0, th), &text, Font::Small, TEXT2);
        let x = Rect::new(card.right() - 36.0, y + 8.0, 28.0, 28.0);
        if ui.button(id.with(3), x, Some(Icon::Close), "", Look::Bare, true).clicked {
            self.last = None;
        }
        card.h
    }

    /// One file; returns how tall.
    fn row(&mut self, ui: &mut Ui, id: Id, area: Rect, y: f32, f: &File) -> f32 {
        let rid = id.with(10).with(Id::of(&f.name).0 as usize);
        let h = 50.0;
        let r = Rect::new(area.x - 4.0, y, area.w + 8.0, h);
        let over = ui.input.mouse.is_some_and(|p| r.contains(p));
        let hover = ui.ease(rid, 0, if over { 1.0 } else { 0.0 });
        ui.fill(r, 12.0, ROW_HOVER.faded(hover));
        let recording = record::file().is_some_and(|p| p == f.path);
        // Round and red: recorded; square and blue: written.
        let (radius, color) = if f.frames.is_some() || recording { (5.0, RED) } else { (2.5, ICE) };
        ui.fill(Rect::new(r.x + 10.0, y + 20.0, 10.0, 10.0), radius, color);
        let x = r.x + 32.0;

        if self.delete.as_ref() == Some(&f.path) {
            let (dw, cw) = (ui.button_w(false, "Delete", 30.0), ui.button_w(false, "Keep", 30.0));
            let del = Rect::new(r.right() - 8.0 - dw, y + 10.0, dw, 30.0);
            let keep = Rect::new(del.x - 6.0 - cw, y + 10.0, cw, 30.0);
            ui.text(Rect::new(x, y, keep.x - 8.0 - x, h), "Move to the Recycle Bin?", Font::Body, TEXT);
            if ui.button(rid.with(4), keep, None, "Keep", Look::Plain, true).clicked {
                self.delete = None;
            }
            if ui.button(rid.with(5), del, None, "Delete", Look::Danger, true).clicked {
                self.delete = None;
                recycle(f.path.clone());
            }
            return h;
        }
        if let Some((path, text)) = self.rename.as_mut().filter(|(p, _)| *p == f.path) {
            let field = Rect::new(x - 10.0, y + 9.0, r.right() - 8.0 - x + 10.0, 32.0);
            let resp = ui.edit(rid.with(6), field, text, "", Font::Body, false);
            if resp.done {
                if let Err(e) = rename(path, text) {
                    notify::post(Note { acts: Vec::new(), ..Note::error("It was not renamed", e) });
                }
            }
            if resp.done || resp.cancelled || (ui.input.pressed && !over) {
                self.rename = None;
                self.looked = -10.0;
                ui.st.blur();
            }
            return h;
        }

        let bx = r.right() - 8.0 - 3.0 * 32.0 - 2.0 * 2.0;
        let place = |i: usize| Rect::new(bx + i as f32 * 34.0, y + 9.0, 32.0, 32.0);
        let tw = bx - 8.0 - x;
        let stem = f.name.strip_suffix(".rhai").unwrap_or(&f.name);
        ui.text(Rect::new(x, y + 7.0, tw, 18.0), stem, Font::Strong, TEXT);
        if recording {
            ui.text(Rect::new(x, y + 26.0, tw, 16.0), "Recording now", Font::Small, TEXT2);
            return h;
        }
        let meta = match f.frames {
            Some(n) => format!("{n} frames, {}", ago(f.modified)),
            None => format!("Script, {}", ago(f.modified)),
        };
        ui.text(Rect::new(x, y + 26.0, tw, 16.0), &meta, Font::Small, TEXT2);
        let resp = ui.button(rid.with(1), place(0), Some(Icon::Play), "", Look::On, !script::running());
        ui.tip(resp, place(0), "Replay it on the app");
        if resp.clicked {
            self.replay(&f.path);
        }
        let resp = ui.button(rid.with(2), place(1), Some(Icon::Rename), "", Look::Bare, true);
        ui.tip(resp, place(1), "Rename");
        if resp.clicked {
            ui.focus_edit(rid.with(6), stem);
            self.rename = Some((f.path.clone(), stem.to_string()));
        }
        let resp = ui.button(rid.with(3), place(2), Some(Icon::Trash), "", Look::Bare, true);
        ui.tip(resp, place(2), "Move to the Recycle Bin");
        if resp.clicked {
            self.delete = Some(f.path.clone());
        }
        h
    }

    /// See a run end.
    fn follow(&mut self, time: f64) {
        match &mut self.run {
            Some((_, since)) if *since < 0.0 => *since = time,
            Some(_) if !script::running() => {
                if let Some((name, _)) = self.run.take() {
                    self.last = Some((name, script::status()["report"].clone()));
                }
            }
            _ => {}
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A folder's last two names ("Documents\XRMimic").
fn tail(p: &Path) -> String {
    let parts: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    parts[parts.len().saturating_sub(2)..].join("\\")
}

/// Give a recording another name, in the same folder.
fn rename(path: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    let name = name.strip_suffix(".rhai").unwrap_or(name);
    if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("a file name cannot be empty or have \\ / : * ? \" < > | in it".into());
    }
    let to = path.with_file_name(format!("{name}.rhai"));
    if to == path {
        return Ok(());
    }
    if to.exists() {
        return Err(format!("{name}.rhai is there already"));
    }
    std::fs::rename(path, to).map_err(|e| e.to_string())
}

/// How many frames a recording's first line says it has.
fn frames(path: &Path) -> Option<u64> {
    use std::io::{BufRead, BufReader};
    let mut line = String::new();
    BufReader::new(std::fs::File::open(path).ok()?).read_line(&mut line).ok()?;
    frames_in(&line)
}

fn frames_in(line: &str) -> Option<u64> {
    line.strip_prefix("// XRMimic recording: ")?.split(' ').next()?.parse().ok()
}

fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    let many = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => many(s / 3600, "hour"),
        _ => many(s / 86400, "day"),
    }
}

/// Move a file to the Recycle Bin.
fn recycle(path: PathBuf) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::*;
    // Not on the window's thread: Windows may take its time.
    std::thread::spawn(move || {
        // A list of one: two zeros end it.
        let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0) as u16,
            ..Default::default()
        };
        let r = unsafe { SHFileOperationW(&mut op) };
        if r != 0 {
            notify::post(Note::error("It was not deleted", format!("{}: error {r}", path.display())));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_recording_says_how_long_it_is() {
        assert_eq!(frames_in("// XRMimic recording: 630 frames of \"app\".\n"), Some(630));
        assert_eq!(frames_in("// my test\n"), None);
    }

    #[test]
    fn times_are_said_in_words() {
        let t = |s| ago(SystemTime::now() - Duration::from_secs(s));
        assert_eq!(t(5), "just now");
        assert_eq!(t(130), "2 min ago");
        assert_eq!(t(3700), "1 hour ago");
        assert_eq!(t(3 * 86400), "3 days ago");
        assert_eq!(tail(Path::new(r"C:\Users\x\Documents\XRMimic")), r"Documents\XRMimic");
    }

    #[test]
    fn a_new_name_is_a_name() {
        let p = Path::new(r"C:\nowhere\a.rhai");
        assert!(rename(p, "").is_err());
        assert!(rename(p, r"..\b").is_err());
        assert!(rename(p, "a.rhai").is_ok(), "the name it has");
    }
}
