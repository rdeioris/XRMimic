//! Drawing the interface on Windows: shapes and glass in one shader (Direct3D
//! 11), text and icons over them (Direct2D, DirectWrite); and the messages,
//! clipboard and settings of the window it is in.

use crate::draw::*;
use crate::svg::{self, Seg};
use crate::theme;
use crate::ui::{Cursor, Input, Key, Measure, Mods};
use std::collections::HashMap;
use windows::core::{s, w, Interface, Result, BOOL, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};

// ---------------------------------------------------------------- shaders

const SHADER: &str = r#"
struct Inst {
    float4 rect;    // x, y, w, h in pixels
    float4 clip;    // left, top, right, bottom
    float4 fill0;
    float4 fill1;
    float4 tint;
    float4 stroke;
    float4 light;
    float4 a;       // radius, smooth, line width, diagonal
    float4 b;       // shadow: blur, down, strength; the layer's alpha
    float4 c;       // glass, blur sigma, saturation, scale
};
StructuredBuffer<Inst> insts : register(t0);
Texture2D behind : register(t1);
SamplerState lin : register(s0);
cbuffer Frame : register(b0) {
    float2 target;  // in pixels
    float amount;   // how much of the new picture goes in the ambient light
    float seed;
    float4 region;  // the scene in `behind`: x, y, w, h (0..1)
};

struct VO { float4 pos : SV_Position; nointerpolation uint i : TEXCOORD0; };
VO vs(uint v : SV_VertexID, uint i : SV_InstanceID) {
    static const float2 q[6] = { float2(0,0), float2(1,0), float2(0,1), float2(0,1), float2(1,0), float2(1,1) };
    Inst s = insts[i];
    float m = s.b.z > 0 ? s.b.x * 1.1 + abs(s.b.y) + 2 : 1;
    float2 lo = max(s.rect.xy - m, s.clip.xy);
    float2 hi = max(min(s.rect.xy + s.rect.zw + m, s.clip.zw), lo);
    float2 p = lerp(lo, hi, q[v]);
    VO o;
    o.pos = float4((p / target * 2 - 1) * float2(1, -1), 0, 1);
    o.i = i;
    return o;
}

// The distance to a rounded box's edge (inside: negative), with corners of
// circles, or superellipses where `sm` (their distance made true by its slope).
float box(float2 p, float2 hb, float r, bool sm) {
    if (sm) r = min(r * 1.28, min(hb.x, hb.y));
    float2 q = abs(p) - hb + r;
    float2 m = max(q, 0);
    if (m.x <= 0 || m.y <= 0) return min(max(q.x, q.y), 0) + max(m.x, m.y) - r;
    if (!sm) return length(m) - r;
    const float n = 2.6;
    float l = pow(pow(m.x, n) + pow(m.y, n), 1 / n);
    float2 g = pow(m / l, n - 1);
    return (l - r) / length(g);
}

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

// The picture behind, blurred: taps spread like a Gaussian, in a mip level
// coarse enough that they meet.
float3 blurred(float2 px, float sigma) {
    float lod = max(0, log2(sigma * 0.75));
    float3 sum = 0;
    const int N = 24;
    [loop] for (int k = 0; k < N; k++) {
        float r = sigma * sqrt(-2 * log(1 - (k + 0.5) / N * 0.985));
        float t = k * 2.39996323;
        sum += behind.SampleLevel(lin, (px + r * float2(cos(t), sin(t))) / target, lod).rgb;
    }
    return sum / N;
}
float noise(float2 px) { return frac(52.9829189 * frac(dot(px, float2(0.06711056, 0.00583715)))); }

