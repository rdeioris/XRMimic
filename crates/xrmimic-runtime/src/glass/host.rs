//! The window the interface lives in, as the window's thread tells it, on
//! every platform. The headset window is compushady's (winit, crate::winloop);
//! each frame it tells the interface what it needs: the window's state
//! (`tell`), its input (`feed`), and the clipboard's text when the interface
//! asked for it (`Glass::wants_paste`, then `paste_text`). What the interface
//! asks of the window waits for it the same way: text to copy (`take_copy`),
//! and the headset and session buttons (`take_asks`).

use super::*;
use std::cell::{Cell, RefCell};

pub type Result<T> = std::result::Result<T, String>;

/// The window as the interface needs to know it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// The client area, in pixels.
    pub size: (u32, u32),
    /// Pixels in a logical one.
    pub scale: f32,
    pub maximized: bool,
    pub minimized: bool,
}

impl Default for Shown {
    fn default() -> Shown {
        Shown { size: (1, 1), scale: 1.0, maximized: false, minimized: false }
    }
}

/// What the interface asked of the window since it last looked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asks {
    /// Take the headset off or put it back on.
    pub presence: bool,
    /// The keys drive the other hand.
    pub switch_hand: bool,
    /// End the session (the window then hides; the runtime closes it).
    pub end_session: bool,
}

/// The window's input, gathered for the interface's next frame.
#[derive(Default)]
pub struct Events {
    pub input: xrmimic_ui::ui::Input,
    app: xrmimic_ui::app::Events,
}

impl Events {
    /// One of the window's frames of input, added to what waits.
    fn add(&mut self, w: &compushady::utils::window::Input, scale: f32) {
        let i = self.app.frame(w, scale);
        let o = &mut self.input;
        o.mouse = i.mouse;
        o.down = i.down;
        o.pressed |= i.pressed;
        o.released |= i.released;
        o.double |= i.double;
        o.right |= i.right;
        o.wheel += i.wheel;
        o.keys.extend(i.keys);
        o.typed.push_str(&i.typed);
    }

    /// What waits, for the interface's frame; the next one starts.
    pub(super) fn take(&mut self) -> xrmimic_ui::ui::Input {
        let i = self.input.clone();
        self.input.next();
        i
    }
}

