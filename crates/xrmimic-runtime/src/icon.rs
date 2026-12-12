//! XRMimic's icon for its windows, from `assets/xrmimic.ico` built into the
//! binary (the runtime is a library, so there is no resource of its own to
//! load). Its pictures are PNGs.

static ICO: &[u8] = include_bytes!("../../../assets/xrmimic.ico");

/// The picture nearest `size` pixels (at least that big when there is one):
/// its width and its bytes.
fn entry(size: u32) -> Option<(u32, &'static [u8])> {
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
    best
}

/// The icon nearest `size` pixels as RGBA8 rows: (pixels, width, height).
pub fn rgba(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let (_, data) = entry(size)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((rgba, info.width, info.height))
}

/// The icon nearest `size` pixels as a Windows icon (the selector's window
/// class), or None if Windows refuses it.
#[cfg(windows)]
pub fn load(size: u32) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, LR_DEFAULTCOLOR};
    let (_, data) = entry(size)?;
    unsafe { CreateIconFromResourceEx(data, true, 0x0003_0000, size as i32, size as i32, LR_DEFAULTCOLOR).ok() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_decodes() {
        let (px, w, h) = super::rgba(64).expect("the 64 px icon");
        assert_eq!((w, h, px.len()), (64, 64, 64 * 64 * 4));
        assert!(px.chunks(4).any(|p| p[3] == 255), "something opaque");
    }
}
