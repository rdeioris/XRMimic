//! Drawing the interface with compushady (D3D12 on Windows, Vulkan on Linux):
//! shapes and glass in one shader, text and icons from a coverage atlas, and
//! the window's ground. Everything is recorded into the caller's command list,
//! so the interface goes in the same submission as whatever is under it.
//!
//! A frame: [`Renderer::begin`] with the target (a texture of [`FORMAT`] the
//! size of the window), then [`backdrop`](Renderer::backdrop),
//! [`scene`](Renderer::scene) and [`layer`](Renderer::layer) in the order they
//! are to be drawn. The caller submits the list, and waits for it before the
//! next `begin` (the renderer reuses its upload memory).

use crate::draw::{Align, Icon, Ink, Layer, Rect};
use crate::text::{self, Type};
use compushady::*;
use std::collections::HashMap;

mod blobs {
    include!(concat!(env!("OUT_DIR"), "/shaders.rs"));
}

/// What the renderer draws on.
pub const FORMAT: Format = Format::B8G8R8A8_UNORM;
/// The ambient light's picture.
const AMBIENT: (u32, u32) = (96, 54);
const AMBIENT_FORMAT: Format = Format::R16G16B16A16_FLOAT;
const ATLAS: u32 = 1024;
/// Upload memory a frame starts with (it grows).
const STAGING: u64 = 1 << 20;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Push {
    target: [f32; 2],
    amount: f32,
    seed: f32,
    region: [f32; 4],
    base: u32,
    most: f32,
    lod: f32,
    pad: f32,
}

impl Push {
    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self as *const _ as *const u8, std::mem::size_of::<Push>()) }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Inst([[f32; 4]; 10]);

#[repr(C)]
#[derive(Clone, Copy)]
struct InkInst([[f32; 4]; 4]);

fn as_bytes<T: Copy>(v: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

/// One of the embedded shaders, in what the device takes.
fn shader(device: &Device, pair: [(&'static [u8], &'static str); 2]) -> Shader {
    let (dxil, spirv) = (pair[0], pair[1]);
    match device.shader_binary_type() {
        ShaderBinaryType::Dxil => Shader::from(ShaderBlob {
            binary_type: ShaderBinaryType::Dxil,
            code: dxil.0.to_vec(),
            entry_point: Some(dxil.1.into()),
            workgroup_size: [0; 3],
        }),
        _ => Shader::from(ShaderBlob { entry_point: Some(spirv.1.into()), ..ShaderBlob::spirv(spirv.0.to_vec()) }),
    }
}

macro_rules! blob {
    ($dxil:ident, $spv:ident) => {{
        #[cfg(windows)]
        let d = blobs::$dxil;
        #[cfg(not(windows))]
        let d: (&[u8], &str) = (&[], "");
        [d, blobs::$spv]
    }};
}

/// `src * 1 + dst * (1 - src.a)`: what is drawn is premultiplied.
const OVER: BlendState = BlendState {
    color: BlendComponent { src: BlendFactor::One, dst: BlendFactor::OneMinusSrcAlpha, op: BlendOp::Add },
    alpha: BlendComponent { src: BlendFactor::One, dst: BlendFactor::OneMinusSrcAlpha, op: BlendOp::Add },
    write_mask: ColorWrites::ALL,
};
/// `src * src.a + dst * (1 - src.a)`.
const MIX: BlendState = BlendState {
    color: BlendComponent { src: BlendFactor::SrcAlpha, dst: BlendFactor::OneMinusSrcAlpha, op: BlendOp::Add },
    alpha: BlendComponent { src: BlendFactor::One, dst: BlendFactor::OneMinusSrcAlpha, op: BlendOp::Add },
    write_mask: ColorWrites::ALL,
};

/// Where a glyph or an icon is in the atlas, and where it goes from its origin.
#[derive(Clone, Copy)]
struct Slot {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    left: i32,
    top: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    /// face, glyph, size (f32 bits), quarter pixel
    Glyph(u8, u16, u32, u8),
    /// icon, width (f32 bits), quarter pixels across and down
    Icon(Icon, u32, u8, u8),
}

/// Rows of masks in one big single-channel texture.
struct Atlas {
    pixels: Vec<u8>,
    slots: HashMap<Key, Option<Slot>>,
    /// (y, height, x so far) of each row.
    rows: Vec<(u32, u32, u32)>,
    bottom: u32,
    dirty: bool,
    full: bool,
}

impl Atlas {
    fn new() -> Atlas {
        Atlas { pixels: vec![0; (ATLAS * ATLAS) as usize], slots: HashMap::new(), rows: Vec::new(), bottom: 0, dirty: true, full: false }
    }
    fn clear(&mut self) {
        *self = Atlas::new();
    }
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (w1, h1) = (w + 1, h + 1);
        if let Some(r) = self.rows.iter_mut().find(|r| r.1 >= h1 && r.1 <= h1 + h1 / 2 + 2 && r.2 + w1 <= ATLAS) {
            r.2 += w1;
            return Some((r.2 - w1, r.0));
        }
        if self.bottom + h1 > ATLAS || w1 > ATLAS {
            self.full = true;
            return None;
        }
        self.rows.push((self.bottom, h1, w1));
        self.bottom += h1;
        Some((0, self.bottom - h1))
    }
    fn put(&mut self, key: Key, m: Option<text::Mask>) -> Option<Slot> {
        let slot = m.filter(|m| m.width > 0 && m.height > 0).and_then(|m| {
            let (x, y) = self.place(m.width, m.height)?;
            for row in 0..m.height {
                let to = ((y + row) * ATLAS + x) as usize;
                let from = (row * m.width) as usize;
                self.pixels[to..to + m.width as usize].copy_from_slice(&m.data[from..from + m.width as usize]);
            }
            self.dirty = true;
            Some(Slot { x, y, w: m.width, h: m.height, left: m.left, top: m.top })
        });
        if !self.full {
            self.slots.insert(key, slot);
        }
        slot
    }
}

