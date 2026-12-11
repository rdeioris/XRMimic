//! The selector's window: the runtimes as cards, one button that makes the
//! picked one the system's, and what to do next. Drawn with the interface kit
//! (crate xrmimic-ui), as the headset window is.

use crate::select::{self, code, Item};
#[cfg(windows)]
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::core::w;
#[cfg(windows)]
use windows::Win32::Foundation::*;
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::*;
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::UI::HiDpi::*;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::*;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::*;
use xrmimic_runtime::runtimes::{self, Root};
use xrmimic_runtime::shortcuts;
use xrmimic_ui::draw::rgba;
use xrmimic_ui::theme::*;
#[cfg(windows)]
use xrmimic_ui::ui::Cursor;
use xrmimic_ui::ui::{Look, Mods};
#[cfg(windows)]
use xrmimic_ui::win::{self, Events};
use xrmimic_ui::{Align, Color, Font, Icon, Id, Key, Rect, Shape, State, Ui};

/// The window, in logical pixels.
const SIZE: (f32, f32) = (760.0, 568.0);
const EDGE: f32 = 28.0;
const CARD_H: f32 = 72.0;
const STRIDE: f32 = CARD_H + 10.0;

/// Layers: the ground, the page, the sheet over it, tips.
const GROUND: usize = 0;
const PAGE: usize = 1;
const SHEETS: usize = 2;
const TIPS: usize = 3;

/// A runtime's card: thin glass.
const CARD_GLASS: Glass = Glass {
    blur: 30.0,
    saturation: 1.6,
    tint: rgba(0x0E1520, 0.50),
    top: rgba(0x7BC0FF, 0.15),
    bottom: rgba(0x7BC0FF, 0.03),
    shadow: (24.0, 8.0, 0.30),
};

/// A switch, or something started, has finished (in DONE).
#[cfg(windows)]
const WM_FINISHED: u32 = WM_APP + 1;

enum Finished {
    Switch { name: String, manifest: String, result: std::result::Result<select::Outcome, (i32, String)> },
    /// What was started did not.
    Start(String),
}

static DONE: Mutex<Vec<Finished>> = Mutex::new(Vec::new());

#[cfg(windows)]
/// What the window procedure leaves for the loop.
struct Host {
    events: Events,
    scale: f32,
    /// XRMIMIC_TEST_SCALE: the same on any screen.
    fixed: bool,
    cursor: Cursor,
    /// Read the runtimes again.
    refresh: bool,
    shortcuts: bool,
    resized: bool,
}

#[cfg(windows)]
thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

#[cfg(windows)]
fn host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.borrow_mut().as_mut().map(f))
}

/// Open the window; with `snapshot`, save a picture of it there (a row picked)
/// and exit.
pub fn run(snapshot: Option<(PathBuf, Option<usize>)>) -> i32 {
    #[cfg(windows)]
    let r = unsafe { open(snapshot) };
    #[cfg(not(windows))]
    let r = linux::open(snapshot);
    match r {
        Ok(code) => code,
        Err(e) => {
            eprintln!("xrmimic-select: {e}");
            1
        }
    }
}

#[cfg(windows)]
unsafe fn open(snapshot: Option<(PathBuf, Option<usize>)>) -> std::result::Result<i32, String> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let hinst: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: xrmimic_runtime::icon::load(32).unwrap_or_default(),
        hIconSm: xrmimic_runtime::icon::load(16).unwrap_or_default(),
        lpszClassName: w!("xrmimic-select"),
        ..Default::default()
    };
    RegisterClassExW(&class);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    // A snapshot is taken off-screen, never in the user's way.
    let (x, y) = if snapshot.is_some() { (-4000, -4000) } else { (CW_USEDEFAULT, CW_USEDEFAULT) };
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("xrmimic-select"),
        w!("XRMimic"),
        style,
        x,
        y,
        100,
        100,
        None,
        None,
        Some(hinst),
        None,
    )
    .map_err(|e| e.to_string())?;
    let fixed: Option<f32> = std::env::var("XRMIMIC_TEST_SCALE").ok().and_then(|v| v.parse().ok());
    let scale = fixed.unwrap_or_else(|| (GetDpiForWindow(hwnd) as f32 / 96.0).max(0.5));
    HOST.with(|h| {
        *h.borrow_mut() = Some(Host {
            events: Events::default(),
            scale,
            fixed: fixed.is_some(),
            cursor: Cursor::Arrow,
            refresh: false,
            shortcuts: false,
            resized: false,
        })
    });
    let mut r = RECT { left: 0, top: 0, right: (SIZE.0 * scale) as i32, bottom: (SIZE.1 * scale) as i32 };
    let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), GetDpiForWindow(hwnd));
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    win::dark_title(hwnd);

    let mut screen = Screen::new(hwnd).map_err(|e| format!("no GPU: {e}"))?;
    let mut home = Home::new(hwnd.0 as isize, snapshot.as_ref().and_then(|s| s.1));
    if let Some((out, _)) = snapshot {
        home.st.still = true;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let r = save_snapshot(hwnd, &out, || {
            drain();
            screen.frame(&mut home);
        });
        drop(screen);
        let _ = DestroyWindow(hwnd);
        return r.map(|()| {
            println!("{}", out.display());
            0
        });
    }

    screen.frame(&mut home);
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    // Drawn while something happens, and a little after for what moves.
    let mut until = Instant::now() + Duration::from_secs(2);
    loop {
        match drain() {
            None => break,
            Some(0) => {}
            Some(_) => until = Instant::now() + Duration::from_millis(1500),
        }
        if Instant::now() > until || IsIconic(hwnd).as_bool() {
            let _ = MsgWaitForMultipleObjectsEx(None, 1000, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            continue;
        }
        screen.frame(&mut home);
    }
    Ok(0)
}

