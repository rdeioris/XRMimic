//! The headset window's interface: frosted glass around the app's picture
//! (crate::window draws the picture; crates/xrmimic-ui is the kit).
//!
//! The picture is never covered by what stays on screen: a bar on top (the
//! session, how to look at it, what to do), the inspector on the right
//! (Input, Device, Calls, Library) and the keys at the bottom stand around
//! it. Only what passes (notices, the session's popover, a sheet) comes over.
//!
//! `XRMIMIC_UI=classic` brings the plain Windows controls back; so do tests
//! that photograph the window (XRMIMIC_TEST_SNAPSHOT), whose pictures assume
//! them, unless XRMIMIC_TEST_CHROME=1.

mod calls;
mod device;
mod input;
mod library;

use crate::notify::{self, Act, Note};
use crate::runtimes::{self, RuntimeEntry};
use crate::settings::{self, Settings};
use crate::shared::Shared;
use crate::xlog;
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use xrmimic_core::sim::{SimState, LEFT, RIGHT};
use xrmimic_ui::draw::{rgb, rgba};
use xrmimic_ui::theme::{Glass as Pane, *};
use xrmimic_ui::ui::{Cursor, Look, Mods};
use xrmimic_ui::win::{self, Events, Renderer};
use xrmimic_ui::{Align, Color, Font, Icon, Id, Key, Layer, Rect, Resp, Shape, State, Ui};

// The layers, bottom up. Under: drawn before the picture.
const UNDER: usize = 0;
const BARS: usize = 1;
const SIDE: usize = 2;
const NOTICES: usize = 3;
const POP: usize = 4;
const SHEETS: usize = 5;
const TIPS: usize = 6;
const LAYERS: usize = 7;

const BAR_H: f32 = 48.0;
const HUD_H: f32 = 44.0;
/// The dark frame around the picture.
const BEZEL: f32 = 6.0;
const SIDE_W: f32 = 400.0;
/// The smallest the window's client area gets, in logical pixels.
const SMALLEST: (f32, f32) = (980.0, 620.0);
/// The inspector's tabs.
const TABS: [&str; 4] = ["Input", "Device", "Calls", "Library"];
const LIBRARY: usize = 3;

/// The window has this interface (else the plain Windows controls).
pub fn wanted(snapshot: bool) -> bool {
    match std::env::var("XRMIMIC_UI").as_deref() {
        Ok("classic") => false,
        Ok("glass") => true,
        _ => !snapshot || chrome(),
    }
}

/// Tests: photograph the interface too.
fn chrome() -> bool {
    std::env::var_os("XRMIMIC_TEST_CHROME").is_some_and(|v| v != "0")
}

/// Tests: the window is photographed, off the screen (and in the glass
/// interface nothing moves).
pub fn posed() -> bool {
    chrome() || std::env::var_os("XRMIMIC_TEST_SNAPSHOT").is_some()
}

// --------------------------------------------------------------- messages

/// What the window procedure needs to know, and gathers for the next frame.
struct Host {
    hwnd: HWND,
    scale: f32,
    /// Tests: XRMIMIC_TEST_SCALE.
    fixed_scale: bool,
    events: Events,
    /// Where the interface is: the mouse there is not the scene's.
    rects: Vec<Rect>,
    /// A text field has the keys.
    typing: bool,
    /// The interface has the keys (F6).
    keyboard: bool,
    /// A sheet is up.
    modal: bool,
    /// The popover is open.
    pop: bool,
    /// A press on the interface holds the mouse.
    grabbed: bool,
    cursor: Cursor,
    ask_close: bool,
    /// F1 was pressed; the window is asked to close.
    help: bool,
    close: bool,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.borrow_mut().as_mut().map(f))
}

/// This window has the glass interface.
pub fn is(hwnd: HWND) -> bool {
    host(|h| h.hwnd == hwnd).unwrap_or(false)
}

/// WM_MOUSELEAVE.
const MOUSE_LEAVE: u32 = 0x02A3;

/// The window procedure's first look at a message; None: the scene's.
pub unsafe fn message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if !is(hwnd) {
        return None;
    }
    let done = Some(LRESULT(0));
    match msg {
        WM_MOUSEMOVE => {
            // A drag on the scene does not touch the interface it crosses.
            if !crate::window::dragging() {
                host(|h| h.events.mouse(hwnd, msg, wp, lp, h.scale));
            }
            None
        }
        MOUSE_LEAVE => {
            host(|h| h.events.mouse(hwnd, msg, wp, lp, h.scale));
            done
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let over = host(|h| {
                let at = (lp.0 as i16 as f32 / h.scale, (lp.0 >> 16) as i16 as f32 / h.scale);
                h.modal || h.rects.iter().any(|r| r.contains(at))
            })?;
            if over {
                // First: coming to the front loses the keys once, and with
                // them a press already noted.
                let _ = SetFocus(Some(hwnd));
                if msg == WM_LBUTTONDOWN {
                    SetCapture(hwnd);
                }
            }
            host(|h| {
                h.events.mouse(hwnd, msg, wp, lp, h.scale);
                h.grabbed = over && msg == WM_LBUTTONDOWN;
            });
            if over { done } else { None }
        }
        WM_LBUTTONUP => {
            let grabbed = host(|h| {
                h.events.mouse(hwnd, msg, wp, lp, h.scale);
                std::mem::take(&mut h.grabbed)
            })?;
            if !grabbed {
                return None;
            }
            let _ = ReleaseCapture();
            done
        }
        // What ends a press; losing the keys does not.
        WM_CAPTURECHANGED => {
            host(|h| {
                h.grabbed = false;
                h.events.lose();
            });
            None
        }
        WM_MOUSEWHEEL => {
            // This one's place is on the screen.
            let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            let over = host(|h| {
                let p = (p.x as f32 / h.scale, p.y as f32 / h.scale);
                let over = h.modal || h.rects.iter().any(|r| r.contains(p));
                if over {
                    h.events.input.mouse = Some(p);
                    h.events.mouse(hwnd, msg, wp, lp, h.scale);
                }
                over
            })?;
            over.then_some(LRESULT(0))
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY((wp.0 & 0xff) as u16);
            let ours = host(|h| match vk {
                VK_F1 => {
                    h.help = true;
                    true
                }
                VK_F6 => {
                    h.events.key(vk.0 as u32);
                    true
                }
                // Recording works whatever has the keys.
                VK_F9 => false,
                _ if h.typing || h.modal => {
                    h.events.key(vk.0 as u32);
                    true
                }
                VK_ESCAPE if h.pop || h.keyboard => {
                    h.events.key(vk.0 as u32);
                    true
                }
                VK_TAB | VK_RETURN | VK_SPACE | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if h.keyboard => {
                    h.events.key(vk.0 as u32);
                    true
                }
                _ => false,
            })?;
            ours.then_some(LRESULT(0))
        }
        WM_CHAR => {
            host(|h| {
                if h.typing {
                    h.events.char(wp.0 as u32);
                }
            });
            done
        }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            win::set_cursor(host(|h| h.cursor).unwrap_or_default());
            Some(LRESULT(1))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_SIZE => {
            if wp.0 as u32 != SIZE_MINIMIZED {
                crate::window::resized((lp.0 & 0xffff) as u32, ((lp.0 >> 16) & 0xffff) as u32);
            }
            done
        }
        WM_DPICHANGED => {
            host(|h| {
                if !h.fixed_scale {
                    h.scale = (wp.0 & 0xffff) as f32 / 96.0;
                }
            });
            let r = *(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            done
        }
        WM_GETMINMAXINFO => {
            let scale = host(|h| h.scale)?;
            let m = &mut *(lp.0 as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT { x: (SMALLEST.0 * scale) as i32, y: (SMALLEST.1 * scale) as i32 };
            // Photographs may be larger than the screen.
            m.ptMaxTrackSize = POINT { x: 16384, y: 16384 };
            done
        }
        WM_CLOSE => {
            let ask = host(|h| {
                h.close |= h.ask_close;
                h.ask_close
            })?;
            ask.then_some(LRESULT(0))
        }
        _ => None,
    }
}

// -------------------------------------------------------------- the model

/// How the picture is shown (crate::window reads it every frame).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Views {
    pub depth: bool,
    pub centre: bool,
    pub reproject: bool,
    /// Dim what the visibility mask hides.
    pub mask: bool,
}