/// What belongs to the target's size.
struct Target {
    canvas: Texture,
    size: (u32, u32),
    scale: f32,
    /// What the window shows so far, an eighth of its size and with mips,
    /// for the glass to blur.
    copy: Texture,
    /// What draws the copy's first level (`first`) from the canvas.
    seen: Rasterizer,
    first: Texture,
    shapes: Rasterizer,
    scene: Rasterizer,
    /// Views of the copy's levels from the second, and what draws each from the one above.
    mips: Vec<(Texture, Rasterizer)>,
}

/// A buffer that grows: its room, in elements.
struct Grown {
    buffer: Buffer,
    room: usize,
}

pub struct Renderer {
    device: Device,
    pub text: Type,
    sampler: Sampler,
    point: Sampler,
    shaders: Shaders,
    insts: Grown,
    inks: Grown,
    ink: Rasterizer,
    atlas: Atlas,
    atlas_tex: Texture,
    atlas_up: Buffer,
    staging: Buffer,
    staging_room: u64,
    staging_at: u64,
    inst_at: usize,
    ink_at: usize,
    ambient: Texture,
    spread_tex: Texture,
    spread: Rasterizer,
    ground: Option<(Texture, Rasterizer)>,
    target: Option<Target>,
    /// The copy shows what the target shows.
    fresh: bool,
    seed: f32,
    /// How DirectWrite's grayscale text is heavier than its coverage.
    pub contrast: f32,
}

struct Shaders {
    shapes: (Shader, Shader),
    ink: (Shader, Shader),
    full: Shader,
    down: Shader,
    seen: Shader,
    scene: Shader,
    spread: Shader,
    ground: Shader,
}

fn structured(device: &Device, n: usize, stride: usize) -> Result<Buffer> {
    device.create_buffer(BufferDesc { size: (n * stride) as u64, stride: stride as u32, ..Default::default() })
}

