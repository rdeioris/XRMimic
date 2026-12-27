//! What compushady's window lacks, on Windows, from its native handle: its
//! place and size on a monitor, its smallest size, being shown without
//! taking the focus (or off the screen, for tests), maximized, hidden, above
//! the others.

use crate::xlog;
use compushady::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use compushady::utils::window::Window;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

/// How the session's window opens.
pub struct Opening {
    /// Its size, in logical pixels.
    pub logical: (f32, f32),
    /// The smallest it gets, in logical pixels.
    pub smallest: Option<(f32, f32)>,
    /// It goes on the screen: all of it, fitting it.
    pub seen: bool,
    /// Tests: photographed off the screen.
    pub posed: bool,
    /// XRMIMIC_HIDDEN: never shown.
    pub hidden: bool,
    pub maximized: bool,
    /// The glass interface's dark title bar.
    pub dark: bool,
}

/// The window's native handle (HWND), or 0.
pub fn hwnd(w: &Window) -> isize {
    match w.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// The window made, not shown yet: its look, size and place, then shown.
pub fn open(w: &Window, o: Opening) {
    let hwnd = hwnd(w);
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as _);
    unsafe {
        if o.dark {
            xrmimic_ui::sys::dark_title(h);
        }
        if let Some(s) = o.smallest {
            let packed = (s.0.round() as u32 as usize) | ((s.1.round() as u32 as usize) << 32);
            if !SetWindowSubclass(h, Some(subclass), 1, packed).as_bool() {
                xlog!("the window's smallest size could not be set");
            }
        }
        place(hwnd, o.logical, o.seen);
        if o.posed {
            let _ = SetWindowPos(h, None, -9000, -3000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        } else if !o.hidden {
            // Not taking the focus: it may start behind the window in use.
            // (Maximizing always takes it: given back.)
            let before = GetForegroundWindow();
            let _ = ShowWindow(h, if o.maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNOACTIVATE });
            if o.maximized && !before.is_invalid() {
                let _ = SetForegroundWindow(before);
            }
            // XRMIMIC_TOPMOST=1: keep the window above the others.
            if std::env::var_os("XRMIMIC_TOPMOST").is_some_and(|v| v != "0") {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

/// The smallest size (`smallest`, logical pixels, in the subclass's data).
unsafe extern "system" fn subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    match msg {
        WM_GETMINMAXINFO => {
            let r = DefSubclassProc(hwnd, msg, wp, lp);
            let smallest = ((data & 0xffff_ffff) as f32, (data >> 32) as f32);
            min_max(&mut *(lp.0 as *mut MINMAXINFO), smallest, GetDpiForWindow(hwnd) as f32 / 96.0);
            r
        }
        WM_NCDESTROY => {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass), id);
            DefSubclassProc(hwnd, msg, wp, lp)
        }
        _ => DefSubclassProc(hwnd, msg, wp, lp),
    }
}

/// The window's track sizes: at least `smallest` (logical pixels at
/// `scale`); photographs may be larger than the screen.
pub fn min_max(m: &mut MINMAXINFO, smallest: (f32, f32), scale: f32) {
    m.ptMinTrackSize = POINT { x: (smallest.0 * scale) as i32, y: (smallest.1 * scale) as i32 };
    m.ptMaxTrackSize = POINT { x: 16384, y: 16384 };
}

/// Give the window a client area of `logical` pixels at its scale (tests:
/// XRMIMIC_TEST_SCALE). `seen`: it goes on the screen, made to fit there,
/// all of it (else it stays where it is).
pub fn place(hwnd: isize, logical: (f32, f32), seen: bool) {
    let h = HWND(hwnd as _);
    unsafe {
        let fixed: Option<f32> = std::env::var("XRMIMIC_TEST_SCALE").ok().and_then(|v| v.parse().ok());
        let dpi = GetDpiForWindow(h);
        let scale = fixed.unwrap_or(dpi as f32 / 96.0).max(0.5);
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY);
        let fits = seen && GetMonitorInfoW(monitor, &mut m).as_bool();
        let work = m.rcWork;
        let (mut w, mut hh) = logical;
        if fits {
            w = w.min((work.right - work.left) as f32 / scale * 0.96);
            hh = hh.min((work.bottom - work.top) as f32 / scale * 0.92);
        }
        let mut r = RECT { left: 0, top: 0, right: (w * scale).round() as i32, bottom: (hh * scale).round() as i32 };
        let style = WINDOW_STYLE(GetWindowLongW(h, GWL_STYLE) as u32);
        let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi);
        let (w, hh) = (r.right - r.left, r.bottom - r.top);
        let _ = SetWindowPos(h, None, 0, 0, w, hh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        // All of it on the screen.
        let mut at = RECT::default();
        if fits && GetWindowRect(h, &mut at).is_ok() {
            let x = at.left.min(work.right - w).max(work.left);
            let y = at.top.min(work.bottom - hh).max(work.top);
            if (x, y) != (at.left, at.top) {
                let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
}

/// (maximized, minimized).
pub fn state(hwnd: isize) -> (bool, bool) {
    if hwnd == 0 {
        return (false, false);
    }
    let h = HWND(hwnd as _);
    unsafe { (IsZoomed(h).as_bool(), IsIconic(h).as_bool()) }
}

/// Off the screen (the session ended from the window; between sessions).
pub fn hide(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            let _ = ShowWindow(HWND(hwnd as _), SW_HIDE);
        }
    }
}

/// XRMIMIC_HIDDEN=1: the window is never shown (its frames, and so the
/// control API's pictures, go on).
pub fn hidden() -> bool {
    std::env::var_os("XRMIMIC_HIDDEN").is_some_and(|v| v != "0")
}

/// Before the window is made: its own pixels, sharp on any screen.
pub fn dpi_aware() {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// The window system, for the log.
pub fn system() -> &'static str {
    "Win32"
}

/// The window thread runs this library's code until the process ends: the
/// library stays loaded (the OpenXR loader unloads runtimes it no longer
/// uses; an app may load it again, and finds this one).
pub fn pin() {
    let mut module = HMODULE::default();
    let pinned = unsafe {
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, PCWSTR(pin as *const u16), &mut module)
    };
    if pinned.is_err() {
        xlog!("the runtime could not keep itself loaded: its window thread may outlive it");
    }
}