/// What the window knows this frame.
pub struct Now<'a> {
    /// The picture's width over its height, once there is one.
    pub aspect: Option<f32>,
    /// What the frame is blended with (crate::passthrough).
    pub blend: &'a str,
    /// Frames the app has shown.
    pub frames: u64,
    /// The hand the keys drive.
    pub active: usize,
    pub present: bool,
    /// The window has the keys.
    pub focused: bool,
    /// A runtime switch waits for Windows' permission.
    pub switching: bool,
}

struct Toast {
    id: u64,
    note: Note,
    /// When it goes away.
    until: f64,
}

struct Pop {
    runtimes: Vec<RuntimeEntry>,
    /// The runtime about to be made the system's.
    ask: Option<usize>,
}

/// What the interface shows and remembers.
struct Model {
    hwnd: HWND,
    shared: Arc<Shared>,
    sim: Arc<Mutex<SimState>>,
    set: Settings,
    saved: Settings,
    views: Views,
    pop: Option<Pop>,
    help: bool,
    closing: bool,
    never_ask: bool,
    toasts: Vec<Toast>,
    next_toast: u64,
    /// A runtime to switch to.
    switch: Option<String>,
    /// Frames a second, once measured: the count and when it was read.
    fps: Option<f32>,
    fps_from: Option<(f64, u64)>,
    focused: bool,
    unfocused_at: f64,
    input: input::Panel,
    device: device::Panel,
    calls: calls::Panel,
    library: library::Panel,
}

/// What draws the interface: the Direct3D 11 renderer (the old window,
/// XRMIMIC_WINDOW=d3d11) or compushady's, in the canvas's command list.
pub enum Paint {
    D3d11(Renderer),
    Gpu(xrmimic_ui::gpu::Renderer),
}

impl Paint {
    fn text(&mut self) -> &mut dyn xrmimic_ui::Measure {
        match self {
            Paint::D3d11(r) => &mut r.text,
            Paint::Gpu(r) => &mut r.text,
        }
    }

    fn release(&mut self) {
        match self {
            Paint::D3d11(r) => r.release(),
            Paint::Gpu(r) => r.release(),
        }
    }
}

pub struct Glass {
    hwnd: HWND,
    renderer: Paint,
    st: State,
    model: Model,
    layers: Vec<Layer>,
    /// The picture's place this frame, in pixels (if it is there).
    picture: Option<Rect>,
    scale: f32,
    started: Instant,
    last: f64,
    looks_at: f64,
    want_paste: bool,
    /// No animations, whatever Windows says (tests).
    still: bool,
}

/// Before the window is made: its own pixels, sharp on any screen.
pub unsafe fn dpi_aware() {
    let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
}

impl Glass {
    /// Take the window over.
    pub unsafe fn new(hwnd: HWND, renderer: Paint, shared: Arc<Shared>, sim: Arc<Mutex<SimState>>) -> windows::core::Result<Glass> {
        win::dark_title(hwnd);
        let fixed: Option<f32> = std::env::var("XRMIMIC_TEST_SCALE").ok().and_then(|v| v.parse().ok());
        let scale = fixed.unwrap_or_else(|| (GetDpiForWindow(hwnd) as f32 / 96.0).max(0.5));
        let set = settings::load();
        let on = |name: &str| std::env::var_os(name).is_some_and(|v| v != "0");
        let mut views = Views { mask: set.mask, reproject: set.reproject, ..Default::default() };
        views.depth = on("XRMIMIC_TEST_DEPTH_VIEW");
        views.centre = on("XRMIMIC_TEST_CENTRE_VIEW");
        views.reproject |= on("XRMIMIC_TEST_REPROJECT");
        if let Ok(m) = std::env::var("XRMIMIC_TEST_MASK") {
            views.mask = m != "0";
        }
        HOST.with(|h| {
            *h.borrow_mut() = Some(Host {
                hwnd,
                scale,
                fixed_scale: fixed.is_some(),
                events: Events::default(),
                rects: Vec::new(),
                typing: false,
                keyboard: false,
                modal: false,
                pop: false,
                grabbed: false,
                cursor: Cursor::Arrow,
                ask_close: false,
                help: false,
                close: false,
            })
        });
        crate::inputtab::share(shared.clone());
        let mut model = Model {
            hwnd,
            shared,
            sim,
            saved: set.clone(),
            set,
            views,
            pop: None,
            help: false,
            closing: false,
            never_ask: false,
            toasts: Vec::new(),
            next_toast: 0,
            switch: None,
            fps: None,
            fps_from: None,
            focused: true,
            unfocused_at: 0.0,
            input: input::Panel::new(),
            device: device::Panel::new(),
            calls: calls::Panel::new(),
            library: library::Panel::new(),
        };
        // Tests: open on a given tab, with a panel or not, with what else.
        if let Ok(t) = std::env::var("XRMIMIC_TEST_TAB") {
            model.set.inspector = true;
            model.set.tab = match t.as_str() {
                "device" => 1,
                t if t.starts_with("logs") || t == "calls" => 2,
                "library" => LIBRARY,
                _ => 0,
            };
            model.set.hide_per_frame = t != "logs";
        }
        if let Ok(v) = std::env::var("XRMIMIC_TEST_PANEL") {
            model.set.inspector = v != "0";
        }
        match std::env::var("XRMIMIC_TEST_SHOW").as_deref() {
            Ok("help") => model.help = true,
            Ok("close") => model.closing = true,
            Ok("session") => model.pop = Some(Pop { runtimes: runtimes::list(), ask: None }),
            Ok("notices") => {
                let f = std::path::PathBuf::from("recording-4.rhai");
                notify::post(Note::new("Recording saved", "recording-4.rhai, 630 frames").act(Act::Replay(f.clone())).act(Act::Show(f)));
                notify::post(Note::error("Recording could not start", "Documents\\XRMimic\\recording-5.rhai: access is denied"));
            }
            _ => {}
        }
        if let Ok(p) = std::env::var("XRMIMIC_TEST_DEVICE_APPLY") {
            device::apply_preset(&p);
        }
        model.device.load();
        let mut st = State::default();
        let still = posed();
        st.still = still || win::still();
        st.opaque = win::opaque();
        xlog!("glass interface up (scale {scale})");
        Ok(Glass {
            hwnd,
            renderer,
            st,
            model,
            layers: Vec::new(),
            picture: None,
            scale,
            started: Instant::now(),
            last: 0.0,
            looks_at: 0.0,
            want_paste: false,
            still,
        })
    }