impl Renderer {
    pub fn new(device: &Device) -> Result<Renderer> {
        let s = Shaders {
            shapes: (shader(device, blob!(SHAPES_VS_DXIL, SHAPES_VS_SPV)), shader(device, blob!(SHAPES_PS_DXIL, SHAPES_PS_SPV))),
            ink: (shader(device, blob!(INK_VS_DXIL, INK_VS_SPV)), shader(device, blob!(INK_PS_DXIL, INK_PS_SPV))),
            full: shader(device, blob!(FULL_VS_FULL_DXIL, FULL_VS_FULL_SPV)),
            down: shader(device, blob!(FULL_PS_DOWN_DXIL, FULL_PS_DOWN_SPV)),
            seen: shader(device, blob!(FULL_PS_SEEN_DXIL, FULL_PS_SEEN_SPV)),
            scene: shader(device, blob!(FULL_PS_SCENE_DXIL, FULL_PS_SCENE_SPV)),
            spread: shader(device, blob!(FULL_PS_SPREAD_DXIL, FULL_PS_SPREAD_SPV)),
            ground: shader(device, blob!(FULL_PS_GROUND_DXIL, FULL_PS_GROUND_SPV)),
        };
        let clamp = |f| SamplerDesc {
            address_mode_u: AddressMode::Clamp,
            address_mode_v: AddressMode::Clamp,
            address_mode_w: AddressMode::Clamp,
            filter_min: f,
            filter_mag: f,
            filter_mip: f,
            lod_max: 1000.0,
            ..Default::default()
        };
        let sampler = device.create_sampler(clamp(Filter::Linear))?;
        let point = device.create_sampler(clamp(Filter::Point))?;
        let atlas_tex = device.create_texture(TextureDesc::d2(ATLAS, ATLAS, Format::R8_UNORM))?;
        let atlas_up = device.create_buffer(BufferDesc { size: atlas_tex.size(), heap_type: HeapType::Upload, ..Default::default() })?;
        let staging = device.create_buffer(BufferDesc { size: STAGING, heap_type: HeapType::Upload, ..Default::default() })?;
        let ambient = device.create_texture(TextureDesc::d2(AMBIENT.0, AMBIENT.1, AMBIENT_FORMAT))?;
        let spread_tex = device.create_texture(TextureDesc::d2(AMBIENT.0, AMBIENT.1, AMBIENT_FORMAT))?;
        let spread = device.create_rasterizer(
            &s.full,
            &s.spread,
            RasterizerDesc { rtv: &[&spread_tex], srv: &[&ambient], samplers: &[&sampler], push_size: 48, cull: CullMode::None, ..Default::default() },
        )?;
        let insts = Grown { buffer: structured(device, 256, 160)?, room: 256 };
        let inks = Grown { buffer: structured(device, 4096, 64)?, room: 4096 };
        let ink = Self::ink_pipeline(device, &s, &inks.buffer, &atlas_tex, &point)?;
        // The ambient starts dark.
        let mut list = device.create_command_list()?;
        for t in [&ambient, &spread_tex] {
            list.begin_render(&RenderPassDesc { color: &[ColorTarget { view: t, load: Load::Clear([0.0, 0.0, 0.0, 1.0]), store: true }], depth: None })?;
            list.end_render()?;
        }
        device.submit(list)?.wait()?;
        Ok(Renderer {
            device: device.clone(),
            text: Type::new(),
            sampler,
            point,
            shaders: s,
            insts,
            inks,
            ink,
            atlas: Atlas::new(),
            atlas_tex,
            atlas_up,
            staging,
            staging_room: STAGING,
            staging_at: 0,
            inst_at: 0,
            ink_at: 0,
            ambient,
            spread_tex,
            spread,
            ground: None,
            target: None,
            fresh: false,
            seed: 0.0,
            contrast: 0.5,
        })
    }

    fn ink_pipeline(device: &Device, s: &Shaders, inks: &Buffer, atlas: &Texture, point: &Sampler) -> Result<Rasterizer> {
        device.create_rasterizer(
            &s.ink.0,
            &s.ink.1,
            RasterizerDesc {
                rtv_formats: &[FORMAT],
                srv: &[inks, atlas],
                samplers: &[point],
                push_size: 48,
                blend: &[OVER],
                cull: CullMode::None,
                ..Default::default()
            },
        )
    }

    fn shapes_pipeline(&self, copy: &Texture) -> Result<Rasterizer> {
        self.device.create_rasterizer(
            &self.shaders.shapes.0,
            &self.shaders.shapes.1,
            RasterizerDesc {
                rtv_formats: &[FORMAT],
                srv: &[&self.insts.buffer, copy],
                samplers: &[&self.sampler],
                push_size: 48,
                blend: &[OVER],
                cull: CullMode::None,
                ..Default::default()
            },
        )
    }

    /// Let go of the target.
    pub fn release(&mut self) {
        self.target = None;
        self.ground = None;
    }

