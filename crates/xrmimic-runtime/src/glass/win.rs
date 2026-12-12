//! The interface's Win32 side: the window procedure's messages turned into
//! the interface's input, the window's size, place and look, the clipboard,
//! Explorer, and the Direct3D 11 renderer of the old window.

use super::*;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use xrmimic_ui::win;

pub type Handle = HWND;
pub type Events = win::Events;
pub type Result<T> = windows::core::Result<T>;

/// This window has the glass interface.
pub fn is(hwnd: HWND) -> bool {
    host(|h| h.handle == hwnd).unwrap_or(false)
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

/// Before the window is made: its own pixels, sharp on any screen.
pub unsafe fn dpi_aware() {
    let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
}

/// The window's look: a dark title bar.
pub unsafe fn dress(hwnd: HWND) {
    win::dark_title(hwnd);
}

/// Pixels in a logical one, as Windows says for the window's screen.
pub unsafe fn scale(hwnd: HWND) -> f32 {
    (GetDpiForWindow(hwnd) as f32 / 96.0).max(0.5)
}

/// The Input tab of the plain controls shares the session too.
pub fn share(shared: &Arc<Shared>) {
    crate::inputtab::share(shared.clone());
}

pub fn still() -> bool {
    win::still()
}

pub fn opaque() -> bool {
    win::opaque()
}

pub fn paste(hwnd: HWND) -> Option<String> {
    win::paste(hwnd)
}

pub fn copy(hwnd: HWND, text: &str) {
    win::copy(hwnd, text)
}

/// The window's client area, in pixels.
pub fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    (r.right, r.bottom)
}

pub fn zoomed(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

pub fn iconic(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd).as_bool() }
}

pub fn toggle_presence() {
    crate::window::toggle_presence();
}

pub fn switch_hand() {
    crate::window::switch_hand();
}

pub fn end_session(hwnd: HWND) {
    unsafe { crate::window::end_session(hwnd) };
}

/// Open a file or folder as Explorer would.
pub fn open(what: std::path::PathBuf, show: bool) {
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

/// Move a file to the Recycle Bin.
pub fn recycle(path: std::path::PathBuf) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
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

impl Glass {
    /// Give the window its size: the one it had, or one that fits the screen.
    /// `seen`: it goes on the screen (else it stays where it is).
    pub unsafe fn place(&self, seen: bool) {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(self.handle, MONITOR_DEFAULTTOPRIMARY);
        let fits = seen && GetMonitorInfoW(monitor, &mut m).as_bool();
        let work = m.rcWork;
        let (mut w, mut h) = self.model.set.size.filter(|_| !posed()).unwrap_or((1440.0, 868.0));
        if fits {
            w = w.min((work.right - work.left) as f32 / self.scale * 0.96);
            h = h.min((work.bottom - work.top) as f32 / self.scale * 0.92);
        }
        let (w, h) = (w.max(SMALLEST.0), h.max(SMALLEST.1));
        let mut r = RECT { left: 0, top: 0, right: (w * self.scale) as i32, bottom: (h * self.scale) as i32 };
        let style = WINDOW_STYLE(GetWindowLongW(self.handle, GWL_STYLE) as u32);
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), GetDpiForWindow(self.handle));
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let _ = SetWindowPos(self.handle, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        // All of it on the screen.
        let mut at = RECT::default();
        if fits && GetWindowRect(self.handle, &mut at).is_ok() {
            let x = at.left.min(work.right - w).max(work.left);
            let y = at.top.min(work.bottom - h).max(work.top);
            if (x, y) != (at.left, at.top) {
                let _ = SetWindowPos(self.handle, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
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
}