float4 ps(VO i) : SV_Target {
    Inst s = insts[i.i];
    float2 px = i.pos.xy;
    if (any(px < s.clip.xy) || any(px > s.clip.zw)) discard;
    float2 hb = s.rect.zw * 0.5;
    float2 p = px - s.rect.xy - hb;
    float r = min(s.a.x, min(hb.x, hb.y));
    bool sm = s.a.y > 0.5;
    float d = box(p, hb, r, sm);
    float cover = saturate(0.5 - d);

    // The body: glass, then the fill, then the light and the line on its edge.
    float4 body = 0;
    if (s.c.x > 0.5 && cover > 0) {
        float3 c = blurred(px, s.c.y);
        c = max(lerp(dot(c, LUMA).xxx, c, s.c.z), 0);
        float l = dot(pow(c, 2.2), LUMA);
        float most = pow(GLASS_MAX_GREY, 2.2);
        if (l > most) c *= pow(most / l, 1 / 2.2);
        body = float4(lerp(saturate(c), s.tint.rgb, s.tint.a), 1);
    }
    float2 uv = (p + hb) / s.rect.zw;
    float t = saturate(s.a.w > 0.5 ? (uv.x + uv.y) * 0.5 : uv.y);
    float4 fill = lerp(s.fill0, s.fill1, t);
    body = float4(fill.rgb * fill.a + body.rgb * (1 - fill.a), fill.a + body.a * (1 - fill.a));
    float lw = s.a.z;
    if (lw > 0 || s.light.a > 0) {
        float w = max(lw, s.c.w);
        float ring = saturate(0.5 + d + w) * step(0.0001, cover);
        float top = saturate(1 - (p.y + hb.y) / max(r, 10 * s.c.w));
        float4 e = s.stroke * float4(1, 1, 1, lw > 0 ? 1 : 0);
        float la = s.light.a * top * top;
        float ea = (e.a + la * (1 - e.a)) * ring;
        float3 ec = (e.rgb * e.a + s.light.rgb * la * (1 - e.a)) / max(e.a + la * (1 - e.a), 1e-4);
        body = float4(ec * ea + body.rgb * (1 - ea), ea + body.a * (1 - ea));
    }
    float4 o = body * cover;
    if (s.b.z > 0) {
        float sd = box(p - float2(0, s.b.y), hb, r, sm);
        float blur = max(s.b.x, 1);
        float k = saturate(0.5 - sd / (1.6 * blur));
        k = k * k * (3 - 2 * k);
        o.a += s.b.z * k * (1 - cover);
    }
    if (s.c.x > 0.5) o.rgb += (noise(px) - 0.5) / 255 * cover;
    return o * s.b.w;
}