    /// Draw on `canvas` (a 2D texture of [`FORMAT`], read by the glass too) from now on; `scale`:
    /// pixels in a logical one. Call once a frame, before anything else, once
    /// the last frame's submission is done.
    pub fn begin(&mut self, canvas: &Texture, scale: f32) -> Result<()> {
        self.text.sweep();
        self.fresh = false;
        (self.staging_at, self.inst_at, self.ink_at) = (0, 0, 0);
        if self.atlas.full {
            self.atlas.clear();
        }
        let info = canvas.info().texture.ok_or_else(|| Error::Value("the target is not a texture".into()))?;
        let size = (info.width, info.height);
        if let Some(t) = &self.target {
            if t.size == size && t.scale == scale && t.canvas.export_native()?.handles == canvas.export_native()?.handles {
                return Ok(());
            }
        }
        self.release();
        // An eighth of the size: the glass's blur reads mip SEEN (3) and below.
        let copy = self.device.create_texture(TextureDesc::d2(size.0.div_ceil(8), size.1.div_ceil(8), FORMAT).with_mips(0))?;
        let seen = self.device.create_rasterizer(
            &self.shaders.full,
            &self.shaders.seen,
            RasterizerDesc { rtv_formats: &[FORMAT], srv: &[canvas], samplers: &[&self.sampler], push_size: 48, cull: CullMode::None, ..Default::default() },
        )?;
        let shapes = self.shapes_pipeline(&copy)?;
        let scene = self.device.create_rasterizer(
            &self.shaders.full,
            &self.shaders.scene,
            RasterizerDesc {
                rtv: &[&self.ambient],
                srv: &[&copy],
                samplers: &[&self.sampler],
                push_size: 48,
                blend: &[MIX],
                cull: CullMode::None,
                ..Default::default()
            },
        )?;
        let mut mips = Vec::new();
        let mut above = copy.mip_view(0)?;
        for m in 1..copy.mips() {
            let view = copy.mip_view(m)?;
            let r = self.device.create_rasterizer(
                &self.shaders.full,
                &self.shaders.down,
                RasterizerDesc { rtv_formats: &[FORMAT], srv: &[&above], samplers: &[&self.sampler], push_size: 48, cull: CullMode::None, ..Default::default() },
            )?;
            mips.push((view.clone(), r));
            above = view;
        }
        let ground = self.device.create_rasterizer(
            &self.shaders.full,
            &self.shaders.ground,
            RasterizerDesc { rtv_formats: &[FORMAT], srv: &[&self.spread_tex], samplers: &[&self.sampler], push_size: 48, cull: CullMode::None, ..Default::default() },
        )?;
        self.ground = Some((canvas.clone(), ground));
        let first = copy.mip_view(0)?;
        self.target = Some(Target { canvas: canvas.clone(), size, scale, copy, seen, first, shapes, scene, mips });
        Ok(())
    }

    fn push(&self) -> Push {
        let size = self.target.as_ref().map_or((1, 1), |t| t.size);
        let most = crate::theme::GLASS_MAX_GREY.powf(2.2);
        Push { target: [size.0 as f32, size.1 as f32], most, seed: self.seed, ..Default::default() }
    }

    /// Put `data` in upload memory: its offset there.
    fn stage(&mut self, data: &[u8]) -> Result<u64> {
        let at = self.staging_at.next_multiple_of(256);
        let end = at + data.len() as u64;
        if end > self.staging_room {
            // Only before anything was recorded from it can it be replaced.
            if at > 0 {
                return Err(Error::Value("the interface's upload memory is full this frame".into()));
            }
            let room = end.next_power_of_two();
            self.staging = self.device.create_buffer(BufferDesc { size: room, heap_type: HeapType::Upload, ..Default::default() })?;
            self.staging_room = room;
        }
        self.staging.upload(data, at)?;
        self.staging_at = end;
        Ok(at)
    }

