//! What compushady's window lacks, on Linux: little. The window system places
//! the window and keeps its size; X11 and Wayland windows cannot be hidden
//! from here (the headset has no window at all with XRMIMIC_HIDDEN=1).

use crate::xlog;
use compushady::utils::window::Window;

/// How the session's window opens.
pub struct Opening {
    /// Its size, in logical pixels.
    pub logical: (f32, f32),
    #[allow(dead_code)]
    pub smallest: Option<(f32, f32)>,
    #[allow(dead_code)]
    pub seen: bool,
    #[allow(dead_code)]
    pub posed: bool,
    #[allow(dead_code)]
    pub hidden: bool,
    #[allow(dead_code)]
    pub maximized: bool,
    #[allow(dead_code)]
    pub dark: bool,
}

/// The window's native handle: none here.
pub fn hwnd(_w: &Window) -> isize {
    0
}

/// The window made (at `logical` physical pixels): its size at its scale.
pub fn open(w: &Window, o: Opening) {
    let scale = w.scale_factor() as f32;
    if (scale - 1.0).abs() > 0.01 {
        w.set_size((o.logical.0 * scale).round() as u32, (o.logical.1 * scale).round() as u32);
    }
}

/// (maximized, minimized): not known here.
pub fn state(_hwnd: isize) -> (bool, bool) {
    (false, false)
}

/// The window stays (the runtime closes it once the session ends).
pub fn hide(_hwnd: isize) {}

/// A window that is never shown: no window at all here (crate::ui).
pub fn hidden() -> bool {
    false
}

pub fn dpi_aware() {}

/// The window system, for the log.
pub fn system() -> &'static str {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        "Wayland"
    } else {
        "X11"
    }
}

/// The thread runs this library's code until the process ends: the library
/// must stay loaded (the OpenXR loader unloads runtimes it no longer uses).
pub fn pin() {
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(pin as *const libc::c_void, &mut info) == 0 || info.dli_fname.is_null() {
            return;
        }
        // Built into a program (tests, examples): nothing unloads it.
        let path = std::path::PathBuf::from(std::ffi::OsStr::from_encoded_bytes_unchecked(std::ffi::CStr::from_ptr(info.dli_fname).to_bytes()));
        if std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()) == path.canonicalize().ok() {
            return;
        }
        if libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_NOLOAD | libc::RTLD_NODELETE).is_null() {
            xlog!("the runtime could not keep itself loaded: its window thread may outlive it");
        }
    }
}
