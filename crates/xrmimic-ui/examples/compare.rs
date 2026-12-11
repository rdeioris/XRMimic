//! The same page drawn by the Direct3D 11 renderer (win) and the compushady
//! one (gpu), off-screen, and how far apart they are: shapes alone, then
//! everything. Writes old.png, new.png and diff.png (in the folder given, or
//! the current one) and the text's measures from both.
//!
//! cargo run -p xrmimic-ui --example compare -- [folder] [scale]

#[cfg(windows)]
mod page;

#[cfg(not(windows))]
fn main() {
    eprintln!("the Direct3D 11 renderer is for Windows");
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(args.get(1).cloned().unwrap_or_else(|| ".".into()));
    let scale: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.5);
    std::fs::create_dir_all(&dir).unwrap();
    let size = ((page::SIZE.0 * scale) as u32, (page::SIZE.1 * scale) as u32);

    let mut old = old::Old::new(size);
    let new_dev = compushady::Device::best(compushady::BackendKind::D3D12).expect("no D3D12");
    let mut new = xrmimic_ui::gpu::Renderer::new(&new_dev).expect("the compushady renderer");

    // The text's measures.
    let mut worst: f32 = 0.0;
    for font in [xrmimic_ui::Font::Body, xrmimic_ui::Font::Strong, xrmimic_ui::Font::Small, xrmimic_ui::Font::Title, xrmimic_ui::Font::Mono] {
        for s in ["Headset", "User presence", "Every setting of the simulated device", "C:\\Users\\x\\file.json", "Wi"] {
            use xrmimic_ui::Measure;
            let a = old.renderer.text.text(s, font, None);
            let b = new.text.text(s, font, None);
            worst = worst.max((a.0 - b.0).abs() / a.0.max(1.0));
            println!("{font:?} {s:?}: DirectWrite {:.2} x {:.2}, swash {:.2} x {:.2}", a.0, a.1, b.0, b.1);
        }
    }
    println!("widths differ by at most {:.2}%", worst * 100.0);

    for (name, shapes_only) in [("shapes", true), ("all", false)] {
        let mut a = page::Page::new();
        let mut pb = Vec::new();
        // Two frames: the second's ground has the picture's light in it.
        for f in 0..2 {
            let mut layers = page::frame(&mut a, &mut old.renderer.text, f as f64);
            if shapes_only {
                layers.iter_mut().for_each(|l| l.ink.clear());
            }
            old.draw(&layers, scale);
            pb = new_frame(&new_dev, &mut new, size, &layers, scale);
        }
        let pa = old.read();
        let (mut sum, mut most, mut off) = (0u64, 0u8, 0usize);
        let mut diff = vec![0u8; pa.len()];
        for i in (0..pa.len()).step_by(4) {
            let d = (0..3).map(|c| pa[i + c].abs_diff(pb[i + c])).max().unwrap();
            sum += d as u64;
            most = most.max(d);
            if d > 8 {
                off += 1;
            }
            let v = (d as u32 * 8).min(255) as u8;
            diff[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
        let n = pa.len() / 4;
        println!(
            "{name}: mean difference {:.3}/255, most {most}/255, {:.3}% of pixels off by more than 8",
            sum as f64 / n as f64,
            off as f64 * 100.0 / n as f64
        );
        save(&dir.join(format!("{name}-old.png")), size, &pa);
        save(&dir.join(format!("{name}-new.png")), size, &pb);
        save(&dir.join(format!("{name}-diff.png")), size, &diff);
    }
}

/// One frame with the compushady renderer: RGBA bytes.
#[cfg(windows)]
fn new_frame(device: &compushady::Device, r: &mut xrmimic_ui::gpu::Renderer, size: (u32, u32), layers: &[xrmimic_ui::Layer], scale: f32) -> Vec<u8> {
    use compushady::*;
    thread_local! {
        static CANVAS: std::cell::RefCell<Option<Texture>> = const { std::cell::RefCell::new(None) };
    }
    let canvas = CANVAS.with(|c| {
        c.borrow_mut()
            .get_or_insert_with(|| device.create_texture(TextureDesc::d2(size.0, size.1, xrmimic_ui::gpu::FORMAT)).unwrap())
            .clone()
    });
    r.begin(&canvas, scale).unwrap();
    let mut list = device.create_command_list().unwrap();
    let p = page::picture();
    let k = scale;
    let px = xrmimic_ui::Rect::new((p.x * k).round(), (p.y * k).round(), (p.w * k).round(), (p.h * k).round());
    r.backdrop(&mut list).unwrap();
    r.layer(&mut list, &layers[page::PICTURE], false).unwrap();
    r.scene(&mut list, px, 1.0).unwrap();
    for l in &layers[page::PAGE..] {
        r.layer(&mut list, l, true).unwrap();
    }
    device.submit(list).unwrap().wait().unwrap();
    let rb = device.create_buffer(BufferDesc { size: canvas.size(), heap_type: HeapType::Readback, ..Default::default() }).unwrap();
    canvas.copy_to(&rb, &CopyRegion::default()).unwrap();
    let bgra = rb.readback2d(canvas.row_pitch(), size.0, size.1, 4).unwrap();
    bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect()
}

#[cfg(windows)]
fn save(path: &std::path::Path, size: (u32, u32), rgba: &[u8]) {
    let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut e = png::Encoder::new(f, size.0, size.1);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// The Direct3D 11 renderer, off-screen.
#[cfg(windows)]
mod old {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    pub struct Old {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        tex: ID3D11Texture2D,
        rtv: ID3D11RenderTargetView,
        staging: ID3D11Texture2D,
        size: (u32, u32),
        pub renderer: xrmimic_ui::win::Renderer,
    }

    impl Old {
        pub fn new(size: (u32, u32)) -> Old {
            unsafe {
                let (mut device, mut context) = (None, None);
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .unwrap();
                let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), context.unwrap());
                let mut desc = D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    ..Default::default()
                };
                let mut tex = None;
                device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
                let tex = tex.unwrap();
                let mut rtv = None;
                device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).unwrap();
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                let mut staging = None;
                device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
                let renderer = xrmimic_ui::win::Renderer::new(&device).unwrap();
                Old { device, context, tex, rtv: rtv.unwrap(), staging: staging.unwrap(), size, renderer }
            }
        }

        pub fn draw(&mut self, layers: &[xrmimic_ui::Layer], scale: f32) {
            let _ = &self.device;
            let r = &mut self.renderer;
            r.begin(&self.tex, scale).unwrap();
            r.backdrop(&self.rtv);
            r.layer(&self.tex, &self.rtv, &layers[super::page::PICTURE], false);
            let p = super::page::picture();
            let k = scale;
            let px = xrmimic_ui::Rect::new((p.x * k).round(), (p.y * k).round(), (p.w * k).round(), (p.h * k).round());
            r.scene(&self.tex, px, 1.0);
            for l in &layers[super::page::PAGE..] {
                r.layer(&self.tex, &self.rtv, l, true);
            }
        }

        /// RGBA bytes of what was drawn last.
        pub fn read(&mut self) -> Vec<u8> {
            unsafe {
                self.context.CopyResource(&self.staging, &self.tex);
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
                let mut out = Vec::with_capacity((self.size.0 * self.size.1 * 4) as usize);
                for y in 0..self.size.1 {
                    let row = std::slice::from_raw_parts((m.pData as *const u8).add((y * m.RowPitch) as usize), (self.size.0 * 4) as usize);
                    out.extend(row.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]));
                }
                self.context.Unmap(&self.staging, 0);
                out
            }
        }
    }
}