    fn pass<'a>(target: &'a Texture, load: Load<[f32; 4]>) -> [ColorTarget<'a>; 1] {
        [ColorTarget { view: target, load, store: true }]
    }

    /// The window's ground (over all of the target).
    pub fn backdrop(&mut self, list: &mut CommandList) -> Result<()> {
        let Some((canvas, ground)) = &self.ground else { return Ok(()) };
        let push = self.push();
        list.begin_render(&RenderPassDesc { color: &Self::pass(canvas, Load::DontCare), depth: None })?;
        list.draw(ground, 3, 1, 0, 0, push.bytes())?;
        list.end_render()
    }

    /// The scene is drawn, at `r` (pixels): let its light into the ambient,
    /// `amount` of the way.
    pub fn scene(&mut self, list: &mut CommandList, r: Rect, amount: f32) -> Result<()> {
        self.see(list)?;
        let Some(t) = &self.target else { return Ok(()) };
        let (w, h) = (t.size.0 as f32, t.size.1 as f32);
        let push = Push { amount, region: [r.x / w, r.y / h, r.w / w, r.h / h], ..self.push() };
        list.begin_render(&RenderPassDesc { color: &Self::pass(&self.ambient, Load::Load), depth: None })?;
        list.draw(&t.scene, 3, 1, 0, 0, push.bytes())?;
        list.end_render()?;
        list.begin_render(&RenderPassDesc { color: &Self::pass(&self.spread_tex, Load::DontCare), depth: None })?;
        list.draw(&self.spread, 3, 1, 0, 0, push.bytes())?;
        list.end_render()
    }

    /// What the target shows so far becomes what glass shows through.
    fn see(&mut self, list: &mut CommandList) -> Result<()> {
        let Some(t) = &self.target else { return Ok(()) };
        let push = self.push();
        list.begin_render(&RenderPassDesc { color: &Self::pass(&t.first, Load::DontCare), depth: None })?;
        list.draw(&t.seen, 3, 1, 0, 0, push.bytes())?;
        list.end_render()?;
        for (view, r) in &t.mips {
            list.begin_render(&RenderPassDesc { color: &Self::pass(view, Load::DontCare), depth: None })?;
            list.draw(r, 3, 1, 0, 0, push.bytes())?;
            list.end_render()?;
        }
        self.fresh = true;
        Ok(())
    }

    /// A layer of the interface. `through`: its glass shows the layers under
    /// it too (else what was behind the last time something was seen through).
    pub fn layer(&mut self, list: &mut CommandList, l: &Layer, through: bool) -> Result<()> {
        if self.target.is_none() || l.alpha <= 0.002 || (l.shapes.is_empty() && l.ink.is_empty()) {
            return Ok(());
        }
        if l.shapes.iter().any(|s| s.glass.is_some()) && (through || !self.fresh) {
            self.see(list)?;
        }
        let shapes = self.shapes(list, l)?;
        let inks = self.inks(list, l)?;
        let t = self.target.as_ref().unwrap();
        list.begin_render(&RenderPassDesc { color: &Self::pass(&t.canvas, Load::Load), depth: None })?;
        if let Some((base, n)) = shapes {
            list.draw(&t.shapes, 6, n, 0, 0, Push { base, ..self.push() }.bytes())?;
        }
        if let Some((base, n)) = inks {
            list.draw(&self.ink, 6, n, 0, 0, Push { base, ..self.push() }.bytes())?;
        }
        list.end_render()
    }

    /// The layer's shapes into the instance buffer: (first, count).
    fn shapes(&mut self, list: &mut CommandList, l: &Layer) -> Result<Option<(u32, u32)>> {
        if l.shapes.is_empty() {
            return Ok(None);
        }
        let k = self.target.as_ref().unwrap().scale;
        let rects = |r: Rect| [(r.x + l.offset.0) * k, (r.y + l.offset.1) * k, r.w * k, r.h * k];
        let insts: Vec<Inst> = l
            .shapes
            .iter()
            .map(|s| {
                let c = s.clip.shifted(l.offset.0, l.offset.1);
                let (glass, sigma, sat, tint) = match s.glass {
                    Some((b, s, t)) => (1.0, b * k, s, t.0),
                    None => (0.0, 1.0, 1.0, [0.0; 4]),
                };
                Inst([
                    rects(s.rect),
                    [c.x * k, c.y * k, c.right() * k, c.bottom() * k],
                    s.fill[0].0,
                    s.fill[1].0,
                    tint,
                    s.line.0,
                    s.light.0,
                    [s.radius * k, s.smooth as u32 as f32, s.line_w * k, s.diagonal as u32 as f32],
                    [s.shadow.0 * k, s.shadow.1 * k, s.shadow.2, l.alpha],
                    [glass, sigma, sat, k],
                ])
            })
            .collect();
        let base = self.inst_at;
        if base + insts.len() > self.insts.room {
            // A bigger buffer, and the pipelines that read it. Only between frames: what
            // this frame recorded reads the old one.
            if base > 0 {
                return Ok(None);
            }
            let room = insts.len().next_power_of_two();
            self.insts = Grown { buffer: structured(&self.device, room, 160)?, room };
            let copy = self.target.as_ref().unwrap().copy.clone();
            let shapes = self.shapes_pipeline(&copy)?;
            self.target.as_mut().unwrap().shapes = shapes;
        }
        let at = self.stage(as_bytes(&insts))?;
        let size = (insts.len() * 160) as u64;
        list.copy(&self.staging, &self.insts.buffer, &CopyRegion { size, src_offset: at, dst_offset: (base * 160) as u64, ..Default::default() })?;
        self.inst_at += insts.len();
        Ok(Some((base as u32, insts.len() as u32)))
    }

    fn slot(&mut self, key: Key, make: impl FnOnce(&mut Type) -> Option<text::Mask>) -> Option<Slot> {
        if let Some(s) = self.atlas.slots.get(&key) {
            return *s;
        }
        let m = make(&mut self.text);
        self.atlas.put(key, m)
    }

    /// The layer's text and icons into the ink buffer: (first, count).
    fn inks(&mut self, list: &mut CommandList, l: &Layer) -> Result<Option<(u32, u32)>> {
        if l.ink.is_empty() {
            return Ok(None);
        }
        let k = self.target.as_ref().unwrap().scale;
        let contrast = self.contrast;
        let mut out: Vec<InkInst> = Vec::new();
        for ink in &l.ink {
            let (clip, color) = match ink {
                Ink::Text { clip, color, .. } | Ink::Icon { clip, color, .. } => (*clip, *color),
            };
            let c = clip.shifted(l.offset.0, l.offset.1);
            let clip = if clip == Rect::EVERYWHERE { [-1e5, -1e5, 1e5, 1e5] } else { [c.x * k, c.y * k, c.right() * k, c.bottom() * k] };
            let [r, g, b, a] = color.0;
            let color = [r, g, b, a * l.alpha];
            let mut quad = |s: Slot, x: f32, y: f32, contrast: f32| {
                out.push(InkInst([
                    [x + s.left as f32, y + s.top as f32, s.w as f32, s.h as f32],
                    [s.x as f32, s.y as f32, contrast, 0.0],
                    color,
                    clip,
                ]))
            };
            match ink {
                Ink::Text { text, rect, font, align, wrap, .. } => {
                    let laid = self.text.layout(text, *font, *rect, *align, *wrap);
                    let x0 = if *align == Align::Right { rect.x - 0.5 } else { rect.x };
                    let (ox, oy) = ((x0 + l.offset.0) * k, (rect.y + l.offset.1) * k);
                    let px = laid.size * k;
                    for g in &laid.glyphs {
                        let x = ox + g.x * k;
                        let y = (oy + g.y * k).round();
                        let q = ((x - x.floor()) * 4.0).round() as u8;
                        let (xi, dx) = if q == 4 { (x.floor() + 1.0, 0) } else { (x.floor(), q) };
                        let key = Key::Glyph(g.face, g.id, px.to_bits(), dx);
                        if let Some(s) = self.slot(key, |t| t.glyph(g.face, g.id, px, dx as f32 / 4.0)) {
                            quad(s, xi, y, contrast);
                        }
                    }
                }
                Ink::Icon { icon, rect, .. } => {
                    let (x, y) = ((rect.x + l.offset.0) * k, (rect.y + l.offset.1) * k);
                    let w = rect.w * k;
                    let (qx, qy) = (((x - x.floor()) * 4.0).round() as u8, ((y - y.floor()) * 4.0).round() as u8);
                    let key = Key::Icon(*icon, w.to_bits(), qx, qy);
                    if let Some(s) = self.slot(key, |_| Some(text::icon(*icon, w, qx as f32 / 4.0, qy as f32 / 4.0))) {
                        quad(s, x.floor(), y.floor(), 0.0);
                    }
                }
            }
        }
        if self.atlas.dirty {
            self.atlas_up.upload2d(&self.atlas.pixels, self.atlas_tex.row_pitch(), ATLAS, ATLAS, 1)?;
            list.copy(&self.atlas_up, &self.atlas_tex, &CopyRegion::default())?;
            self.atlas.dirty = false;
        }
        if out.is_empty() {
            return Ok(None);
        }
        let base = self.ink_at;
        if base + out.len() > self.inks.room {
            if base > 0 {
                return Ok(None);
            }
            let room = out.len().next_power_of_two();
            self.inks = Grown { buffer: structured(&self.device, room, 64)?, room };
            self.ink = Self::ink_pipeline(&self.device, &self.shaders, &self.inks.buffer, &self.atlas_tex, &self.point)?;
        }
        let at = self.stage(as_bytes(&out))?;
        let size = (out.len() * 64) as u64;
        list.copy(&self.staging, &self.inks.buffer, &CopyRegion { size, src_offset: at, dst_offset: (base * 64) as u64, ..Default::default() })?;
        self.ink_at += out.len();
        Ok(Some((base as u32, out.len() as u32)))
    }
}