#[cfg(windows)]
/// Dispatch the messages waiting: how many; None: the window is gone.
unsafe fn drain() -> Option<usize> {
    let mut msg = MSG::default();
    let mut n = 0;
    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
        if msg.message == WM_QUIT {
            return None;
        }
        n += 1;
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Some(n)
}

#[cfg(windows)]
/// The window's GPU: compushady, D3D12 (or Vulkan where D3D12 is missing).
struct Screen {
    hwnd: HWND,
    gpu: xrmimic_ui::gpu::Screen,
    started: Instant,
}

#[cfg(windows)]
impl Screen {
    unsafe fn new(hwnd: HWND) -> std::result::Result<Screen, String> {
        use compushady::{BackendKind, Device};
        let device = Device::best(BackendKind::D3D12).or_else(|_| Device::best(BackendKind::Vulkan)).map_err(|e| e.to_string())?;
        let gpu = xrmimic_ui::gpu::Screen::hwnd(&device, hwnd.0 as isize).map_err(|e| e.to_string())?;
        Ok(Screen { hwnd, gpu, started: Instant::now() })
    }

    unsafe fn frame(&mut self, home: &mut Home) {
        let Some((input, scale, refresh, shortcuts)) = host(|h| {
            let i = h.events.input.clone();
            h.events.input.next();
            let t = std::mem::take;
            h.resized = false;
            (i, h.scale, t(&mut h.refresh), t(&mut h.shortcuts))
        }) else {
            return;
        };
        if refresh && home.busy.is_none() {
            home.refresh();
        }
        home.shortcuts ^= shortcuts;
        let mut r = RECT::default();
        let _ = GetClientRect(self.hwnd, &mut r);
        let px = (r.right.max(1) as u32, r.bottom.max(1) as u32);
        let size = (px.0 as f32 / scale, px.1 as f32 / scale);
        // Tab walks the controls.
        if input.keys.iter().any(|(k, _)| *k == Key::Tab) {
            home.st.keyboard = true;
        }
        let mut st = std::mem::take(&mut home.st);
        let time = self.started.elapsed().as_secs_f64();
        let mut ui = Ui::new(&mut st, input, &mut self.gpu.renderer.text, size, TIPS + 1, time);
        home.build(&mut ui);
        let frame = ui.finish(TIPS);
        home.st = st;
        host(|h| h.cursor = frame.cursor);
        if self.gpu.frame(px, scale, &frame.layers, |i| i > GROUND).is_err() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

// --------------------------------------------------------------- the page

#[derive(Clone, PartialEq)]
enum Page {
    Choose,
    /// The runtime is the system's: just now, or it already was.
    Done { name: String, ours: bool, now: bool },
}

/// Why a switch did not work, in words, and what the machine said.
struct Failure {
    title: String,
    text: String,
    detail: String,
}

struct Home {
    hwnd: isize,
    st: State,
    items: Vec<Item>,
    /// Which of them are XRMimic.
    mine: Vec<bool>,
    /// The manifest picked.
    pick: Option<String>,
    /// (name, manifest) of the runtime before, when it is not the active one.
    previous: Option<(String, String)>,
    page: Page,
    /// The runtime a switch to waits for Windows.
    busy: Option<String>,
    failure: Option<Failure>,
    details: bool,
    shortcuts: bool,
    /// What could not be started from the last page.
    trouble: Option<String>,
    /// What happens before a switch, if something does.
    asks: Option<String>,
    demo: Option<PathBuf>,
    /// xrmimic-chrome.ps1.
    script: Option<PathBuf>,
}

fn ours(item: &Item) -> bool {
    let json = std::fs::read_to_string(&item.entry.manifest).ok();
    runtimes::is_xrmimic(&item.entry.manifest, json.as_deref())
}

impl Home {
    fn new(hwnd: isize, row: Option<usize>) -> Home {
        let mut home = Home {
            hwnd,
            st: State::default(),
            items: Vec::new(),
            mine: Vec::new(),
            pick: None,
            previous: None,
            page: Page::Choose,
            busy: None,
            failure: None,
            details: false,
            shortcuts: false,
            trouble: None,
            asks: match Root::from_env() {
                Root::Machine if select::elevated() => None,
                Root::Machine if cfg!(not(windows)) => None,
                Root::Machine => Some("Windows will ask for permission.".into()),
                test => Some(format!("[{}]", test.describe())),
            },
            #[cfg(windows)]
            demo: beside(&["xrmimic-demo.exe", r"examples\scene.exe"]),
            #[cfg(windows)]
            script: beside(&["xrmimic-chrome.ps1", r"..\..\xrmimic-chrome.ps1"]),
            #[cfg(not(windows))]
            demo: beside(&["xrmimic-demo", "examples/scene"]),
            #[cfg(not(windows))]
            script: beside(&["xrmimic-chrome.sh", "../../xrmimic-chrome.sh"]),
        };
        home.st.still = still();
        home.st.opaque = opaque();
        home.refresh();
        // XRMimic, which is what this is for.
        let usable = |i: &&Item| i.problem.is_none();
        let first = home.items.iter().zip(&home.mine).find(|(i, mine)| **mine && usable(i)).map(|m| m.0);
        let first = first.or_else(|| home.items.iter().find(|i| i.entry.active));
        let first = row.and_then(|r| home.items.get(r)).or(first).or(home.items.iter().find(usable));
        home.pick = first.map(|i| i.entry.manifest.clone());
        // Tests only: a state to photograph.
        match std::env::var("XRMIMIC_TEST_SHOW").as_deref() {
            Ok("busy") => home.busy = Some("XRMimic".into()),
            Ok("done") => home.page = Page::Done { name: "XRMimic".into(), ours: true, now: true },
            Ok("shortcuts") => home.shortcuts = true,
            Ok("error") => {
                home.failure = Some(failure("XRMimic", code::NOT_ELEVATED, "cancelled: Windows did not get administrator approval"));
                home.details = true;
            }
            _ => {}
        }
        home
    }

    /// Read the runtimes again.
    fn refresh(&mut self) {
        self.items = select::items();
        self.mine = self.items.iter().map(ours).collect();
        let active = self.items.iter().find(|i| i.entry.active).map(|i| i.entry.manifest.clone());
        self.previous = runtimes::previous_runtime(&Root::from_env())
            .filter(|p| !active.as_deref().is_some_and(|a| runtimes::same_path(a, p)))
            .map(|p| (self.name_of(&p), p));
    }

    fn name_of(&self, manifest: &str) -> String {
        match self.items.iter().find(|i| runtimes::same_path(&i.entry.manifest, manifest)) {
            Some(i) => i.entry.name.clone(),
            None => {
                let stem = std::path::Path::new(manifest).file_stem();
                stem.map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| manifest.to_string())
            }
        }
    }

    fn picked(&self) -> Option<usize> {
        let p = self.pick.as_deref()?;
        self.items.iter().position(|i| runtimes::same_path(&i.entry.manifest, p))
    }

    /// Make a runtime the system's, on a thread of its own (the elevated run
    /// waits for the user's answer).
    fn switch_to(&mut self, name: String, manifest: String) {
        if self.busy.is_some() {
            return;
        }
        self.failure = None;
        self.details = false;
        self.busy = Some(name.clone());
        let hwnd = self.hwnd;
        std::thread::spawn(move || {
            let result = select::set(&manifest);
            finish(hwnd, Finished::Switch { name, manifest, result });
        });
    }

    fn finished(&mut self, ui: &mut Ui) {
        for f in std::mem::take(&mut *DONE.lock().unwrap()) {
            match f {
                Finished::Switch { name, manifest, result } => {
                    self.busy = None;
                    self.refresh();
                    self.pick = Some(manifest);
                    match result {
                        Ok(_) => {
                            let ours = self.picked().is_some_and(|i| self.mine[i]);
                            self.trouble = None;
                            self.page = Page::Done { name, ours, now: true };
                        }
                        Err((c, e)) => {
                            self.failure = Some(failure(&name, c, &e));
                            self.page = Page::Choose;
                        }
                    }
                    ui.st.blur();
                }
                Finished::Start(e) => self.trouble = Some(e),
            }
        }
    }

    fn build(&mut self, ui: &mut Ui) {
        self.finished(ui);
        ui.layer(GROUND);
        planet(ui);
        ui.layer(PAGE);
        match self.page.clone() {
            Page::Choose => self.choose(ui),
            Page::Done { name, ours, now } => self.done(ui, &name, ours, now),
        }
        if self.shortcuts {
            ui.layer(SHEETS);
            let esc = ui.input.keys.iter().any(|(k, _)| *k == Key::Escape);
            if ui.shortcuts(Id::of("shortcuts"), &shortcuts::KEYS) || esc {
                self.shortcuts = false;
            }
        }
    }

    // --------------------------------------------------- pick a runtime

    fn choose(&mut self, ui: &mut Ui) {
        let (w, h) = ui.size;
        let iw = w - EDGE * 2.0;
        let come = ui.arrive(Id::of("choose"), 0.0, 1.0);
        ui.enter(come, 0.0, (1.0 - come) * 8.0);
        ui.text(Rect::new(EDGE, 24.0, iw, 38.0), "Choose the OpenXR runtime", Font::Hero, TEXT);
        let active = match self.items.iter().find(|i| i.entry.active) {
            Some(i) => format!("{} is active now.", i.entry.name),
            None => "None is active now.".to_string(),
        };
        let sub = format!("Every OpenXR app on this PC runs on the active one. {active}");
        ui.text(Rect::new(EDGE, 64.0, iw, 20.0), &sub, Font::Body, TEXT2);

        let foot = h - EDGE - 44.0;
        let room = self.failed(ui, foot - 14.0);
        let list = Rect::new(0.0, 104.0, w, foot - 16.0 - 104.0 - room);
        let mut go = self.keys(ui);
        go |= self.cards(ui, list);
        self.foot(ui, foot, go);
    }

    /// Up and down pick; Enter goes.
    fn keys(&mut self, ui: &mut Ui) -> bool {
        if self.shortcuts || self.busy.is_some() {
            return false;
        }
        let mut go = false;
        for (k, m) in ui.input.keys.clone() {
            let usable: Vec<usize> = (0..self.items.len()).filter(|i| self.items[*i].problem.is_none()).collect();
            let at = self.picked().and_then(|p| usable.iter().position(|i| *i == p));
            let to = match (k, at) {
                (Key::Down, Some(i)) => usable.get(i + 1),
                (Key::Up, Some(i)) => i.checked_sub(1).and_then(|i| usable.get(i)),
                (Key::Down | Key::Up, None) => usable.first(),
                (Key::Enter, _) if !ui.st.keyboard && m == Mods::default() => {
                    go = true;
                    None
                }
                _ => None,
            };
            if let Some(i) = to {
                self.pick = Some(self.items[*i].entry.manifest.clone());
            }
        }
        go
    }

    /// The runtimes; true: one was double clicked.
    fn cards(&mut self, ui: &mut Ui, list: Rect) -> bool {
        let id = Id::of("runtimes");
        let mut go = false;
        let top = ui.scroll(id, list);
        let mut y = list.y + 4.0 - top;
        let iw = list.w - EDGE * 2.0;
        if self.items.is_empty() {
            let r = Rect::new(EDGE, y, iw, 20.0);
            ui.text(r, "No OpenXR runtime was found on this PC.", Font::Body, TEXT2);
            y += 30.0;
        }
        let picked = self.picked();
        for i in 0..self.items.len() {
            let item = self.items[i].clone();
            let (r, rid) = (Rect::new(EDGE, y, iw, CARD_H), id.with(i));
            let usable = item.problem.is_none();
            let on = picked == Some(i) && usable;
            ui.glass(r, R_CARD + 2.0, CARD_GLASS, true);
            let free = usable && self.busy.is_none();
            let resp = if free { ui.hit(rid, r) } else { Default::default() };
            let hover = ui.ease(rid, 0, if resp.hover && !on { 1.0 } else { 0.0 });
            let lit = ui.ease(rid, 1, if on { 1.0 } else { 0.0 });
            outline(ui, r, ROW_HOVER.faded(hover).mix(ON.faded(0.6), lit), BLUE.faded(lit), 1.5);
            if resp.hover && ui.input.pressed {
                self.pick = Some(item.entry.manifest.clone());
                go |= ui.input.double;
            } else if resp.clicked {
                self.pick = Some(item.entry.manifest.clone());
            }
            // The radio's ring and dot.
            let ring = Rect::new(r.x + 18.0, r.y + (CARD_H - 20.0) * 0.5, 20.0, 20.0);
            let dim = if usable { 1.0 } else { 0.5 };
            ui.line(ring, 10.0, rgba(0xFFFFFF, 0.42).mix(ICE, lit).faded(dim), 2.0);
            if lit > 0.01 {
                let d = 10.0 * lit;
                ui.fill(ring.middle(d, d), d * 0.5, ICE);
            }
            let mut right = r.right() - 16.0;
            if item.entry.active {
                let bw = ui.width("Active", Font::SmallStrong) + 22.0;
                let b = Rect::new(right - bw, r.y + (CARD_H - 26.0) * 0.5, bw, 26.0);
                ui.fill(b, 13.0, rgba(0x05070B, 0.50));
                ui.text_in(b, "Active", Font::SmallStrong, ICE, Align::Center);
                right = b.x - 12.0;
            }
            let x = ring.right() + 14.0;
            let tw = right - x;
            ui.text(Rect::new(x, r.y + 15.0, tw, 22.0), &item.entry.name, Font::Large, TEXT.faded(if usable { 1.0 } else { 0.7 }));
            let below = Rect::new(x, r.y + 38.0, tw, 18.0);
            match &item.problem {
                Some(p) => {
                    let text = format!("Cannot be used: {p}");
                    ui.text(below, &text, Font::Small, AMBER);
                    let resp = ui.hit(rid.with(1), r);
                    let full = format!("{text}\n{}", item.entry.manifest);
                    ui.tip(resp, r, &full);
                }
                None => {
                    let path = ui.path_end(&item.entry.manifest, Font::Mono, tw);
                    ui.text(below, &path, Font::Mono, TEXT2);
                }
            }
            y += STRIDE;
        }
        ui.scroll_end(id, list, y);
        go
    }

    /// What went wrong, if it did, above `bottom`: how much room it took.
    fn failed(&mut self, ui: &mut Ui, bottom: f32) -> f32 {
        let Some(f) = &self.failure else { return 0.0 };
        let id = Id::of("failure");
        let w = ui.size.0 - EDGE * 2.0;
        let tw = w - 32.0;
        let th = ui.height(&f.text, Font::Body, tw);
        let dh = if self.details { ui.height(&f.detail, Font::Mono, tw).min(64.0) + 8.0 } else { 0.0 };
        let h = 14.0 + 18.0 + 4.0 + th + 8.0 + 16.0 + dh + 14.0;
        let r = Rect::new(EDGE, bottom - h, w, h);
        ui.card(r, AMBER.alpha(0.10), AMBER.alpha(0.35));
        let x = r.x + 16.0;
        let mut y = r.y + 14.0;
        ui.text(Rect::new(x, y, tw, 18.0), &f.title, Font::Strong, TEXT);
        y += 22.0;
        ui.wrapped(Rect::new(x, y, tw, th), &f.text, Font::Body, TEXT);
        y += th + 8.0;
        let label = if self.details { "Hide details" } else { "Details" };
        let link = Rect::new(x, y, ui.width(label, Font::Small) + 1.0, 16.0);
        let resp = ui.hit(id, link);
        let color = if resp.hover { TEXT } else { TEXT2 };
        ui.text(link, label, Font::Small, color);
        ui.fill(Rect::new(x, link.bottom(), link.w, 1.0), 0.0, color.faded(0.6));
        if self.details {
            ui.wrapped(Rect::new(x, link.bottom() + 8.0, tw, dh), &f.detail, Font::Mono, TEXT2);
        }
        if resp.clicked {
            self.details ^= true;
        }
        h + 12.0
    }

    /// The button that does it, and the way back.
    fn foot(&mut self, ui: &mut Ui, y: f32, go: bool) {
        let w = ui.size.0;
        let picked = self.picked().filter(|i| self.items[*i].problem.is_none());
        let pick = picked.map(|i| self.items[i].entry.clone());
        let (label, enabled) = match (&self.busy, &pick) {
            (Some(_), _) => ("Waiting for Windows\u{2026}".to_string(), false),
            (None, Some(e)) if e.active && self.mine[picked.unwrap()] => ("What next".to_string(), true),
            (None, Some(e)) if e.active => ("Already active".to_string(), false),
            (None, Some(e)) => (format!("Use {}", e.name), true),
            (None, None) => ("Use".to_string(), false),
        };
        let bw = (ui.width(&label, Font::Strong) + 48.0).max(190.0);
        let r = Rect::new(w - EDGE - bw, y, bw, 44.0);
        let look = if enabled { Look::Primary } else { Look::Strong };
        let pressed = ui.button(Id::of("use"), r, None, &label, look, enabled).clicked || (go && enabled);
        let change = enabled && pick.as_ref().is_some_and(|e| !e.active);
        let hint = match (&self.busy, &self.asks) {
            (Some(name), Some(_)) => format!("Answer Windows to switch to {name}."),
            (None, Some(asks)) if change => asks.clone(),
            _ => String::new(),
        };
        let mut left = EDGE;
        if let Some((name, manifest)) = self.previous.clone().filter(|_| self.busy.is_none()) {
            // Not when that is what the other button does.
            if !pick.as_ref().is_some_and(|e| runtimes::same_path(&e.manifest, &manifest)) && self.restore(ui, y, &name, &mut left) {
                self.switch_to(name, manifest);
                return;
            }
        }
        ui.text_in(Rect::new(left, y, r.x - 14.0 - left, 44.0), &hint, Font::Small, TEXT2, Align::Right);
        if let (true, Some(e)) = (pressed, pick) {
            if e.active {
                self.page = Page::Done { name: e.name, ours: true, now: false };
                ui.st.blur();
            } else {
                self.switch_to(e.name, e.manifest);
            }
        }
    }

    fn restore(&self, ui: &mut Ui, y: f32, name: &str, left: &mut f32) -> bool {
        let label = format!("Restore {name}");
        let r = Rect::new(*left, y, ui.width(&label, Font::Body) + 40.0, 44.0);
        let resp = ui.button(Id::of("restore"), r, None, &label, Look::Plain, true);
        ui.tip(resp, r, "The runtime that was active before this one");
        *left = r.right() + 10.0;
        resp.clicked
    }

    // ------------------------------------------------------- what next

    fn done(&mut self, ui: &mut Ui, name: &str, ours: bool, now: bool) {
        let (w, h) = ui.size;
        let come = ui.arrive(Id::of("done"), 0.0, 1.0);
        ui.enter(come, 0.0, (1.0 - come) * 8.0);
        let mark = Rect::new(EDGE, 28.0, 52.0, 52.0);
        ui.shape(Shape { fill: [BLUE, ICE], diagonal: true, ..Shape::fill(mark, 26.0, CLEAR) });
        ui.icon(Icon::Check, mark.middle(26.0, 26.0), SPACE);
        let x = mark.right() + 16.0;
        let title = format!("{name} is {}the OpenXR runtime", if now { "now " } else { "" });
        ui.text(Rect::new(x, 24.0, w - EDGE - x, 38.0), &title, Font::Hero, TEXT);
        let mut sub = "Every OpenXR app you start from now on runs on it.".to_string();
        if ours {
            sub.push_str(" Chrome can load it too.");
        }
        ui.text(Rect::new(x, 64.0, w - EDGE - x, 20.0), &sub, Font::Body, TEXT2);
        if ours {
            self.next(ui, 112.0);
        }

        let y = h - EDGE - 44.0;
        let bw = 120.0;
        let enter = !ui.st.keyboard && !self.shortcuts && ui.input.keys.contains(&(Key::Enter, Mods::default()));
        let r = Rect::new(w - EDGE - bw, y, bw, 44.0);
        if ui.button(Id::of("close"), r, None, "Done", Look::Strong, self.busy.is_none()).clicked || enter {
            close(self.hwnd);
        }
        if let Some(name) = &self.busy {
            let hint = format!("Answer Windows to switch to {name}.");
            ui.text_in(Rect::new(EDGE, y, r.x - 14.0 - EDGE, 44.0), &hint, Font::Small, TEXT2, Align::Right);
            return;
        }
        let mut left = EDGE;
        if let Some((name, manifest)) = self.previous.clone() {
            if self.restore(ui, y, &name, &mut left) {
                self.switch_to(name, manifest);
                return;
            }
        }
        let all = Rect::new(left, y, ui.width("All runtimes", Font::Body) + 40.0, 44.0);
        let esc = !self.shortcuts && ui.input.keys.iter().any(|(k, _)| *k == Key::Escape);
        if ui.button(Id::of("all"), all, None, "All runtimes", Look::Plain, true).clicked || esc {
            self.page = Page::Choose;
            ui.st.blur();
        }
    }

    /// Where to go from here.
    fn next(&mut self, ui: &mut Ui, y: f32) {
        let id = Id::of("next");
        let iw = ui.size.0 - EDGE * 2.0;
        ui.text(Rect::new(EDGE, y, iw, 20.0), "What next", Font::Strong, TEXT);
        let rows: [(Icon, &str, &str, bool); 3] = [
            (Icon::Play, "Run the demo", "A small scene to try the headset window and its controls.", self.demo.is_some()),
            (Icon::Globe, "Open the WebXR test page", "Starts Chrome on a page that enters VR on XRMimic.", self.script.is_some()),
            (Icon::Keyboard, "See the shortcuts", "Keys, mouse and gamepad for moving the head and the controllers.", true),
        ];
        let n = rows.iter().filter(|r| r.3).count() as f32;
        let panel = Rect::new(EDGE, y + 30.0, iw, n * 65.0 + 12.0);
        ui.glass(panel, R_POPOVER, CARD_GLASS, true);
        let mut ry = panel.y + 6.0;
        let mut go = None;
        for (i, (icon, title, text, there)) in rows.into_iter().enumerate() {
            if !there {
                continue;
            }
            let r = Rect::new(panel.x + 6.0, ry, iw - 12.0, 65.0);
            let rid = id.with(i);
            let resp = ui.hit(rid, r);
            let hover = ui.ease(rid, 0, if resp.hover { 1.0 } else { 0.0 });
            if ry > panel.y + 10.0 {
                ui.fill(Rect::new(r.x + 12.0, ry, r.w - 24.0, 1.0), 0.0, LINE);
            }
            ui.fill(r, 16.0, ROW_HOVER.faded(hover));
            let tile = Rect::new(r.x + 12.0, r.y + 12.0, 40.0, 40.0);
            ui.fill(tile, 11.0, BLUE.alpha(0.22));
            ui.icon(icon, tile.middle(20.0, 20.0), ICE);
            let x = tile.right() + 14.0;
            let tw = r.right() - 48.0 - x;
            ui.text(Rect::new(x, r.y + 11.0, tw, 22.0), title, Font::Large, TEXT);
            ui.text(Rect::new(x, r.y + 33.0, tw, 18.0), text, Font::Small, TEXT2);
            let c = Rect::new(r.right() - 36.0 + hover * 3.0, r.y + 23.0, 18.0, 18.0);
            ui.icon(Icon::ChevronRight, c, TEXT2.mix(TEXT, hover));
            if resp.clicked && !self.shortcuts {
                go = Some(i);
            }
            ry += 65.0;
        }
        if let Some(t) = &self.trouble {
            ui.wrapped(Rect::new(EDGE, panel.bottom() + 14.0, iw, 0.0), t, Font::Body, RED_TEXT);
        }
        match go {
            Some(0) => self.run_demo(),
            Some(1) => self.open_page(),
            Some(_) => self.shortcuts = true,
            None => {}
        }
    }

    fn run_demo(&mut self) {
        let Some(exe) = &self.demo else { return };
        let mut cmd = std::process::Command::new(exe);
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        self.trouble = cmd.spawn().err().map(|e| format!("The demo did not start: {e}"));
    }

    /// The test page, in a Chrome of its own (xrmimic-chrome.ps1, without a
    /// window of its own).
    fn open_page(&mut self) {
        #[cfg(windows)]
        use std::os::windows::process::CommandExt;
        let Some(script) = self.script.clone() else { return };
        self.trouble = None;
        let hwnd = self.hwnd;
        std::thread::spawn(move || {
            let said = std::env::temp_dir().join(format!("xrmimic-select-{}-page.log", std::process::id()));
            let run = || -> std::io::Result<bool> {
                #[cfg(windows)]
                let mut cmd = std::process::Command::new("powershell");
                #[cfg(windows)]
                cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                #[cfg(not(windows))]
                let mut cmd = std::process::Command::new("sh");
                #[cfg(not(windows))]
                cmd.arg(&script);
                cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
                cmd.stderr(std::fs::File::create(&said)?);
                Ok(cmd.status()?.success())
            };
            let error = match run() {
                Ok(true) => None,
                Ok(false) => {
                    let text = std::fs::read_to_string(&said).unwrap_or_default();
                    // "<script> : <what happened>", wrapped by PowerShell.
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    let text = text.split_once(" : ").map(|t| t.1.to_string()).unwrap_or(text);
                    let text = text.split(" At line:").next().unwrap_or("").split(" + CategoryInfo").next().unwrap_or("").to_string();
                    Some(format!("The test page did not open. {text}"))
                }
                Err(e) => Some(format!("The test page did not open: {e}")),
            };
            let _ = std::fs::remove_file(&said);
            if let Some(e) = error {
                finish(hwnd, Finished::Start(e));
            }
        });
    }
}

/// Leave word for the window's thread.
fn finish(hwnd: isize, what: Finished) {
    DONE.lock().unwrap().push(what);
    #[cfg(windows)]
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_FINISHED, WPARAM(0), LPARAM(0));
    }
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// Close the window (the next frame, on Linux).
fn close(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        linux::CLOSE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The system's "Animation effects" is off.
fn still() -> bool {
    #[cfg(windows)]
    return win::still();
    #[cfg(not(windows))]
    false
}

/// The system's "Transparency effects" is off (tests: XRMIMIC_TEST_OPAQUE says).
fn opaque() -> bool {
    #[cfg(windows)]
    return win::opaque();
    #[cfg(not(windows))]
    std::env::var_os("XRMIMIC_TEST_OPAQUE").is_some_and(|v| v != "0")
}

/// What a failed switch means.
fn failure(name: &str, c: i32, said: &str) -> Failure {
    let (title, text) = match c {
        code::NOT_ELEVATED => ("Nothing was changed".to_string(), "Windows did not get administrator approval. Try again and answer Yes."),
        code::BAD_MANIFEST => (format!("{name} cannot be used"), "Its files are missing or damaged. Installing it again usually helps."),
        code::GRANT => (
            format!("{name} is active, but Chrome cannot load it"),
            "Apps work. For WebXR, move XRMimic to a folder of yours and choose it again.",
        ),
        _ => ("Nothing was changed".to_string(), "Windows' setting for the OpenXR runtime could not be written."),
    };
    let detail = said.lines().map(|l| l.trim_start_matches("(elevated) ").trim_start_matches("error: ")).collect::<Vec<_>>().join("\n");
    Failure { title, text: text.to_string(), detail }
}

/// A file beside this exe, or (a checkout's build) in one of these places
/// relative to it.
fn beside(names: &[&str]) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    names.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// Something for the glass to show through: a planet, up on the right.
fn planet(ui: &mut Ui) {
    let r = Rect::new(ui.size.0 - 240.0, 132.0, 216.0, 216.0);
    let fill = [rgba(0x5C9BE0, 0.95), rgba(0x0B3273, 0.95)];
    ui.shape(Shape { fill, diagonal: true, light: rgba(0xD2E8FF, 0.18), ..Shape::fill(r, 108.0, CLEAR) });
}

/// A card's fill and line, over its glass.
fn outline(ui: &mut Ui, r: Rect, fill: Color, line: Color, w: f32) {
    ui.shape(Shape { line, line_w: w, smooth: true, ..Shape::fill(r, R_CARD + 2.0, fill) });
}

// ------------------------------------------------------------- the window

#[cfg(windows)]
/// WM_MOUSELEAVE.
const MOUSE_LEAVE: u32 = 0x02A3;

#[cfg(windows)]
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE | MOUSE_LEAVE | WM_LBUTTONUP | WM_MOUSEWHEEL => {
            host(|h| h.events.mouse(hwnd, msg, wp, lp, h.scale));
            if msg == WM_LBUTTONUP {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let _ = SetFocus(Some(hwnd));
            SetCapture(hwnd);
            host(|h| h.events.mouse(hwnd, msg, wp, lp, h.scale));
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            host(|h| h.events.lose());
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY((wp.0 & 0xff) as u16);
            host(|h| match vk {
                VK_F1 => h.shortcuts = true,
                VK_F5 => h.refresh = true,
                _ => h.events.key(vk.0 as u32),
            });
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            win::set_cursor(host(|h| h.cursor).unwrap_or_default());
            LRESULT(1)
        }
        // Other programs change the list too.
        WM_ACTIVATE => {
            if wp.0 & 0xffff != WA_INACTIVE as usize {
                host(|h| h.refresh = true);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let _ = ValidateRect(Some(hwnd), None);
            LRESULT(0)
        }
        WM_SIZE => {
            host(|h| h.resized = true);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            host(|h| {
                if !h.fixed {
                    h.scale = (wp.0 & 0xffff) as f32 / 96.0;
                }
            });
            let r = *(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            LRESULT(0)
        }
        // The next frame reads DONE.
        WM_FINISHED => LRESULT(0),
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(windows)]
/// The whole window, title bar included, as DWM composes it
/// (PrintWindow, PW_RENDERFULLCONTENT): (width, height, BGRA).
unsafe fn capture(hwnd: HWND) -> std::result::Result<(i32, i32, Vec<u8>), String> {
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    let mut r = RECT::default();
    GetWindowRect(hwnd, &mut r).map_err(|e| e.to_string())?;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let screen = GetDC(None);
    let mem = CreateCompatibleDC(Some(screen));
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let dib = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| e.to_string())?;
    let old = SelectObject(mem, dib.into());
    let ok = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(2)).as_bool();
    let bgra = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
    SelectObject(mem, old);
    let _ = DeleteObject(dib.into());
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
    if !ok {
        return Err("PrintWindow failed".into());
    }
    Ok((w, h, bgra))
}

#[cfg(windows)]
/// Whether the text is in the picture (DWM may hand over a frame from before
/// the window drew).
fn drawn(bgra: &[u8]) -> bool {
    bgra.chunks(4).filter(|p| p[..3].iter().all(|c| *c > 200)).count() > 400
}

#[cfg(windows)]
/// The window as a PNG, once its contents are in the picture.
unsafe fn save_snapshot(hwnd: HWND, path: &std::path::Path, mut step: impl FnMut()) -> std::result::Result<(), String> {
    let start = Instant::now();
    let shot = loop {
        step();
        if start.elapsed() > Duration::from_millis(500) {
            let shot = capture(hwnd)?;
            if drawn(&shot.2) || start.elapsed() > Duration::from_secs(8) {
                break shot;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let (w, h, bgra) = shot;
    let rgba: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())
}

// ------------------------------------------------------ the window (Linux)

/// The selector in a winit window (X11 or Wayland), drawn with compushady on
/// Vulkan.
#[cfg(not(windows))]
mod linux {
    use super::*;
    use compushady::utils::window::{App, WindowDesc};
    use compushady::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use xrmimic_ui::app::Events;
    use xrmimic_ui::gpu::{Renderer, FORMAT};

    /// "Done" was pressed.
    pub static CLOSE: AtomicBool = AtomicBool::new(false);

    pub fn open(snapshot: Option<(PathBuf, Option<usize>)>) -> std::result::Result<i32, String> {
        let e = |e: compushady::Error| e.to_string();
        let device = Device::best(BackendKind::Vulkan).map_err(|e| format!("no Vulkan: {e}"))?;
        let mut app = App::new().map_err(e)?;
        let fixed: Option<f32> = std::env::var("XRMIMIC_TEST_SCALE").ok().and_then(|v| v.parse().ok());
        let mut scale = fixed.unwrap_or(1.0);
        let size = |k: f32| ((SIZE.0 * k).round() as u32, (SIZE.1 * k).round() as u32);
        let desc = WindowDesc {
            title: "XRMimic".into(),
            width: size(scale).0,
            height: size(scale).1,
            resizable: false,
            format: FORMAT,
            visible: snapshot.is_none(),
            ..Default::default()
        };
        let id = app.create_window(&device, &desc).map_err(e)?;
        let mut renderer = Renderer::new(&device).map_err(e)?;
        let mut home = Home::new(0, snapshot.as_ref().and_then(|s| s.1));
        if snapshot.is_some() {
            home.st.still = true;
        }
        let mut events = Events::default();
        let mut canvas: Option<Texture> = None;
        let started = Instant::now();
        let mut frames = 0;
        let mut until = Instant::now() + Duration::from_secs(2);
        loop {
            let busy = Instant::now() < until || snapshot.is_some();
            let open = if busy { app.poll() } else { app.wait(Some(Duration::from_millis(250))) }.map_err(e)?;
            if !open || CLOSE.load(Ordering::Relaxed) {
                break;
            }
            let Some(w) = app.window(id).filter(|w| w.is_open()) else { break };
            if fixed.is_none() {
                scale = w.scale_factor() as f32;
            }
            let (pw, ph) = w.size();
            if pw == 0 || ph == 0 {
                continue;
            }
            let input = events.frame(w.input(), scale);
            let moved = input.mouse.is_some() || input.pressed || !input.keys.is_empty() || !input.typed.is_empty();
            let finished = !DONE.lock().unwrap().is_empty();
            if moved || finished {
                until = Instant::now() + Duration::from_millis(1500);
            }
            if !busy && !moved && !finished {
                continue;
            }
            if canvas.as_ref().is_none_or(|c| c.info().texture.is_some_and(|t| (t.width, t.height) != (pw, ph))) {
                canvas = Some(device.create_texture(TextureDesc::d2(pw, ph, FORMAT)).map_err(e)?);
            }
            let canvas = canvas.as_ref().unwrap();
            if input.keys.iter().any(|(k, _)| *k == Key::Tab) {
                home.st.keyboard = true;
            }
            let mut st = std::mem::take(&mut home.st);
            let time = started.elapsed().as_secs_f64();
            let mut ui = Ui::new(&mut st, input, &mut renderer.text, (pw as f32 / scale, ph as f32 / scale), TIPS + 1, time);
            home.build(&mut ui);
            let frame = ui.finish(TIPS);
            home.st = st;
            renderer.begin(canvas, scale).map_err(e)?;
            let mut list = device.create_command_list().map_err(e)?;
            renderer.backdrop(&mut list).map_err(e)?;
            for (i, l) in frame.layers.iter().enumerate() {
                renderer.layer(&mut list, l, i > GROUND).map_err(e)?;
            }
            device.submit(list).map_err(e)?.wait().map_err(e)?;
            w.present(canvas, 0, 0).map_err(e)?;
            frames += 1;
            if let Some((out, _)) = &snapshot {
                if frames == 30 {
                    save(canvas, out)?;
                    println!("{}", out.display());
                    break;
                }
            }
        }
        Ok(0)
    }

    fn save(canvas: &Texture, out: &std::path::Path) -> std::result::Result<(), String> {
        let e = |e: compushady::Error| e.to_string();
        let t = canvas.info().texture.unwrap();
        let rb = canvas
            .device()
            .create_buffer(BufferDesc { size: canvas.size(), heap_type: HeapType::Readback, ..Default::default() })
            .map_err(e)?;
        canvas.copy_to(&rb, &CopyRegion::default()).map_err(e)?;
        let bgra = rb.readback2d(canvas.row_pitch(), t.width, t.height, 4).map_err(e)?;
        let rgba: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        let file = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), t.width, t.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&rgba).map_err(|e| e.to_string())
    }
}