struct FO { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
FO vs_full(uint id : SV_VertexID) {
    FO o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
// The scene's light: what the app shows, very small, eased in over time.
float4 ps_scene(FO i) : SV_Target {
    float3 sum = 0;
    float lod = max(0, log2(region.z * target.x / 48));
    [loop] for (int k = 0; k < 8; k++) {
        float2 j = float2(cos(k * 2.4), sin(k * 2.4)) * sqrt((k + 0.5) / 8) * 0.03;
        float2 uv = clamp(i.uv + j, 0.01, 0.99);
        sum += behind.SampleLevel(lin, region.xy + uv * region.zw, lod).rgb;
    }
    return float4(sum / 8, amount);
}
// The window's ground: that light, dimmed and spread over it, under the
// blue glow of deep space.
float4 ps_ambient(FO i) : SV_Target {
    float3 c = 0;
    const int N = 24;
    [loop] for (int k = 0; k < N; k++) {
        float r = 0.11 * sqrt((k + 0.5) / N);
        float a = k * 2.39996323;
        c += behind.SampleLevel(lin, i.uv + r * float2(cos(a), sin(a)), 0).rgb;
    }
    c /= N;
    const float3 space = float3(5, 7, 11) / 255, blue = float3(45, 140, 255) / 255;
    c = saturate(lerp(dot(c, LUMA).xxx, c, 1.15)) * float3(0.78, 0.92, 1.10) * 0.36 + space;
    c = lerp(c, space, lerp(0.10, 0.60, i.uv.y));
    float g1 = saturate(1 - length((i.uv - float2(0.04, 1.0)) / float2(0.60, 0.60)));
    float g2 = saturate(1 - length((i.uv - float2(0.82, 0.04)) / float2(0.58, 0.70)));
    c = lerp(c, blue, 0.26 * g1);
    c = lerp(c, blue, 0.42 * g2);
    c += (noise(i.pos.xy + seed) - 0.5) * 1.5 / 255;
    return float4(c, 1);
}
"#;

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let src = SHADER.replace("GLASS_MAX_GREY", &format!("{:.3}", theme::GLASS_MAX_GREY));
    let (mut blob, mut err) = (None, None);
    D3DCompile(src.as_ptr() as *const _, src.len(), s!("xrmimic-ui"), None, None, entry, target, 0, 0, &mut blob, Some(&mut err))
        .inspect_err(|_| {
            if let Some(e) = &err {
                let m = std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize());
                eprintln!("xrmimic-ui shader: {}", String::from_utf8_lossy(m));
            }
        })?;
    let blob = blob.ok_or_else(windows::core::Error::empty)?;
    Ok(std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Inst([[f32; 4]; 10]);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FrameCb {
    target: [f32; 2],
    amount: f32,
    seed: f32,
    region: [f32; 4],
}

// ------------------------------------------------------------------- text

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    font: Font,
    w: u32,
    h: u32,
    align: Align,
    wrap: bool,
}

/// DirectWrite: the faces, and the text laid out lately.
pub struct Type {
    factory: IDWriteFactory,
    families: [HSTRING; 2],
    formats: HashMap<Font, IDWriteTextFormat>,
    layouts: HashMap<LayoutKey, (IDWriteTextLayout, u64)>,
    sizes: HashMap<(String, Font, u32), ((f32, f32), u64)>,
    tick: u64,
}

impl Type {
    pub fn new() -> Result<Type> {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = None;
            factory.GetSystemFontCollection(&mut fonts, false)?;
            let first = |names: [&'static str; 2]| {
                names
                    .iter()
                    .find(|n| {
                        let (mut i, mut exists) = (0, BOOL(0));
                        fonts.as_ref().is_some_and(|f| f.FindFamilyName(&HSTRING::from(**n), &mut i, &mut exists).is_ok())
                            && exists.as_bool()
                    })
                    .copied()
                    .unwrap_or(names[1])
            };
            let families = [
                HSTRING::from(first(["Segoe UI Variable Text", "Segoe UI"])),
                HSTRING::from(first(["Cascadia Mono", "Consolas"])),
            ];
            Ok(Type { factory, families, formats: HashMap::new(), layouts: HashMap::new(), sizes: HashMap::new(), tick: 0 })
        }
    }

