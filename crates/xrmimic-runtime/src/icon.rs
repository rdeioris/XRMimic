//! XRMimic's icon for its windows, from `assets/xrmimic.ico` built into the
//! binary (the runtime is a DLL, so there is no resource of its own to load).

use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, HICON, LR_DEFAULTCOLOR};

static ICO: &[u8] = include_bytes!("../../../assets/xrmimic.ico");

/// The icon nearest `size` pixels (at least that big when there is one),
/// or None if Windows refuses it.
pub fn load(size: u32) -> Option<HICON> {
    let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let e = &ICO[6 + 16 * i..22 + 16 * i];
        let w = if e[0] == 0 { 256 } else { e[0] as u32 };
        let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let data = ICO.get(off..off + len)?;
        // Prefer the smallest one at least `size`; else the biggest.
        let better = match best {
            None => true,
            Some((bw, _)) => (w >= size && (bw < size || w < bw)) || (bw < size && w > bw),
        };
        if better {
            best = Some((w, data));
        }
    }
    let (w, data) = best?;
    let _ = w;
    unsafe { CreateIconFromResourceEx(data, true, 0x0003_0000, size as i32, size as i32, LR_DEFAULTCOLOR).ok() }
}
