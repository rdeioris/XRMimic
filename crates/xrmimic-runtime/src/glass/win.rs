//! The interface's Windows side: Explorer and the Recycle Bin, and the old
//! Direct3D 11 window (XRMIMIC_WINDOW=d3d11): its window procedure's
//! messages turned into the interface's input, and its renderer.

use super::*;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use xrmimic_ui::win;

/// The Direct3D 11 window takes the interface: its messages are the input.
pub fn adopt(hwnd: HWND) {
    host(|h| {
        h.win32 = hwnd.0 as isize;
        h.events.win = Some(win::Events::default());
    });
}

/// This window has the glass interface.
pub fn is(hwnd: HWND) -> bool {
    host(|h| h.win32 != 0 && h.win32 == hwnd.0 as isize).unwrap_or(false)
}

/// WM_MOUSELEAVE.
const MOUSE_LEAVE: u32 = 0x02A3;

/// The Direct3D 11 window's messages.
fn events(h: &mut Host) -> &mut win::Events {
    h.events.win.get_or_insert_with(Default::default)
}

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
                host(|h| {
                    let scale = h.scale;
                    events(h).mouse(hwnd, msg, wp, lp, scale)
                });
            }
            None
        }
        MOUSE_LEAVE => {
            host(|h| {
                let scale = h.scale;
                events(h).mouse(hwnd, msg, wp, lp, scale)
            });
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
                let scale = h.scale;
                events(h).mouse(hwnd, msg, wp, lp, scale);
                h.grabbed = over && msg == WM_LBUTTONDOWN;
            });
            if over { done } else { None }
        }
        WM_LBUTTONUP => {
            let grabbed = host(|h| {
                let scale = h.scale;
                events(h).mouse(hwnd, msg, wp, lp, scale);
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
                events(h).lose();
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
                    let scale = h.scale;
                    let e = events(h);
                    e.input.mouse = Some(p);
                    e.mouse(hwnd, msg, wp, lp, scale);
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
                    events(h).key(vk.0 as u32);
                    true
                }
                // Recording works whatever has the keys.
                VK_F9 => false,
                _ if h.typing || h.modal => {
                    events(h).key(vk.0 as u32);
                    true
                }
                VK_ESCAPE if h.pop || h.keyboard => {
                    events(h).key(vk.0 as u32);
                    true
                }
                VK_TAB | VK_RETURN | VK_SPACE | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if h.keyboard => {
                    events(h).key(vk.0 as u32);
                    true
                }
                _ => false,
            })?;
            ours.then_some(LRESULT(0))
        }
        WM_CHAR => {
            host(|h| {
                if h.typing {
                    events(h).char(wp.0 as u32);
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
            crate::winloop::os::min_max(&mut *(lp.0 as *mut MINMAXINFO), SMALLEST, scale);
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

/// Open a file or folder as Explorer would.
pub fn open(what: std::path::PathBuf, show: bool) {
    use windows::core::HSTRING;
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