    unsafe fn format(&mut self, font: Font) -> Result<IDWriteTextFormat> {
        if let Some(f) = self.formats.get(&font) {
            return Ok(f.clone());
        }
        let (size, strong, mono) = font.spec();
        let weight = if strong { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let f = self.factory.CreateTextFormat(
            &self.families[mono as usize],
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
        self.formats.insert(font, f.clone());
        Ok(f)
    }

    unsafe fn lay(&mut self, text: &str, font: Font, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let format = self.format(font)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.factory.CreateTextLayout(&wide, &format, w, h)
    }

    unsafe fn layout(&mut self, text: &str, font: Font, r: Rect, align: Align, wrap: bool) -> Result<IDWriteTextLayout> {
        // Half a pixel to spare, so text measured to fit is never cut.
        let (w, h) = (r.w + 0.5, r.h);
        let key = LayoutKey { text: text.to_string(), font, w: w.to_bits(), h: h.to_bits(), align, wrap };
        if let Some(l) = self.layouts.get_mut(&key) {
            l.1 = self.tick;
            return Ok(l.0.clone());
        }
        let l = self.lay(text, font, w, h)?;
        l.SetTextAlignment(match align {
            Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        })?;
        if wrap {
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        } else {
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let sign = self.factory.CreateEllipsisTrimmingSign(&l)?;
            let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            l.SetTrimming(&t, &sign)?;
        }
        self.layouts.insert(key, (l.clone(), self.tick));
        Ok(l)
    }

    /// Forget what has not been drawn for a while.
    fn sweep(&mut self) {
        self.tick += 1;
        if self.tick.is_multiple_of(240) {
            let t = self.tick;
            self.layouts.retain(|_, (_, at)| t - *at < 240);
            self.sizes.retain(|_, (_, at)| t - *at < 240);
        }
    }
}

impl Measure for Type {
    fn text(&mut self, text: &str, font: Font, max_w: Option<f32>) -> (f32, f32) {
        let key = (text.to_string(), font, max_w.unwrap_or(0.0).to_bits());
        if let Some(s) = self.sizes.get_mut(&key) {
            s.1 = self.tick;
            return s.0;
        }
        let size = unsafe {
            (|| -> Result<(f32, f32)> {
                let l = self.lay(text, font, max_w.unwrap_or(1e5), 1e5)?;
                l.SetWordWrapping(if max_w.is_some() { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
                let mut m = DWRITE_TEXT_METRICS::default();
                l.GetMetrics(&mut m)?;
                Ok((m.widthIncludingTrailingWhitespace, m.height))
            })()
            .unwrap_or((text.len() as f32 * 6.0, font.line()))
        };
        self.sizes.insert(key, (size, self.tick));
        size
    }
}

// --------------------------------------------------------------- renderer

/// What belongs to the target's size.
struct Target {
    size: (u32, u32),
    scale: f32,
    bitmap: ID2D1Bitmap1,
    /// What the window shows so far, with mips, for the glass to blur.
    copy: ID3D11Texture2D,
    copy_srv: ID3D11ShaderResourceView,
}

/// Size of the ambient light's picture.
const AMBIENT: (u32, u32) = (96, 54);

pub struct Renderer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pub text: Type,
    d2d_factory: ID2D1Factory1,
    d2d: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle1,
    icons: HashMap<Icon, ID2D1PathGeometry1>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    vs_full: ID3D11VertexShader,
    ps_scene: ID3D11PixelShader,
    ps_ambient: ID3D11PixelShader,
    cb: ID3D11Buffer,
    insts: ID3D11Buffer,
    insts_srv: ID3D11ShaderResourceView,
    room: usize,
    over: ID3D11BlendState,
    mix: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    sampler: ID3D11SamplerState,
    ambient_rtv: ID3D11RenderTargetView,
    ambient_srv: ID3D11ShaderResourceView,
    target: Option<Target>,
    /// The copy shows what the window shows.
    fresh: bool,
    seed: f32,
}

unsafe fn instance_buffer(device: &ID3D11Device, n: usize) -> Result<(ID3D11Buffer, ID3D11ShaderResourceView)> {
    let size = std::mem::size_of::<Inst>();
    let mut b = None;
    device.CreateBuffer(
        &D3D11_BUFFER_DESC {
            ByteWidth: (n * size) as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: size as u32,
        },
        None,
        Some(&mut b),
    )?;
    let b = b.unwrap();
    let mut srv = None;
    device.CreateShaderResourceView(&b, None, Some(&mut srv))?;
    Ok((b, srv.unwrap()))
}

unsafe fn blend(device: &ID3D11Device, src: D3D11_BLEND) -> Result<ID3D11BlendState> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: src,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut s = None;
    device.CreateBlendState(&desc, Some(&mut s))?;
    Ok(s.unwrap())
}

impl Renderer {
    /// `device` must have been created with D3D11_CREATE_DEVICE_BGRA_SUPPORT.
    pub fn new(device: &ID3D11Device) -> Result<Renderer> {
        unsafe {
            let context = device.GetImmediateContext()?;
            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dxgi: IDXGIDevice = device.cast()?;
            let d2d = d2d_factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = d2d.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            let round = d2d_factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    ..Default::default()
                },
                None,
            )?;
            let (mut vs, mut ps, mut vs_full, mut ps_scene, mut ps_ambient) = (None, None, None, None, None);
            device.CreateVertexShader(&compile(s!("vs"), s!("vs_5_0"))?, None, Some(&mut vs))?;
            device.CreatePixelShader(&compile(s!("ps"), s!("ps_5_0"))?, None, Some(&mut ps))?;
            device.CreateVertexShader(&compile(s!("vs_full"), s!("vs_5_0"))?, None, Some(&mut vs_full))?;
            device.CreatePixelShader(&compile(s!("ps_scene"), s!("ps_5_0"))?, None, Some(&mut ps_scene))?;
            device.CreatePixelShader(&compile(s!("ps_ambient"), s!("ps_5_0"))?, None, Some(&mut ps_ambient))?;
            let mut cb = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<FrameCb>() as u32,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;
            let mut raster = None;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            let mut tex = None;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: AMBIENT.0,
                    Height: AMBIENT.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex),
            )?;
            let tex = tex.unwrap();
            let (mut ambient_rtv, mut ambient_srv) = (None, None);
            device.CreateRenderTargetView(&tex, None, Some(&mut ambient_rtv))?;
            device.CreateShaderResourceView(&tex, None, Some(&mut ambient_srv))?;
            let ambient_rtv = ambient_rtv.unwrap();
            context.ClearRenderTargetView(&ambient_rtv, &[0.0, 0.0, 0.0, 1.0]);
            let (insts, insts_srv) = instance_buffer(device, 256)?;
            Ok(Renderer {
                device: device.clone(),
                context,
                text: Type::new()?,
                d2d_factory,
                d2d,
                brush,
                round,
                icons: HashMap::new(),
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                vs_full: vs_full.unwrap(),
                ps_scene: ps_scene.unwrap(),
                ps_ambient: ps_ambient.unwrap(),
                cb: cb.unwrap(),
                insts,
                insts_srv,
                room: 256,
                over: blend(device, D3D11_BLEND_ONE)?,
                mix: blend(device, D3D11_BLEND_SRC_ALPHA)?,
                raster: raster.unwrap(),
                sampler: sampler.unwrap(),
                ambient_rtv,
                ambient_srv: ambient_srv.unwrap(),
                target: None,
                fresh: false,
                seed: 0.0,
            })
        }
    }

    /// Let go of the back buffer (before the swapchain's ResizeBuffers).
    pub fn release(&mut self) {
        unsafe { self.d2d.SetTarget(None) };
        self.target = None;
    }

    /// Draw on this back buffer (B8G8R8A8) from now on; `scale`: pixels in a
    /// logical one.
    pub fn begin(&mut self, back: &ID3D11Texture2D, scale: f32) -> Result<()> {
        self.text.sweep();
        self.fresh = false;
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            back.GetDesc(&mut d);
            let size = (d.Width, d.Height);
            if self.target.as_ref().is_some_and(|t| t.size == size && t.scale == scale) {
                return Ok(());
            }
            self.release();
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let surface: IDXGISurface = back.cast()?;
            let bitmap = self.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            let mut copy = None;
            self.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 0,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                },
                None,
                Some(&mut copy),
            )?;
            let copy = copy.unwrap();
            let mut copy_srv = None;
            self.device.CreateShaderResourceView(&copy, None, Some(&mut copy_srv))?;
            self.d2d.SetDpi(96.0 * scale, 96.0 * scale);
            self.target = Some(Target { size, scale, bitmap, copy, copy_srv: copy_srv.unwrap() });
            Ok(())
        }
    }

    unsafe fn constants(&self, c: FrameCb) {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        if self.context.Map(&self.cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m)).is_ok() {
            *(m.pData as *mut FrameCb) = c;
            self.context.Unmap(&self.cb, 0);
        }
        self.context.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
        self.context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
    }

    unsafe fn state(&self, rtv: &ID3D11RenderTargetView, size: (u32, u32), blend: Option<&ID3D11BlendState>) {
        let c = &self.context;
        c.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        c.OMSetBlendState(blend, None, 0xffff_ffff);
        c.RSSetState(&self.raster);
        c.RSSetViewports(Some(&[D3D11_VIEWPORT {
            Width: size.0 as f32,
            Height: size.1 as f32,
            MaxDepth: 1.0,
            ..Default::default()
        }]));
        c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
    }

    /// Back to how a fresh context is, as far as what is used here goes.
    unsafe fn done(&self) {
        let c = &self.context;
        c.PSSetShaderResources(0, Some(&[None, None]));
        c.VSSetShaderResources(0, Some(&[None]));
        c.OMSetBlendState(None, None, 0xffff_ffff);
        c.RSSetState(None);
        c.OMSetRenderTargets(None, None);
    }

    /// The window's ground (`rtv`: a plain, not sRGB, view of the back buffer).
    pub fn backdrop(&mut self, rtv: &ID3D11RenderTargetView) {
        let Some(t) = &self.target else { return };
        unsafe {
            self.constants(FrameCb {
                target: [t.size.0 as f32, t.size.1 as f32],
                seed: self.seed,
                ..Default::default()
            });
            self.state(rtv, t.size, None);
            self.context.VSSetShader(&self.vs_full, None);
            self.context.PSSetShader(&self.ps_ambient, None);
            self.context.PSSetShaderResources(1, Some(&[Some(self.ambient_srv.clone())]));
            self.context.Draw(3, 0);
            self.done();
        }
    }

    /// The scene is drawn, at `r` (pixels): let its light into the ambient,
    /// `amount` of the way.
    pub fn scene(&mut self, back: &ID3D11Texture2D, r: Rect, amount: f32) {
        self.see(back);
        let Some(t) = &self.target else { return };
        let (w, h) = (t.size.0 as f32, t.size.1 as f32);
        unsafe {
            self.constants(FrameCb { target: [w, h], amount, seed: 0.0, region: [r.x / w, r.y / h, r.w / w, r.h / h] });
            self.state(&self.ambient_rtv, AMBIENT, Some(&self.mix));
            self.context.VSSetShader(&self.vs_full, None);
            self.context.PSSetShader(&self.ps_scene, None);
            self.context.PSSetShaderResources(1, Some(&[Some(t.copy_srv.clone())]));
            self.context.Draw(3, 0);
            self.done();
        }
    }

    /// What the window shows so far becomes what glass shows through.
    fn see(&mut self, back: &ID3D11Texture2D) {
        let Some(t) = &self.target else { return };
        unsafe {
            self.context.CopySubresourceRegion(&t.copy, 0, 0, 0, 0, back, 0, None);
            self.context.GenerateMips(&t.copy_srv);
        }
        self.fresh = true;
    }

    /// A layer of the interface. `through`: its glass shows the layers under
    /// it too (else what was behind the last time something was seen through).
    pub fn layer(&mut self, back: &ID3D11Texture2D, rtv: &ID3D11RenderTargetView, l: &Layer, through: bool) {
        if l.alpha <= 0.002 || (l.shapes.is_empty() && l.ink.is_empty()) {
            return;
        }
        if l.shapes.iter().any(|s| s.glass.is_some()) && (through || !self.fresh) {
            self.see(back);
        }
        unsafe {
            if let Err(e) = self.shapes(rtv, l).and_then(|()| self.ink(l)) {
                // Said once by the caller's log, if it wants to: drawing goes on.
                debug_assert!(false, "{e:?}");
            }
        }
    }

    unsafe fn shapes(&mut self, rtv: &ID3D11RenderTargetView, l: &Layer) -> Result<()> {
        let Some(t) = &self.target else { return Ok(()) };
        if l.shapes.is_empty() {
            return Ok(());
        }
        let k = t.scale;
        let rects = |r: Rect| [(r.x + l.offset.0) * k, (r.y + l.offset.1) * k, r.w * k, r.h * k];
        let list: Vec<Inst> = l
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
        if list.len() > self.room {
            let room = list.len().next_power_of_two();
            let (b, s) = instance_buffer(&self.device, room)?;
            (self.insts, self.insts_srv, self.room) = (b, s, room);
        }
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(&self.insts, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
        std::ptr::copy_nonoverlapping(list.as_ptr(), m.pData as *mut Inst, list.len());
        self.context.Unmap(&self.insts, 0);
        self.constants(FrameCb { target: [t.size.0 as f32, t.size.1 as f32], ..Default::default() });
        self.state(rtv, t.size, Some(&self.over));
        let c = &self.context;
        c.VSSetShader(&self.vs, None);
        c.PSSetShader(&self.ps, None);
        c.VSSetShaderResources(0, Some(&[Some(self.insts_srv.clone())]));
        c.PSSetShaderResources(0, Some(&[Some(self.insts_srv.clone()), Some(t.copy_srv.clone())]));
        c.DrawInstanced(6, list.len() as u32, 0, 0);
        self.done();
        Ok(())
    }

    unsafe fn geometry(&mut self, icon: Icon) -> Result<ID2D1PathGeometry1> {
        if let Some(g) = self.icons.get(&icon) {
            return Ok(g.clone());
        }
        let (path, width) = icon.path();
        let g = self.d2d_factory.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        let begin = if width > 0.0 { D2D1_FIGURE_BEGIN_HOLLOW } else { D2D1_FIGURE_BEGIN_FILLED };
        let v = |p: [f32; 2]| Vector2 { X: p[0], Y: p[1] };
        let mut open = false;
        let mut start = [0.0; 2];
        for seg in svg::parse(path) {
            match seg {
                Seg::Move(p) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(v(p), begin);
                    (open, start) = (true, p);
                    continue;
                }
                Seg::Close => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    open = false;
                    continue;
                }
                _ => {}
            }
            if !open {
                sink.BeginFigure(v(start), begin);
                open = true;
            }
            match seg {
                Seg::Line(p) => sink.AddLine(v(p)),
                Seg::Cubic(a, b, c) => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(a), point2: v(b), point3: v(c) }),
                Seg::Arc { r, turn, large, sweep, to } => sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: v(to),
                    size: D2D_SIZE_F { width: r[0], height: r[1] },
                    rotationAngle: turn,
                    sweepDirection: if sweep { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                    arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                }),
                Seg::Move(_) | Seg::Close => {}
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        self.icons.insert(icon, g.clone());
        Ok(g)
    }

    unsafe fn ink(&mut self, l: &Layer) -> Result<()> {
        let Some(t) = &self.target else { return Ok(()) };
        if l.ink.is_empty() {
            return Ok(());
        }
        self.d2d.SetTarget(&t.bitmap);
        self.d2d.BeginDraw();
        let at = |sx: f32, dx: f32, dy: f32| Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sx, M31: dx, M32: dy };
        let here = at(1.0, l.offset.0, l.offset.1);
        self.d2d.SetTransform(&here);
        let mut clipped: Option<Rect> = None;
        for ink in &l.ink {
            let (clip, color) = match ink {
                Ink::Text { clip, color, .. } | Ink::Icon { clip, color, .. } => (*clip, *color),
            };
            let want = (clip != Rect::EVERYWHERE).then_some(clip);
            if want != clipped {
                if clipped.is_some() {
                    self.d2d.PopAxisAlignedClip();
                }
                if let Some(c) = want {
                    let r = D2D_RECT_F { left: c.x, top: c.y, right: c.right(), bottom: c.bottom() };
                    self.d2d.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
                }
                clipped = want;
            }
            let [r, g, b, a] = color.0;
            self.brush.SetColor(&D2D1_COLOR_F { r, g, b, a: a * l.alpha });
            match ink {
                Ink::Text { text, rect, font, align, wrap, .. } => {
                    let layout = self.text.layout(text, *font, *rect, *align, *wrap)?;
                    let x = if *align == Align::Right { rect.x - 0.5 } else { rect.x };
                    self.d2d.DrawTextLayout(Vector2 { X: x, Y: rect.y }, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                Ink::Icon { icon, rect, .. } => {
                    let g = self.geometry(*icon)?;
                    let k = rect.w / icon.viewbox().0;
                    self.d2d.SetTransform(&at(k, rect.x + l.offset.0, rect.y + l.offset.1));
                    match icon.path().1 {
                        w if w > 0.0 => self.d2d.DrawGeometry(&g, &self.brush, w, &self.round),
                        _ => self.d2d.FillGeometry(&g, &self.brush, None),
                    }
                    self.d2d.SetTransform(&here);
                }
            }
        }
        if clipped.is_some() {
            self.d2d.PopAxisAlignedClip();
        }
        let r = self.d2d.EndDraw(None, None);
        self.d2d.SetTarget(None);
        r
    }
}