    /// Give the window its size: the one it had, or one that fits the screen.
    /// `seen`: it goes on the screen (else it stays where it is).
    pub unsafe fn place(&self, seen: bool) {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY);
        let fits = seen && GetMonitorInfoW(monitor, &mut m).as_bool();
        let work = m.rcWork;
        let (mut w, mut h) = self.model.set.size.filter(|_| !posed()).unwrap_or((1440.0, 868.0));
        if fits {
            w = w.min((work.right - work.left) as f32 / self.scale * 0.96);
            h = h.min((work.bottom - work.top) as f32 / self.scale * 0.92);
        }
        let (w, h) = (w.max(SMALLEST.0), h.max(SMALLEST.1));
        let mut r = RECT { left: 0, top: 0, right: (w * self.scale) as i32, bottom: (h * self.scale) as i32 };
        let style = WINDOW_STYLE(GetWindowLongW(self.hwnd, GWL_STYLE) as u32);
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), GetDpiForWindow(self.hwnd));
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let _ = SetWindowPos(self.hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        // All of it on the screen.
        let mut at = RECT::default();
        if fits && GetWindowRect(self.hwnd, &mut at).is_ok() {
            let x = at.left.min(work.right - w).max(work.left);
            let y = at.top.min(work.bottom - h).max(work.top);
            if (x, y) != (at.left, at.top) {
                let _ = SetWindowPos(self.hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    /// The window was maximized last time.
    pub fn maximized(&self) -> bool {
        self.model.set.maximized && !posed()
    }

    pub fn views(&self) -> Views {
        self.model.views
    }

    /// The control API's view switches: Depth, Centre, Reproject.
    pub fn request(&mut self, want: [Option<bool>; 3]) {
        let v = &mut self.model.views;
        for (at, want) in [&mut v.depth, &mut v.centre, &mut v.reproject].into_iter().zip(want) {
            if let Some(on) = want {
                *at = on;
            }
        }
    }

    /// The runtime picked to be the system's.
    pub fn take_switch(&mut self) -> Option<String> {
        self.model.switch.take()
    }

    /// The runtime list may have changed.
    pub fn switched(&mut self, result: Option<Result<(), String>>) {
        let model = &mut self.model;
        match result {
            Some(Ok(())) => {
                let active = runtimes::list().into_iter().find(|r| r.active).map(|r| r.name).unwrap_or_default();
                notify::post(Note::new("Runtime switched", format!("OpenXR apps started from now on use {active}.")));
            }
            Some(Err(e)) => notify::post(Note::error("The runtime was not switched", e)),
            None => {}
        }
        if let Some(p) = &mut model.pop {
            *p = Pop { runtimes: runtimes::list(), ask: None };
        }
    }

    /// Before the swapchain is resized.
    pub fn release(&mut self) {
        self.renderer.release();
    }

    /// Build this frame's interface; where the picture goes, in pixels.
    pub fn frame(&mut self, now: Now) -> Rect {
        let time = self.started.elapsed().as_secs_f64();
        let Some((mut input, scale, help, close)) = host(|h| {
            let i = h.events.input.clone();
            h.events.input.next();
            (i, h.scale, std::mem::take(&mut h.help), std::mem::take(&mut h.close))
        }) else {
            return Rect::default();
        };
        self.scale = scale;
        if std::mem::take(&mut self.want_paste) {
            input.paste = win::paste(self.hwnd);
        }
        // Windows' own settings, now and then.
        if time - self.looks_at > 2.0 {
            self.looks_at = time;
            self.st.still = self.still || win::still();
            self.st.opaque = win::opaque();
        }
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let size = (r.right.max(1) as f32 / scale, r.bottom.max(1) as f32 / scale);
        let model = &mut self.model;
        model.help ^= help;
        model.closing |= close;
        model.tick(time, &now);
        let mut ui = Ui::new(&mut self.st, input, self.renderer.text(), size, LAYERS, time);
        let picture = model.build(&mut ui, &now);
        let frame = ui.finish(TIPS);
        if let Some(t) = &frame.copy {
            win::copy(self.hwnd, t);
        }
        self.want_paste = frame.want_paste;
        self.layers = frame.layers;
        let (rects, typing, keyboard) = (self.st.rects(), self.st.typing(), self.st.keyboard);
        host(|h| {
            h.rects = rects;
            h.typing = typing;
            h.keyboard = keyboard;
            h.modal = model.help || model.closing;
            h.pop = model.pop.is_some();
            h.cursor = frame.cursor;
            h.ask_close = model.set.ask_close && !settings::automated();
        });
        model.remember(size);
        let k = scale;
        let px = Rect::new((picture.x * k).round(), (picture.y * k).round(), (picture.w * k).round(), (picture.h * k).round());
        self.picture = now.aspect.map(|_| px);
        px
    }

    /// Draw what is behind the picture.
    pub fn under(&mut self, back: &ID3D11Texture2D, rtv: &ID3D11RenderTargetView) {
        let Paint::D3d11(r) = &mut self.renderer else { return };
        if let Err(e) = r.begin(back, self.scale) {
            xlog!("glass: no target: {e:?}");
            return;
        }
        r.backdrop(rtv);
        if let Some(l) = self.layers.get(UNDER) {
            r.layer(back, rtv, l, false);
        }
    }

    /// How far the ambient light moves to the new picture this frame.
    fn amount(&mut self) -> f32 {
        let now = self.started.elapsed().as_secs_f64();
        let dt = (now - std::mem::replace(&mut self.last, now)) as f32;
        if self.still {
            1.0
        } else {
            1.0 - (-dt / 0.25).exp()
        }
    }

    /// Draw the interface, the picture being there.
    pub fn over(&mut self, back: &ID3D11Texture2D, rtv: &ID3D11RenderTargetView) {
        let amount = self.amount();
        let Paint::D3d11(r) = &mut self.renderer else { return };
        if let Some(p) = self.picture {
            r.scene(back, p, amount);
        }
        for (i, l) in self.layers.iter().enumerate().skip(BARS) {
            r.layer(back, rtv, l, i >= NOTICES);
        }
    }

    /// compushady: draw what is behind the picture on `canvas`, in `list`.
    pub fn under_gpu(&mut self, list: &mut compushady::CommandList, canvas: &compushady::Texture) -> compushady::Result<()> {
        let Paint::Gpu(r) = &mut self.renderer else { return Ok(()) };
        r.begin(canvas, self.scale)?;
        r.backdrop(list)?;
        if let Some(l) = self.layers.get(UNDER) {
            r.layer(list, l, false)?;
        }
        Ok(())
    }

    /// compushady: the interface, the picture being there.
    pub fn over_gpu(&mut self, list: &mut compushady::CommandList) -> compushady::Result<()> {
        let amount = self.amount();
        let Paint::Gpu(r) = &mut self.renderer else { return Ok(()) };
        if let Some(p) = self.picture {
            r.scene(list, p, amount)?;
        }
        for (i, l) in self.layers.iter().enumerate().skip(BARS) {
            r.layer(list, l, i >= NOTICES)?;
        }
        Ok(())
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        HOST.with(|h| *h.borrow_mut() = None);
        if self.model.set != self.model.saved {
            settings::save(&self.model.set);
        }
    }
}

/// A pane that stands beside the picture: its shadow falls under it.
fn pane(ui: &mut Ui, r: Rect, radius: f32, g: Pane, smooth: bool) {
    let dark = g.shadow;
    ui.shadow(UNDER, r, radius, dark);
    ui.glass(r, radius, Pane { shadow: (0.0, 0.0, 0.0), ..g }, smooth);
}

/// The largest rectangle of this shape in the middle of `r`.
fn fit(r: Rect, aspect: f32) -> Rect {
    let (mut w, mut h) = (r.w, r.w / aspect);
    if h > r.h {
        (w, h) = (r.h * aspect, r.h);
    }
    r.middle(w, h)
}

/// Buttons in a row, wrapping: the one clicked, and where they end.
fn chips(ui: &mut Ui, id: Id, area: Rect, items: &[(&str, Look)], h: f32, gap: f32) -> (Option<usize>, f32) {
    let (mut x, mut y) = (area.x, area.y);
    let mut picked = None;
    for (i, (label, look)) in items.iter().enumerate() {
        let font = if h < 31.0 { Font::SmallStrong } else { Font::Strong };
        let w = (ui.width(label, font) + 24.0).max(34.0).min(area.w);
        if x + w > area.right() + 0.5 && x > area.x {
            x = area.x;
            y += h + gap;
        }
        if ui.button(id.with(i), Rect::new(x, y, w, h), None, label, *look, true).clicked {
            picked = Some(i);
        }
        x += w + gap;
    }
    (picked, if items.is_empty() { area.y } else { y + h })
}

/// Open a file or folder as Explorer would.
fn open(what: std::path::PathBuf, show: bool) {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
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

fn clock(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

impl Model {
    /// What goes on without the interface being touched.
    fn tick(&mut self, time: f64, now: &Now) {
        match self.fps_from {
            Some((t, n)) if time - t >= 0.5 => {
                self.fps = Some(now.frames.saturating_sub(n) as f32 / (time - t) as f32);
                self.fps_from = Some((time, now.frames));
            }
            None if now.frames > 0 => self.fps_from = Some((time, now.frames)),
            _ => {}
        }
        if self.focused && !now.focused {
            self.unfocused_at = time;
        }
        self.focused = now.focused;
        for note in notify::take() {
            let until = time + if note.error { 20.0 } else { 9.0 };
            self.next_toast += 1;
            self.toasts.push(Toast { id: self.next_toast, note, until });
            if self.toasts.len() > 4 {
                self.toasts.remove(0);
            }
        }
        self.toasts.retain(|t| t.until > time);
        self.input.tick(&self.shared);
        self.device.sync();
    }

    /// Keep what should be there next time.
    fn remember(&mut self, size: (f32, f32)) {
        unsafe {
            self.set.maximized = IsZoomed(self.hwnd).as_bool();
            if !self.set.maximized && !IsIconic(self.hwnd).as_bool() {
                self.set.size = Some((size.0.round(), size.1.round()));
            }
        }
        self.set.mask = self.views.mask;
        self.set.reproject = self.views.reproject;
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Replay(path) => {
                self.set.inspector = true;
                self.set.tab = LIBRARY;
                self.library.replay(&path);
            }
            Act::Show(path) => open(path, true),
            Act::Log => open(crate::log::path(), false),
        }
    }

    /// The whole interface; returns where the picture goes.
    fn build(&mut self, ui: &mut Ui, now: &Now) -> Rect {
        // Escape closes what is on top.
        if !ui.st.typing() && ui.input.keys.iter().any(|(k, _)| *k == Key::Escape) {
            if self.closing {
                self.closing = false;
            } else if self.help {
                self.help = false;
            } else {
                self.pop = None;
            }
        }
        let (w, h) = ui.size;
        let side_w = SIDE_W.min(w * 0.42);
        let open = ui.spring(Id::of("side"), 0, if self.set.inspector { 1.0 } else { 0.0 });
        let top = GAP + BAR_H + GAP;
        let stage = Rect::new(GAP, top, (w - 2.0 * GAP - (side_w + GAP) * open).max(120.0), h - top - GAP - HUD_H - GAP - 4.0);
        let picture = fit(stage.inset(BEZEL), now.aspect.unwrap_or(1.88));

        ui.layer(UNDER);
        ui.shape(Shape {
            line: rgba(0xFFFFFF, 0.12),
            line_w: 1.0,
            shadow: (60.0, 20.0, 0.55),
            ..Shape::fill(Rect::new(picture.x - BEZEL, picture.y - BEZEL, picture.w + 2.0 * BEZEL, picture.h + 2.0 * BEZEL), 14.0, SPACE)
        });

        ui.layer(BARS);
        self.on_picture(ui, picture, now);
        let pill = self.bars(ui, now);
        self.hud(ui, stage, now);

        if open > 0.01 {
            ui.layer(SIDE);
            ui.enter(open, (1.0 - open) * (side_w + GAP), 0.0);
            let r = Rect::new(w - GAP - side_w, top, side_w, h - top - GAP);
            self.side(ui, r, now);
        }
        ui.layer(NOTICES);
        self.notices(ui, stage);
        ui.layer(POP);
        self.popover(ui, pill, now);
        ui.layer(SHEETS);
        self.sheets(ui);
        picture
    }

    // ---------------------------------------------------- over the picture

    fn on_picture(&mut self, ui: &mut Ui, picture: Rect, now: &Now) {
        let (cx, cy) = picture.center();
        let app = self.app();
        if now.aspect.is_none() {
            let breath = 0.75 + 0.25 * (ui.time() * 2.4).cos() as f32;
            ui.mark(cx - 66.0, cy - 88.0, 132.0, if ui.st.still { 1.0 } else { breath });
            let row = |y: f32, h: f32| Rect::new(picture.x + 24.0, y, picture.w - 48.0, h);
            ui.text_in(row(cy - 4.0, 30.0), "Waiting for the first frame", Font::Title, TEXT, Align::Center);
            let text = format!("{app} has a session. Its picture appears here as soon as it submits a frame.");
            ui.text_in(row(cy + 32.0, 18.0), &text, Font::Body, TEXT2, Align::Center);
            return;
        }
        let off = ui.ease(Id::of("off"), 0, if now.present { 0.0 } else { 1.0 });
        if off > 0.01 {
            ui.fill(picture, 0.0, rgba(0x020306, 0.66 * off));
        }
        if !now.present {
            let (a, b) = ("Headset off", "The app sees the user as absent");
            let w = 16.0 + ui.width(a, Font::Strong) + 10.0 + ui.width(b, Font::Body) + 10.0 + ui.key_w("P") + 16.0;
            let r = picture.middle(w, 44.0);
            ui.glass(r, 22.0, BAR, false);
            let mut x = r.x + 16.0;
            x += self.word(ui, x, r, a, Font::Strong, TEXT) + 10.0;
            x += self.word(ui, x, r, b, Font::Body, TEXT2) + 10.0;
            ui.keycap(x, r.center().1, "P");
        } else if !now.focused && !settings::automated() {
            // The first seconds without the keys: say so, then leave the
            // picture alone (people work in their editor beside it).
            let t = (ui.time() - self.unfocused_at) as f32;
            let a = (1.0 - (t - 2.2) / 0.6).clamp(0.0, 1.0);
            if a > 0.0 {
                ui.fill(picture, 0.0, rgba(0x020306, 0.45 * a));
                let (s, l) = ("Click to control", "Keys go to this window only while it has focus");
                let w = 22.0 + ui.width(s, Font::Strong) + 10.0 + ui.width(l, Font::Body) + 22.0;
                let r = picture.middle(w, BAR_H);
                ui.shape(Shape {
                    line: GLASS_LINE.faded(a),
                    line_w: 1.0,
                    ..Shape::fill(r, r.h * 0.5, SURFACE.alpha(0.86 * a))
                });
                let x = r.x + 22.0;
                let x = x + self.word(ui, x, r, s, Font::Strong, TEXT.faded(a)) + 10.0;
                self.word(ui, x, r, l, Font::Body, TEXT2.faded(a));
            }
        }
    }

    /// Text at `x`, in the middle of `r`'s height; its width.
    fn word(&self, ui: &mut Ui, x: f32, r: Rect, text: &str, font: Font, color: Color) -> f32 {
        let w = ui.width(text, font);
        ui.text(Rect::new(x, r.y, w + 1.0, r.h), text, font, color);
        w
    }

    fn app(&self) -> String {
        let a = self.shared.app_name.lock().unwrap().clone();
        if a.is_empty() {
            "The app".into()
        } else {
            a
        }
    }

    // ------------------------------------------------------------ the bars

    /// The three pills on top; returns the session's.
    fn bars(&mut self, ui: &mut Ui, now: &Now) -> Rect {
        let app = self.app();
        let waiting = now.aspect.is_none();
        let fps = match self.fps {
            Some(n) if !waiting => format!("{n:.0} fps"),
            _ => "starting".to_string(),
        };
        let rec = crate::record::status();
        let (rec_time, rec_frames) =
            rec.map(|(f, d)| (clock(d.as_secs()), format!("{f} frames"))).unwrap_or(("00:00".into(), String::new()));
        let blend = if now.blend.starts_with("Passthrough") { "Passthrough" } else { now.blend };

        // How wide everything is, giving things up until it fits.
        let name_w = ui.width(&app, Font::Strong).min(200.0);
        let fps_w = ui.width("000 fps", Font::Body).max(ui.width(&fps, Font::Body));
        let views = ["Stereo", "Centre", "Depth"];
        let seg_w: f32 = views.iter().map(|v| ui.width(v, Font::Strong) + 28.0).sum::<f32>() + 4.0;
        let tool_w = [ui.width("Reproject", Font::Body) + 46.0, ui.width("Lens mask", Font::Body) + 46.0];
        let badge_w = if blend.is_empty() { 0.0 } else { ui.width(blend, Font::Small) + 22.0 };
        let record_w = ui.width("Record", Font::Strong) + 44.0;
        let rec_w = [
            12.0 + 10.0 + 8.0 + ui.width("00:00", Font::Strong) + 8.0 + ui.width(&rec_frames, Font::Small) + 8.0 + 14.0 + 12.0,
            12.0 + 10.0 + 8.0 + ui.width("00:00", Font::Strong) + 8.0 + 14.0 + 12.0,
        ];
        let mut sizes = (0.0, 0.0, 0.0, 0);
        for level in 0..6 {
            let s = 16.0 + 10.0 + 10.0 + name_w.min(if level > 4 { 120.0 } else { 200.0 })
                + if level < 4 { 10.0 + fps_w } else { 0.0 }
                + 10.0 + 14.0 + 14.0;
            let tools = if level < 2 { tool_w[0] + tool_w[1] } else { 72.0 };
            let v = 6.0 + seg_w + 13.0 + tools + 6.0 + if level < 1 && badge_w > 0.0 { 6.0 + badge_w } else { 0.0 } + 8.0;
            let r = match (&rec, level) {
                (Some(_), 0..=1) => rec_w[0],
                (Some(_), _) => rec_w[1],
                (None, 0..=2) => record_w,
                (None, _) => 36.0,
            };
            let a = 6.0 + r + 3.0 * 40.0 + 6.0;
            sizes = (s, v, a, level);
            if s + v + a + 2.0 * GAP <= ui.size.0 - 2.0 * GAP {
                break;
            }
        }
        let (sw, vw, aw, level) = sizes;

        // The session.
        let y = GAP;
        let pill = Rect::new(GAP, y, sw, BAR_H);
        pane(ui, pill, BAR_H * 0.5, BAR, false);
        let id = Id::of("session");
        let resp = ui.hit(id, pill);
        self.glow(ui, id, pill, resp, self.pop.is_some());
        let dot = if waiting {
            AMBER
        } else if now.present {
            ICE
        } else {
            TEXT3
        };
        ui.fill(Rect::new(pill.x + 16.0, y + 19.0, 10.0, 10.0), 5.0, dot);
        let mut x = pill.x + 36.0;
        let nw = name_w.min(if level > 4 { 120.0 } else { 200.0 });
        ui.text(Rect::new(x, y, nw + 1.0, BAR_H), &app, Font::Strong, TEXT);
        x += nw + 10.0;
        if level < 4 {
            ui.text(Rect::new(x, y, fps_w + 1.0, BAR_H), &fps, Font::Body, TEXT2);
        }
        ui.icon(Icon::ChevronDown, Rect::new(pill.right() - 28.0, y + 17.0, 14.0, 14.0), TEXT2);
        ui.tip(resp, pill, "Session and OpenXR runtime");
        if resp.clicked {
            self.pop = match self.pop {
                Some(_) => None,
                None => Some(Pop { runtimes: runtimes::list(), ask: None }),
            };
        }

        // What to do.
        let acts = Rect::new(ui.size.0 - GAP - aw, y, aw, BAR_H);
        pane(ui, acts, BAR_H * 0.5, BAR, false);
        let mut x = acts.x + 6.0;
        let by = y + 6.0;
        let rec_id = Id::of("record");
        let clicked = if rec.is_some() {
            let r = Rect::new(x, by, acts.right() - 6.0 - 120.0 - x, 36.0);
            let resp = ui.button(rec_id, r, None, "", Look::Danger, true);
            let pulse = if ui.st.still { 1.0 } else { 0.65 + 0.35 * (ui.time() * 5.2).cos() as f32 };
            ui.fill(Rect::new(r.x + 12.0, r.y + 13.0, 10.0, 10.0), 5.0, RED.alpha(pulse));
            let tx = r.x + 30.0;
            let tx = tx + self.word(ui, tx, r, &rec_time, Font::Strong, RED_SOFT) + 8.0;
            if level <= 1 {
                self.word(ui, tx, r, &rec_frames, Font::Small, rgb(0xFFC2BD));
            }
            ui.icon(Icon::Stop, Rect::new(r.right() - 26.0, r.y + 11.0, 14.0, 14.0), RED_SOFT);
            ui.tip(resp, r, "Stop and save the recording (F9)");
            resp.clicked
        } else {
            let r = Rect::new(x, by, acts.right() - 6.0 - 120.0 - x, 36.0);
            let resp = ui.button(rec_id, r, None, "", Look::Bare, true);
            if r.w > 40.0 {
                ui.fill(Rect::new(r.x + 12.0, r.y + 13.0, 10.0, 10.0), 5.0, RED);
                self.word(ui, r.x + 30.0, r, "Record", Font::Strong, TEXT);
            } else {
                ui.fill(r.middle(12.0, 12.0), 6.0, RED);
            }
            ui.tip(resp, r, "Record what you do as a replayable script (F9)");
            resp.clicked
        };
        if clicked {
            crate::record::toggle();
        }
        x = acts.right() - 6.0 - 116.0;
        let mut button = |ui: &mut Ui, what: &str, icon, look, tip: &str| {
            let r = Rect::new(x, by, 36.0, 36.0);
            x += 40.0;
            let resp = ui.button(Id::of(what), r, Some(icon), "", look, true);
            ui.tip(resp, r, tip);
            resp.clicked
        };
        let (look, tip) = if now.present {
            (Look::Bare, "Take the headset off (P)")
        } else {
            (Look::Amber, "Put the headset on (P)")
        };
        if button(ui, "presence", Icon::Headset, look, tip) {
            crate::window::toggle_presence();
        }
        let look = if self.set.inspector { Look::Strong } else { Look::Bare };
        if button(ui, "inspector", Icon::Sidebar, look, "Inspector: input, device, calls, library") {
            self.set.inspector = !self.set.inspector;
        }
        if button(ui, "help", Icon::Help, Look::Bare, "All shortcuts (F1)") {
            self.help = true;
        }

        // How to look at it: in the middle, where that leaves room.
        let vx = ((ui.size.0 - vw) * 0.5).max(pill.right() + GAP).min(acts.x - GAP - vw);
        let view = Rect::new(vx, y, vw, BAR_H);
        pane(ui, view, BAR_H * 0.5, BAR, false);
        let seg = Rect::new(view.x + 6.0, by, seg_w, 36.0);
        let at = match self.views {
            Views { centre: true, .. } => 1,
            Views { depth: true, .. } => 2,
            _ => 0,
        };
        let tips = [
            "Both eyes side by side",
            "One picture from between the eyes",
            "The depth buffers the app submits, nearer brighter",
        ];
        if let Some(i) = ui.segmented(Id::of("view"), seg, &views, at, (PICKED, TEXT), &tips) {
            self.views.centre = i == 1;
            self.views.depth = i == 2;
        }
        let mut x = seg.right() + 6.0;
        ui.fill(Rect::new(x, y + 14.0, 1.0, 20.0), 0.0, rgba(0xFFFFFF, 0.14));
        x += 7.0;
        let wide = level < 2;
        let v = self.views;
        let w = if wide { tool_w[0] } else { 36.0 };
        let off = v.centre;
        let tip = if off { "Reproject: not in Centre view" } else { "Reproject: redraw each eye from the head's newest pose" };
        if tool(ui, "reproject", Rect::new(x, by, w, 36.0), Icon::Reproject, if wide { "Reproject" } else { "" }, v.reproject && !off, !off, tip) {
            self.views.reproject = !v.reproject;
        }
        x += w;
        let w = if wide { tool_w[1] } else { 36.0 };
        let off = v.centre || v.depth || v.reproject;
        let tip = if off { "Lens mask: in Stereo view, without Reproject" } else { "Lens mask: dim what the lenses would hide" };
        if tool(ui, "mask", Rect::new(x, by, w, 36.0), Icon::Lens, if wide { "Lens mask" } else { "" }, v.mask && !off, !off, tip) {
            self.views.mask = !v.mask;
        }
        x += w + 6.0;
        if level < 1 && badge_w > 0.0 {
            let r = Rect::new(x, y + 10.0, badge_w, 28.0);
            let resp = ui.hit(Id::of("blend"), r);
            ui.line(r, 14.0, FIELD_LINE, 1.0);
            ui.text_in(r, blend, Font::Small, TEXT2, Align::Center);
            ui.tip(resp, r, &format!("Blend mode the app submits. {}", now.blend));
        }
        pill
    }

    /// The light of a whole pill that is a button.
    fn glow(&self, ui: &mut Ui, id: Id, r: Rect, resp: Resp, on: bool) {
        let h = ui.ease(id, 0, if resp.held { 1.4 } else if resp.hover || on { 1.0 } else { 0.0 });
        ui.fill(r, r.h * 0.5, rgba(0xFFFFFF, 0.06 * h));
    }

    /// The keys, at the bottom.
    fn hud(&mut self, ui: &mut Ui, stage: Rect, now: &Now) {
        let y = ui.size.1 - GAP - 4.0 - HUD_H;
        let text = if now.focused { "" } else { "Click the picture to control it" };
        let keys = [("W A S D", "move"), ("Drag", "look"), ("F", "trigger"), ("G", "grip"), ("F9", "record"), ("F1", "all shortcuts")];
        let widths: Vec<f32> = keys.iter().map(|(k, a)| ui.key_w(k) + 6.0 + ui.width(a, Font::Small)).collect();
        // The last one stays; the ones before go when there is no room.
        let mut shown: Vec<usize> = if text.is_empty() { (0..keys.len()).collect() } else { vec![keys.len() - 1] };
        let text_w = if text.is_empty() { 0.0 } else { ui.width(text, Font::Small) + 14.0 };
        let total = |shown: &[usize]| 5.0 + 76.0 + 14.0 + text_w + shown.iter().map(|i| widths[*i] + 14.0).sum::<f32>() + 2.0;
        while total(&shown) > stage.w && shown.len() > 1 {
            shown.remove(shown.len() - 2);
        }
        let w = total(&shown).min(stage.w);
        let r = Rect::new(stage.x + (stage.w - w) * 0.5, y, w, HUD_H);
        pane(ui, r, HUD_H * 0.5, BAR, false);
        let seg = Rect::new(r.x + 5.0, y + 5.0, 76.0, 34.0);
        let tips = ["The keys drive the left hand (Tab)", "The keys drive the right hand (Tab)"];
        let on = (rgba(0x2D8CFF, 0.30), ICE_TEXT);
        if ui.segmented(Id::of("hand"), seg, &["L", "R"], now.active, on, &tips).is_some() {
            crate::window::switch_hand();
        }
        let mut x = seg.right() + 14.0;
        if !text.is_empty() {
            ui.text(Rect::new(x, y, text_w, HUD_H), text, Font::Small, TEXT);
            x += text_w;
        }
        for i in shown {
            let k = ui.keycap(x, y + HUD_H * 0.5, keys[i].0);
            ui.text(Rect::new(x + k + 6.0, y, widths[i], HUD_H), keys[i].1, Font::Small, TEXT2);
            x += widths[i] + 14.0;
        }
    }

    // ------------------------------------------------------- the inspector

    fn side(&mut self, ui: &mut Ui, r: Rect, now: &Now) {
        pane(ui, r, R_PANEL, PANEL, true);
        let tabs = Rect::new(r.x + 10.0, r.y + 10.0, r.w - 20.0, 36.0);
        if let Some(t) = ui.segmented(Id::of("tabs"), tabs, &TABS, self.set.tab, (PICKED, TEXT), &[]) {
            self.set.tab = t;
            ui.st.blur();
        }
        // What scrolls: up to the panel's edges, its contents inset.
        let view = Rect::new(r.x + 1.0, tabs.bottom() + 8.0, r.w - 2.0, r.bottom() - 8.0 - tabs.bottom() - 8.0);
        match self.set.tab {
            0 => self.input.draw(ui, view, now, &self.shared, &self.sim),
            1 => self.device.draw(ui, view),
            2 => {
                let mut hide = self.set.hide_per_frame;
                self.calls.draw(ui, view, &mut hide);
                self.set.hide_per_frame = hide;
            }
            _ => self.library.draw(ui, view),
        }
    }

    // --------------------------------------------------------- what passes

    fn notices(&mut self, ui: &mut Ui, stage: Rect) {
        let w = 344.0f32.min(stage.w);
        let x = stage.right() - w;
        let mut y = stage.y + 8.0;
        let mut acts = Vec::new();
        let mut gone = Vec::new();
        for t in &mut self.toasts {
            let id = Id::of("toast").with(t.id as usize);
            let come = ui.arrive(id, 0.0, 1.0);
            let tw = w - 12.0 - 20.0 - 10.0 - 28.0 - 12.0;
            let th = ui.height(&t.note.text, Font::Small, tw).min(64.0);
            let h = 12.0 + 18.0 + 2.0 + th + if t.note.acts.is_empty() { 0.0 } else { 42.0 } + 12.0;
            let r = Rect::new(x, y - (1.0 - come) * 8.0, w, h);
            let c = come.clamp(0.0, 1.0);
            let edge = if t.note.error { RED.alpha(0.5) } else { GLASS_LINE };
            ui.glass(r, R_TOAST, PANEL, true);
            ui.line(r, R_TOAST, edge.faded(c), 1.0);
            if ui.input.mouse.is_some_and(|p| r.contains(p)) {
                t.until = t.until.max(ui.time() + 3.0);
            }
            let (icon, color) = if t.note.error { (Icon::Warning, RED_TEXT) } else { (Icon::Check, ICE) };
            ui.icon(icon, Rect::new(r.x + 12.0, r.y + 12.0, 20.0, 20.0), color);
            ui.text(Rect::new(r.x + 42.0, r.y + 12.0, tw, 18.0), &t.note.title, Font::Strong, TEXT);
            ui.wrapped(Rect::new(r.x + 42.0, r.y + 32.0, tw, th), &t.note.text, Font::Small, TEXT2);
            let x_r = Rect::new(r.right() - 38.0, r.y + 8.0, 28.0, 28.0);
            let resp = ui.button(id.with(90), x_r, Some(Icon::Close), "", Look::Bare, true);
            ui.tip(resp, x_r, "Dismiss");
            if resp.clicked {
                gone.push(t.id);
            }
            let mut bx = r.x + 12.0;
            for (i, a) in t.note.acts.iter().enumerate() {
                let (label, look) = match a {
                    Act::Replay(_) => ("Replay", Look::Primary),
                    Act::Show(_) => ("Show in folder", Look::Plain),
                    Act::Log => ("Open log", Look::Plain),
                };
                let bw = ui.button_w(false, label, 32.0);
                if ui.button(id.with(i), Rect::new(bx, r.bottom() - 44.0, bw, 32.0), None, label, look, true).clicked {
                    acts.push(a.clone());
                    gone.push(t.id);
                }
                bx += bw + 8.0;
            }
            y += h + 8.0;
        }
        self.toasts.retain(|t| !gone.contains(&t.id));
        for a in acts {
            self.act(a);
        }
    }

    /// The session and the runtimes, under the session's pill.
    fn popover(&mut self, ui: &mut Ui, pill: Rect, now: &Now) {
        let Some(pop) = &mut self.pop else { return };
        let id = Id::of("pop");
        let come = ui.arrive(id, 0.0, 1.0);
        let h = ui.tall(id, 320.0);
        let r = Rect::new(pill.x, pill.bottom() + 8.0, 348.0, h);
        // A click elsewhere closes it.
        if ui.input.pressed && ui.input.mouse.is_some_and(|p| !r.contains(p) && !pill.contains(p)) {
            self.pop = None;
            return;
        }
        ui.enter(come, 0.0, (come - 1.0) * 8.0);
        ui.glass(r, R_POPOVER, SHEET, true);
        let (x, w) = (r.x + 14.0, r.w - 28.0);
        let mut y = r.y + 14.0;
        let state = self.shared.session_state.lock().unwrap().clone();
        let device = crate::devstore::current();
        let state = match state.as_str() {
            "FOCUSED" => "Focused",
            "VISIBLE" if !now.present => "Visible, user absent",
            "VISIBLE" => "Visible",
            "SYNCHRONIZED" => "Synchronized, not visible",
            "READY" => "Ready, no frame yet",
            "STOPPING" => "Stopping",
            "EXITING" | "LOSS_PENDING" => "Ending",
            _ => "Idle",
        };
        let eye = format!("{} x {} per eye, {:.0} Hz", device.eye_width, device.eye_height, device.default_refresh);
        for (a, b) in [("Session", state), ("Device", device.name.as_str()), ("Display", eye.as_str())] {
            ui.text(Rect::new(x, y, 80.0, 16.0), a, Font::Small, TEXT2);
            ui.text_in(Rect::new(x + 80.0, y, w - 80.0, 16.0), b, Font::Small, TEXT, Align::Right);
            y += 24.0;
        }
        ui.fill(Rect::new(x, y, w, 1.0), 0.0, LINE);
        y += 11.0;
        ui.text(Rect::new(x, y, w, 18.0), "System OpenXR runtime", Font::Strong, TEXT);
        y += 20.0;
        ui.text(Rect::new(x, y, w, 16.0), "Applies to every OpenXR app started from now on.", Font::Small, TEXT2);
        y += 24.0;
        if pop.runtimes.is_empty() {
            ui.text(Rect::new(x, y, w, 18.0), "No runtimes found.", Font::Body, TEXT2);
            y += 26.0;
        }
        for (i, e) in pop.runtimes.iter().enumerate() {
            let row = Rect::new(x - 4.0, y, w + 8.0, 46.0);
            let rid = id.with(100 + i);
            let resp = ui.hit(rid, row);
            let hover = ui.ease(rid, 0, if resp.hover || pop.ask == Some(i) { 1.0 } else { 0.0 });
            ui.fill(row, 12.0, HOVER.faded(hover));
            let active_w = if e.active { ui.width("Active", Font::SmallStrong) + 10.0 } else { 0.0 };
            let tw = row.w - 20.0 - active_w;
            ui.text(Rect::new(row.x + 10.0, y + 6.0, tw, 18.0), &e.name, Font::Strong, TEXT);
            let path = ui.path_end(&e.manifest, Font::Mono, tw);
            ui.text(Rect::new(row.x + 10.0, y + 25.0, tw, 15.0), &path, Font::Mono, TEXT2);
            ui.tip(resp, row, &e.manifest);
            if e.active {
                let r = Rect::new(row.x, y, row.w - 10.0, row.h);
                ui.text_in(r, "Active", Font::SmallStrong, ICE, Align::Right);
            }
            if resp.clicked {
                pop.ask = (!e.active).then_some(i);
            }
            y += 48.0;
        }
        y += 4.0;
        if let Some(e) = pop.ask.and_then(|i| pop.runtimes.get(i)) {
            let text = format!(
                "Make {} the runtime for every OpenXR app on this PC? Windows will ask for permission. Apps already running keep theirs.",
                e.name
            );
            let th = ui.height(&text, Font::Body, w - 24.0);
            let card = Rect::new(x, y, w, 12.0 + th + 10.0 + 32.0 + 12.0);
            ui.card(card, AMBER.alpha(0.10), AMBER.alpha(0.35));
            ui.wrapped(Rect::new(x + 12.0, y + 12.0, w - 24.0, th), &text, Font::Body, TEXT);
            let by = card.bottom() - 44.0;
            let bw = ui.button_w(false, "Switch runtime", 32.0);
            let go = Rect::new(card.right() - 12.0 - bw, by, bw, 32.0);
            let cw = ui.button_w(false, "Cancel", 32.0);
            let no = Rect::new(go.x - 8.0 - cw, by, cw, 32.0);
            if ui.button(id.with(1), no, None, "Cancel", Look::Plain, true).clicked {
                pop.ask = None;
            }
            let manifest = e_manifest(&pop.runtimes, pop.ask);
            if ui.button(id.with(2), go, None, "Switch runtime", Look::Amber, !now.switching).clicked {
                self.switch = manifest;
                pop.ask = None;
            }
            y = card.bottom() + 10.0;
        }
        if now.switching {
            ui.text(Rect::new(x, y, w, 18.0), "Waiting for Windows' permission\u{2026}", Font::Body, AMBER);
            y += 26.0;
        }
        if ui.button(id.with(3), Rect::new(x, y, w, 32.0), None, "Open log file", Look::Plain, true).clicked {
            open(crate::log::path(), false);
        }
        y += 32.0 + 14.0;
        ui.set_tall(id, y - r.y);
    }

    /// What asks for everything: the shortcuts, ending the session.
    fn sheets(&mut self, ui: &mut Ui) {
        let (w, h) = ui.size;
        let all = Rect::new(0.0, 0.0, w, h);
        if self.closing {
            ui.fill(all, 0.0, VEIL);
            ui.zone(all);
            let id = Id::of("closing");
            let recording = crate::record::on();
            let text = format!(
                "Closing the headset ends the XR session of {}.{}",
                self.app(),
                if recording { " The recording in progress is saved first." } else { "" }
            );
            let sw = 420.0f32.min(w - 32.0);
            let th = ui.height(&text, Font::Body, sw - 44.0);
            let come = ui.arrive(id, 0.0, 1.0);
            let r = all.middle(sw, 22.0 + 30.0 + 12.0 + th + 14.0 + 20.0 + 18.0 + 36.0 + 22.0).shifted(0.0, (1.0 - come) * 10.0);
            ui.glass(r, R_SHEET, SHEET, true);
            let (x, iw) = (r.x + 22.0, r.w - 44.0);
            let mut y = r.y + 22.0;
            ui.text(Rect::new(x, y, iw, 30.0), "End this session?", Font::Title, TEXT);
            y += 42.0;
            ui.wrapped(Rect::new(x, y, iw, th), &text, Font::Body, TEXT2);
            y += th + 14.0;
            let label = "Do not ask again";
            let cw = ui.width(label, Font::Body) + 28.0;
            if ui.checkbox(id.with(1), Rect::new(x, y, cw, 20.0), self.never_ask, label).clicked {
                self.never_ask = !self.never_ask;
            }
            let by = r.bottom() - 22.0 - 36.0;
            let gw = ui.button_w(false, "End session", 36.0);
            let go = Rect::new(r.right() - 22.0 - gw, by, gw, 36.0);
            let nw = ui.button_w(false, "Cancel", 36.0);
            let no = Rect::new(go.x - 8.0 - nw, by, nw, 36.0);
            if ui.button(id.with(2), no, None, "Cancel", Look::Plain, true).clicked {
                self.closing = false;
            }
            let enter = !ui.st.keyboard && ui.input.keys.contains(&(Key::Enter, Mods::default()));
            if ui.button(id.with(3), go, None, "End session", Look::Danger, true).clicked || enter {
                self.closing = false;
                self.set.ask_close &= !self.never_ask;
                unsafe { crate::window::end_session(self.hwnd) };
            }
        } else if self.help {
            if ui.shortcuts(Id::of("shortcuts"), &crate::shortcuts::KEYS) {
                self.help = false;
            }
        }
    }
}

fn e_manifest(list: &[RuntimeEntry], ask: Option<usize>) -> Option<String> {
    ask.and_then(|i| list.get(i)).map(|e| e.manifest.clone())
}

/// A toggle in the bar; off limits, it still says why.
#[allow(clippy::too_many_arguments)]
fn tool(ui: &mut Ui, name: &str, r: Rect, icon: Icon, label: &str, on: bool, enabled: bool, tip: &str) -> bool {
    let id = Id::of(name);
    let resp = ui.button(id, r, Some(icon), label, if on { Look::On } else { Look::Bare }, enabled);
    if enabled {
        ui.tip(resp, r, tip);
    } else {
        let resp = ui.hit(id.with(1), r);
        ui.tip(resp, r, tip);
    }
    resp.clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_keeps_its_shape() {
        let r = fit(Rect::new(0.0, 0.0, 1000.0, 500.0), 1.0);
        assert_eq!(r, Rect::new(250.0, 0.0, 500.0, 500.0));
        let r = fit(Rect::new(10.0, 10.0, 400.0, 400.0), 2.0);
        assert_eq!(r, Rect::new(10.0, 110.0, 400.0, 200.0));
        assert_eq!(clock(75), "01:15");
    }
}