/// A window the interface fills: its swapchain, the picture it is drawn in,
/// and the renderer. For windows that show the interface alone (the
/// selector); the headset window composes more under it.
pub struct Screen {
    pub device: Device,
    pub renderer: Renderer,
    display: raw_window_handle::RawDisplayHandle,
    window: raw_window_handle::RawWindowHandle,
    swapchain: Option<(Swapchain, (u32, u32))>,
    canvas: Option<Texture>,
}

impl Screen {
    /// # Safety
    /// The handles must stay valid as long as the screen.
    pub unsafe fn new(device: &Device, display: raw_window_handle::RawDisplayHandle, window: raw_window_handle::RawWindowHandle) -> Result<Screen> {
        Ok(Screen { device: device.clone(), renderer: Renderer::new(device)?, display, window, swapchain: None, canvas: None })
    }

    /// A Win32 window's.
    ///
    /// # Safety
    /// `hwnd` must stay valid as long as the screen.
    #[cfg(windows)]
    pub unsafe fn hwnd(device: &Device, hwnd: isize) -> Result<Screen> {
        use raw_window_handle::*;
        let h = std::num::NonZeroIsize::new(hwnd).ok_or_else(|| Error::Value("no window".into()))?;
        unsafe { Self::new(device, RawDisplayHandle::Windows(WindowsDisplayHandle::new()), RawWindowHandle::Win32(Win32WindowHandle::new(h))) }
    }