thread_local! {
    static SHOWN: Cell<Shown> = Cell::new(Shown::default());
    static ASKS: Cell<Asks> = Cell::new(Asks::default());
    static COPY: RefCell<Option<String>> = const { RefCell::new(None) };
    static PASTE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The window thread: the window as it is now (before the interface's frame).
pub fn tell(shown: Shown) {
    SHOWN.with(|s| s.set(shown));
    host(|h| {
        if !h.fixed_scale {
            h.scale = shown.scale;
        }
    });
}

/// The window thread: this frame's input (the window's own `Input`).
pub fn feed(input: &compushady::utils::window::Input) {
    host(|h| {
        let scale = h.scale;
        h.events.add(input, scale);
    });
}

/// The window thread: the clipboard's text, asked for by `Glass::wants_paste`.
pub fn paste_text(text: Option<String>) {
    PASTE.with(|p| *p.borrow_mut() = text);
}

/// The window thread: text the interface copied, for the clipboard.
pub fn take_copy() -> Option<String> {
    COPY.with(|c| c.borrow_mut().take())
}

/// The window thread: what the interface asked of it.
pub fn take_asks() -> Asks {
    ASKS.with(|a| a.replace(Asks::default()))
}

/// The pointer the interface wants over it.
pub fn cursor() -> xrmimic_ui::ui::Cursor {
    host(|h| h.cursor).unwrap_or_default()
}

/// The mouse is over the interface (or a sheet is up): it is not the scene's.
pub fn over(at: (f32, f32)) -> bool {
    host(|h| h.modal || h.rects.iter().any(|r| r.contains((at.0 / h.scale, at.1 / h.scale)))).unwrap_or(false)
}

/// The interface has the keys (a text field, a sheet, F6).
pub fn has_keys() -> bool {
    host(|h| h.typing || h.modal || h.keyboard).unwrap_or(false)
}

/// The window was asked to close: true when the interface asks first.
pub fn closing() -> bool {
    host(|h| {
        h.close |= h.ask_close;
        h.ask_close
    })
    .unwrap_or(false)
}

/// F1: the shortcuts sheet.
pub fn help() {
    host(|h| h.help = true);
}

impl Glass {
    /// The window's size to open with, in logical pixels: the one it had, or
    /// the default.
    pub fn wanted_size(&self) -> (f32, f32) {
        let (w, h) = self.model.set.size.filter(|_| !posed()).unwrap_or((1440.0, 868.0));
        (w.max(SMALLEST.0), h.max(SMALLEST.1))
    }

    /// The smallest the window gets, in logical pixels.
    pub fn smallest() -> (f32, f32) {
        SMALLEST
    }
}

/// Pixels in a logical one, as the window last said.
pub fn scale() -> f32 {
    SHOWN.with(|s| s.get().scale).max(0.5)
}

/// No animations: Windows' "Animation effects" off.
#[cfg(windows)]
pub fn still() -> bool {
    xrmimic_ui::win::still()
}

/// No translucency: Windows' "Transparency effects" off.
#[cfg(windows)]
pub fn opaque() -> bool {
    xrmimic_ui::win::opaque()
}

/// No animations: XRMIMIC_STILL=1 (desktops have no common setting for it).
#[cfg(not(windows))]
pub fn still() -> bool {
    std::env::var_os("XRMIMIC_STILL").is_some_and(|v| v != "0")
}

/// No translucency: XRMIMIC_OPAQUE=1.
#[cfg(not(windows))]
pub fn opaque() -> bool {
    std::env::var_os("XRMIMIC_OPAQUE").is_some_and(|v| v != "0")
}

pub fn paste() -> Option<String> {
    PASTE.with(|p| p.borrow_mut().take())
}

pub fn copy(text: &str) {
    COPY.with(|c| *c.borrow_mut() = Some(text.to_string()));
}

pub fn client_size() -> (i32, i32) {
    let s = SHOWN.with(|s| s.get());
    (s.size.0 as i32, s.size.1 as i32)
}

pub fn zoomed() -> bool {
    SHOWN.with(|s| s.get().maximized)
}

pub fn iconic() -> bool {
    SHOWN.with(|s| s.get().minimized)
}

fn ask(f: impl FnOnce(&mut Asks)) {
    ASKS.with(|a| {
        let mut v = a.get();
        f(&mut v);
        a.set(v);
    });
}

pub fn toggle_presence() {
    ask(|a| a.presence = true);
}

pub fn switch_hand() {
    ask(|a| a.switch_hand = true);
}

pub fn end_session() {
    ask(|a| a.end_session = true);
}

/// Open a file or folder as Explorer would.
#[cfg(windows)]
pub fn open(what: std::path::PathBuf, show: bool) {
    use windows::core::{w, HSTRING};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // Not on the window's thread: Windows may take its time.
    std::thread::spawn(move || unsafe {
        let path = HSTRING::from(what.as_os_str());
        if show {
            let args = HSTRING::from(format!("/select,\"{}\"", what.display()));
            ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, None, SW_SHOWNORMAL);
        } else {
            ShellExecuteW(None, w!("open"), &path, None, None, SW_SHOWNORMAL);
        }
    });
}

/// Move a file to the Recycle Bin.
#[cfg(windows)]
pub fn recycle(path: std::path::PathBuf) {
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

/// Open a file, or show it in its folder, with the desktop's own programs.
#[cfg(not(windows))]
pub fn open(what: std::path::PathBuf, show: bool) {
    let target = if show { what.parent().map(|p| p.to_path_buf()).unwrap_or(what) } else { what };
    std::thread::spawn(move || {
        if let Err(e) = std::process::Command::new("xdg-open").arg(&target).status() {
            xlog!("xdg-open {}: {e}", target.display());
        }
    });
}

/// Move a file to the desktop's trash.
#[cfg(not(windows))]
pub fn recycle(path: std::path::PathBuf) {
    std::thread::spawn(move || {
        let done = std::process::Command::new("gio").arg("trash").arg(&path).status();
        match done {
            Ok(s) if s.success() => {}
            Ok(s) => notify::post(Note::error("It was not deleted", format!("{}: gio trash: {s}", path.display()))),
            Err(e) => notify::post(Note::error("It was not deleted", format!("{}: {e}", path.display()))),
        }
    });
}
