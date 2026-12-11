//! The interface kit in a window of its own, drawn with compushady: the
//! demo page, live (hover, click, type). With `--snapshot <png>` it draws a
//! few frames, saves the last and exits; with `--hidden` the window is not
//! shown.
//!
//! cargo run -p xrmimic-ui --features app --example demo [-- --snapshot out.png]

mod page;

use compushady::utils::window::{App, WindowDesc};
use compushady::*;
use xrmimic_ui::app::Events;
use xrmimic_ui::gpu::{Renderer, FORMAT};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let snapshot = args.iter().position(|a| a == "--snapshot").and_then(|i| args.get(i + 1)).cloned();
    let hidden = args.iter().any(|a| a == "--hidden");
    let device = Device::best(BackendKind::platform_default())?;
    println!("on {} ({:?})", device.info().name, device.backend());
    let mut app = App::new()?;
    let scale: f32 = std::env::var("XRMIMIC_TEST_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.5);
    let size = ((page::SIZE.0 * scale) as u32, (page::SIZE.1 * scale) as u32);
    let id = app.create_window(
        &device,
        &WindowDesc { title: "Vetro on compushady".into(), width: size.0, height: size.1, format: FORMAT, visible: !hidden, ..Default::default() },
    )?;
    let mut renderer = Renderer::new(&device)?;
    let mut page = page::Page::new();
    let mut events = Events::default();
    let mut canvas: Option<Texture> = None;
    let started = std::time::Instant::now();
    let mut frames = 0;
    while app.poll()? {
        let Some(w) = app.window(id).filter(|w| w.is_open()) else { break };
        let (pw, ph) = w.size();
        if pw == 0 || ph == 0 {
            continue;
        }
        let k = (pw as f32 / page::SIZE.0).min(ph as f32 / page::SIZE.1);
        let input = events.frame(w.input(), k);
        if canvas.as_ref().is_none_or(|c| c.info().texture.is_some_and(|t| (t.width, t.height) != (pw, ph))) {
            canvas = Some(device.create_texture(TextureDesc::d2(pw, ph, FORMAT))?);
        }
        let canvas = canvas.as_ref().unwrap();
        let mut st = std::mem::take(&mut page.st);
        let time = started.elapsed().as_secs_f64();
        let mut ui = xrmimic_ui::Ui::new(&mut st, input, &mut renderer.text, page::SIZE, page::LAYERS, time);
        page.build(&mut ui);
        let layers = ui.finish(page::SHEET_LAYER).layers;
        page.st = st;

        renderer.begin(canvas, k)?;
        let mut list = device.create_command_list()?;
        let p = page::picture();
        let px = xrmimic_ui::Rect::new((p.x * k).round(), (p.y * k).round(), (p.w * k).round(), (p.h * k).round());
        renderer.backdrop(&mut list)?;
        renderer.layer(&mut list, &layers[page::PICTURE], false)?;
        renderer.scene(&mut list, px, 1.0)?;
        for l in &layers[page::PAGE..] {
            renderer.layer(&mut list, l, true)?;
        }
        device.submit(list)?.wait()?;
        w.present(canvas, 0, 0)?;
        frames += 1;
        if let Some(out) = &snapshot {
            if frames == 3 {
                let rb = device.create_buffer(BufferDesc { size: canvas.size(), heap_type: HeapType::Readback, ..Default::default() })?;
                canvas.copy_to(&rb, &CopyRegion::default())?;
                let bgra = rb.readback2d(canvas.row_pitch(), pw, ph, 4)?;
                let rgba: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
                let f = std::io::BufWriter::new(std::fs::File::create(out).map_err(|e| Error::Value(e.to_string()))?);
                let mut e = png::Encoder::new(f, pw, ph);
                e.set_color(png::ColorType::Rgba);
                e.set_depth(png::BitDepth::Eight);
                e.write_header().and_then(|mut w| w.write_image_data(&rgba)).map_err(|e| Error::Value(e.to_string()))?;
                println!("{out}");
                break;
            }
        }
    }
    Ok(())
}