    /// What was drawn last.
    pub fn canvas(&self) -> Option<&Texture> {
        self.canvas.as_ref()
    }

    /// Draw a frame `size` pixels big: the ground, then the layers (`through`:
    /// whether a layer's glass sees the layers under it), and show it.
    pub fn frame(&mut self, size: (u32, u32), scale: f32, layers: &[Layer], through: impl Fn(usize) -> bool) -> Result<()> {
        let size = (size.0.max(1), size.1.max(1));
        if self.swapchain.as_ref().is_none_or(|s| s.1 != size) {
            self.swapchain = None;
            let desc = SwapchainDesc { format: FORMAT, num_buffers: 2, width: size.0, height: size.1, ..Default::default() };
            let s = unsafe { self.device.create_swapchain(self.display, self.window, desc)? };
            self.swapchain = Some((s, size));
        }
        if self.canvas.as_ref().is_none_or(|c| c.info().texture.is_some_and(|t| (t.width, t.height) != size)) {
            self.renderer.release();
            self.canvas = Some(self.device.create_texture(TextureDesc::d2(size.0, size.1, FORMAT))?);
        }
        let canvas = self.canvas.as_ref().unwrap();
        self.renderer.begin(canvas, scale)?;
        let mut list = self.device.create_command_list()?;
        self.renderer.backdrop(&mut list)?;
        for (i, l) in layers.iter().enumerate() {
            self.renderer.layer(&mut list, l, through(i))?;
        }
        self.device.submit(list)?.wait()?;
        self.swapchain.as_ref().unwrap().0.present(canvas, 0, 0)
    }
}