// ----------------------------------------------------------------- window

/// Collects a window's messages into what the interface reads.
#[derive(Default)]
pub struct Events {
    pub input: Input,
    /// The last press: when and where, for double clicks.
    last: Option<(u32, f32, f32)>,
    tracking: bool,
}

/// WM_MOUSELEAVE (in Win32_UI_Controls otherwise).
const MOUSE_LEAVE: u32 = 0x02A3;

impl Events {
    /// The mouse's messages; `scale`: pixels in a logical one.
    pub fn mouse(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, scale: f32) {
        let (px, py) = ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32);
        let p = (px / scale, py / scale);
        match msg {
            WM_MOUSEMOVE => {
                self.input.mouse = Some(p);
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    self.tracking = unsafe { TrackMouseEvent(&mut t) }.is_ok();
                }
            }
            MOUSE_LEAVE => {
                self.tracking = false;
                if !self.input.down {
                    self.input.mouse = None;
                }
            }
            WM_LBUTTONDOWN => {
                let now = unsafe { GetMessageTime() } as u32;
                let again = self.last.is_some_and(|(t, x, y)| {
                    now.wrapping_sub(t) < unsafe { GetDoubleClickTime() } && (x - p.0).abs() < 4.0 && (y - p.1).abs() < 4.0
                });
                self.last = if again { None } else { Some((now, p.0, p.1)) };
                self.input.mouse = Some(p);
                self.input.pressed = true;
                self.input.double = again;
                self.input.down = true;
            }
            WM_LBUTTONUP => {
                self.input.mouse = Some(p);
                self.input.released |= self.input.down;
                self.input.down = false;
            }
            WM_RBUTTONDOWN => {
                self.input.mouse = Some(p);
                self.input.right = true;
            }
            WM_MOUSEWHEEL => self.input.wheel += ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.0,
            _ => {}
        }
    }

    /// A key down, for the interface.
    pub fn key(&mut self, vk: u32) {
        if let Some(k) = key(vk) {
            let down = |v: VIRTUAL_KEY| unsafe { GetKeyState(v.0 as i32) } < 0;
            self.input.keys.push((k, Mods { shift: down(VK_SHIFT), ctrl: down(VK_CONTROL) }));
        }
    }

    /// WM_CHAR.
    pub fn char(&mut self, c: u32) {
        if let Some(c) = char::from_u32(c).filter(|c| !c.is_control()) {
            self.input.typed.push(c);
        }
    }

    /// The button went up elsewhere (the window lost the mouse).
    pub fn lose(&mut self) {
        self.input.down = false;
    }
}

