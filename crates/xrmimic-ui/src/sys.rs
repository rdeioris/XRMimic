//! Windows' settings the interface follows, and the dark title bar of the
//! windows it is in.

use crate::theme;
use windows::core::{w, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A dark title bar in the ground's colour (Windows 11; 10 makes it dark grey).
pub fn dark_title(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::*;
    unsafe {
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
        let [r, g, b, _] = theme::SPACE.0.map(|v| (v * 255.0).round() as u32);
        let c = COLORREF(r | g << 8 | b << 16);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &c as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &c as *const _ as *const _, 4);
    }
}

/// Windows' "Animation effects" is off.
pub fn still() -> bool {
    let mut on = BOOL(1);
    let r = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    r.is_ok() && !on.as_bool()
}

/// Windows' "Transparency effects" is off (tests: XRMIMIC_TEST_OPAQUE says).
pub fn opaque() -> bool {
    use windows::Win32::System::Registry::*;
    if let Some(v) = std::env::var_os("XRMIMIC_TEST_OPAQUE") {
        return v != "0";
    }
    let (mut v, mut n) = (1u32, 4u32);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut _),
            Some(&mut n),
        )
    };
    r == ERROR_SUCCESS && v == 0
}