fn key(vk: u32) -> Option<Key> {
    Some(match VIRTUAL_KEY(vk as u16) {
        VK_TAB => Key::Tab,
        VK_RETURN => Key::Enter,
        VK_SPACE => Key::Space,
        VK_ESCAPE => Key::Escape,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VK_A => Key::A,
        VK_C => Key::C,
        VK_V => Key::V,
        VK_X => Key::X,
        VK_F6 => Key::F6,
        _ => return None,
    })
}

pub fn set_cursor(c: Cursor) {
    let id: PCWSTR = match c {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::Text => IDC_IBEAM,
    };
    unsafe {
        if let Ok(h) = LoadCursorW(None, id) {
            SetCursor(Some(h));
        }
    }
}

/// The clipboard's text.
pub fn paste(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(CF_UNICODE).ok().and_then(|h| {
            let h = HGLOBAL(h.0);
            let p = GlobalLock(h) as *const u16;
            if p.is_null() {
                return None;
            }
            let most = GlobalSize(h) / 2;
            let n = (0..most).take_while(|i| *p.add(*i) != 0).count();
            let t = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(h);
            Some(t)
        });
        let _ = CloseClipboard();
        text
    }
}

const CF_UNICODE: u32 = 13;

pub fn copy(hwnd: HWND, text: &str) {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(h);
                // The clipboard owns it now.
                let _ = SetClipboardData(CF_UNICODE, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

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
