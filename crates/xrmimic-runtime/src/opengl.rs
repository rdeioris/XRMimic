//! OpenGL apps on Windows (XR_KHR_opengl_enable): the app renders into GL
//! textures the runtime makes in its context; each image has a proxy, a
//! D3D11 texture on the runtime's own D3D11 device, opened in GL through
//! WGL_NV_DX_interop2. At xrEndFrame, on the app's thread and in its context,
//! the runtime locks the proxies, copies the used layers into them (turning
//! them the right way up: GL's rows start at the bottom), unlocks them and
//! takes them through the D3D11 path as if a D3D11 app had drawn them. The
//! same design as crate::vkd3d and crate::d3d12, with the interop lock as
//! the sync.
//!
//! Colour goes over with a blit (MSAA through a resolve texture first, since
//! a resolving blit cannot flip); depth is drawn into an R32_FLOAT proxy by a
//! small shader that reads the depth (sample 0 for MSAA). Array layers go
//! through a single-slice D3D11 texture each, copied into the proxy's slice
//! on the D3D11 side. GL is loaded at run time (opengl32.dll is not linked).

use crate::d3d::{EyeSource, SessionGfx, SwapchainData};
use crate::shared::Shared;
use crate::xlog;
use openxr_sys as xr;
use std::ffi::c_void;
use std::sync::Arc;
use windows::core::{Interface, PCSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryA};

// GL enums.
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_2D_ARRAY: u32 = 0x8C1A;
const GL_TEXTURE_2D_MULTISAMPLE: u32 = 0x9100;
const GL_TEXTURE_2D_MULTISAMPLE_ARRAY: u32 = 0x9102;
const GL_TEXTURE_BINDING_2D: u32 = 0x8069;
const GL_TEXTURE_BINDING_2D_ARRAY: u32 = 0x8C1D;
const GL_TEXTURE_BINDING_2D_MULTISAMPLE: u32 = 0x9104;
const GL_TEXTURE_BINDING_2D_MULTISAMPLE_ARRAY: u32 = 0x9105;
const GL_SRGB8_ALPHA8: u32 = 0x8C43;
const GL_RGBA8: u32 = 0x8058;
const GL_RGBA16F: u32 = 0x881A;
const GL_DEPTH_COMPONENT32F: u32 = 0x8CAC;
const GL_DEPTH_COMPONENT16: u32 = 0x81A5;
const GL_DEPTH32F_STENCIL8: u32 = 0x8CAD;
const GL_DEPTH24_STENCIL8: u32 = 0x88F0;
const GL_DRAW_FRAMEBUFFER: u32 = 0x8CA9;
const GL_DRAW_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_NEAREST: i32 = 0x2600;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_COMPARE_MODE: u32 = 0x884C;
const GL_SCISSOR_TEST: u32 = 0x0C11;
const GL_FRAMEBUFFER_SRGB: u32 = 0x8DB9;
const GL_BLEND: u32 = 0x0BE2;
const GL_CULL_FACE: u32 = 0x0B44;
const GL_DEPTH_TEST: u32 = 0x0B71;
const GL_STENCIL_TEST: u32 = 0x0B90;
const GL_RASTERIZER_DISCARD: u32 = 0x8C89;
const GL_COLOR_WRITEMASK: u32 = 0x0C23;
const GL_VIEWPORT: u32 = 0x0BA2;
const GL_CURRENT_PROGRAM: u32 = 0x8B8D;
const GL_VERTEX_ARRAY_BINDING: u32 = 0x85B5;
const GL_ACTIVE_TEXTURE: u32 = 0x84E0;
const GL_TEXTURE0: u32 = 0x84C0;
const GL_SAMPLER_BINDING: u32 = 0x8919;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_TRIANGLES: u32 = 0x0004;
const GL_MAJOR_VERSION: u32 = 0x821B;
const GL_MINOR_VERSION: u32 = 0x821C;
const GL_MAX_COLOR_TEXTURE_SAMPLES: u32 = 0x910E;
const GL_MAX_DEPTH_TEXTURE_SAMPLES: u32 = 0x910F;
const GL_RENDERER: u32 = 0x1F01;
const GL_VERSION: u32 = 0x1F02;
const WGL_ACCESS_WRITE_DISCARD_NV: u32 = 0x0002;

/// Colour formats offered, preferred first: (GL internal format, proxy).
const COLOR: [(u32, DXGI_FORMAT); 3] = [
    (GL_SRGB8_ALPHA8, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
    (GL_RGBA8, DXGI_FORMAT_R8G8B8A8_UNORM),
    (GL_RGBA16F, DXGI_FORMAT_R16G16B16A16_FLOAT),
];
/// Depth formats offered. Their depth is drawn into an R32_FLOAT proxy, which
/// the D3D11 path is told is D32_FLOAT.
const DEPTH: [u32; 4] = [GL_DEPTH_COMPONENT32F, GL_DEPTH24_STENCIL8, GL_DEPTH_COMPONENT16, GL_DEPTH32F_STENCIL8];

/// The formats an OpenGL session's swapchains may have.
pub fn swapchain_formats() -> Vec<i64> {
    COLOR.iter().map(|c| c.0).chain(DEPTH).map(|f| f as i64).collect()
}

macro_rules! gl_functions {
    ($($name:ident : fn($($a:ty),*) $(-> $r:ty)?;)*) => {
        /// The GL and WGL entry points the bridge uses.
        #[allow(non_snake_case)]
        pub struct Gl {
            $(pub $name: unsafe extern "system" fn($($a),*) $(-> $r)?,)*
        }
        impl Gl {
            /// Load them; WGL_NV_DX_interop2 and GL 4.5 are needed, so
            /// the app's context must be current.
            unsafe fn load(wgl_proc: unsafe extern "system" fn(PCSTR) -> usize, module: windows::Win32::Foundation::HMODULE) -> Result<Gl, String> {
                Ok(Gl {
                    $($name: {
                        let name = concat!(stringify!($name), "\0");
                        let mut p = wgl_proc(PCSTR(name.as_ptr()));
                        if p <= 3 || p == usize::MAX {
                            p = GetProcAddress(module, PCSTR(name.as_ptr())).map_or(0, |f| f as usize);
                        }
                        if p == 0 {
                            return Err(format!("no {}", stringify!($name)));
                        }
                        std::mem::transmute::<usize, unsafe extern "system" fn($($a),*) $(-> $r)?>(p)
                    },)*
                })
            }
        }
    };
}

gl_functions! {
    wglGetCurrentContext: fn() -> isize;
    wglMakeCurrent: fn(isize, isize) -> i32;
    wglDXOpenDeviceNV: fn(*mut c_void) -> isize;
    wglDXCloseDeviceNV: fn(isize) -> i32;
    wglDXRegisterObjectNV: fn(isize, *mut c_void, u32, u32, u32) -> isize;
    wglDXUnregisterObjectNV: fn(isize, isize) -> i32;
    wglDXLockObjectsNV: fn(isize, i32, *mut isize) -> i32;
    wglDXUnlockObjectsNV: fn(isize, i32, *mut isize) -> i32;
    glGetString: fn(u32) -> *const u8;
    glGetIntegerv: fn(u32, *mut i32);
    glGetFloati_v: fn(u32, u32, *mut f32);
    glGetBooleani_v: fn(u32, u32, *mut u8);
    glIsEnabled: fn(u32) -> u8;
    glIsEnabledi: fn(u32, u32) -> u8;
    glEnable: fn(u32);
    glDisable: fn(u32);
    glEnablei: fn(u32, u32);
    glDisablei: fn(u32, u32);
    glColorMaski: fn(u32, u8, u8, u8, u8);
    glViewportIndexedf: fn(u32, f32, f32, f32, f32);
    glGetError: fn() -> u32;
    glFlush: fn();
    glGenTextures: fn(i32, *mut u32);
    glDeleteTextures: fn(i32, *const u32);
    glBindTexture: fn(u32, u32);
    glActiveTexture: fn(u32);
    glCreateTextures: fn(u32, i32, *mut u32);
    glTextureStorage2D: fn(u32, i32, u32, i32, i32);
    glTextureStorage3D: fn(u32, i32, u32, i32, i32, i32);
    glTextureStorage2DMultisample: fn(u32, i32, u32, i32, i32, u8);
    glTextureStorage3DMultisample: fn(u32, i32, u32, i32, i32, i32, u8);
    glCreateFramebuffers: fn(i32, *mut u32);
    glDeleteFramebuffers: fn(i32, *const u32);
    glBindFramebuffer: fn(u32, u32);
    glNamedFramebufferTexture: fn(u32, u32, u32, i32);
    glNamedFramebufferTextureLayer: fn(u32, u32, u32, i32, i32);
    glCheckNamedFramebufferStatus: fn(u32, u32) -> u32;
    glBlitNamedFramebuffer: fn(u32, u32, i32, i32, i32, i32, i32, i32, i32, i32, u32, u32);
    glCreateSamplers: fn(i32, *mut u32);
    glDeleteSamplers: fn(i32, *const u32);
    glSamplerParameteri: fn(u32, u32, i32);
    glBindSampler: fn(u32, u32);
    glCreateVertexArrays: fn(i32, *mut u32);
    glDeleteVertexArrays: fn(i32, *const u32);
    glBindVertexArray: fn(u32);
    glCreateShader: fn(u32) -> u32;
    glShaderSource: fn(u32, i32, *const *const u8, *const i32);
    glCompileShader: fn(u32);
    glGetShaderiv: fn(u32, u32, *mut i32);
    glGetShaderInfoLog: fn(u32, i32, *mut i32, *mut u8);
    glDeleteShader: fn(u32);
    glCreateProgram: fn() -> u32;
    glAttachShader: fn(u32, u32);
    glLinkProgram: fn(u32);
    glGetProgramiv: fn(u32, u32, *mut i32);
    glGetProgramInfoLog: fn(u32, i32, *mut i32, *mut u8);
    glDeleteProgram: fn(u32);
    glUseProgram: fn(u32);
    glProgramUniform1i: fn(u32, i32, i32);
    glDrawArrays: fn(u32, i32, i32);
}

/// The app's context and the interop device, shared by the session and its
/// swapchains (the device is closed when the last of them goes).
struct Ctx {
    gl: Gl,
    hdc: isize,
    hglrc: isize,
    device: isize,
    _d11: ID3D11Device,
}

impl Ctx {
    /// Run `f` with the app's context current: it is already (as the GL
    /// binding asks during these calls), or no context is and it can be made
    /// current for the call. None if another context is current here.
    unsafe fn with_context<R>(&self, f: impl FnOnce(&Gl) -> R) -> Option<R> {
        let gl = &self.gl;
        let current = (gl.wglGetCurrentContext)();
        if current == self.hglrc {
            return Some(f(gl));
        }
        if current != 0 || (gl.wglMakeCurrent)(self.hdc, self.hglrc) == 0 {
            return None;
        }
        let r = f(gl);
        (gl.wglMakeCurrent)(0, 0);
        Some(r)
    }
}

impl Drop for Ctx {
    fn drop(&mut self) {
        let device = self.device;
        let done = unsafe { self.with_context(|gl| (gl.wglDXCloseDeviceNV)(device)) };
        if done.is_none() {
            xlog!("OpenGL session: the app's context is not current; the interop device is left open");
        }
    }
}

/// A D3D11 texture opened in GL: its interop handle and GL name.
#[derive(Clone, Copy, PartialEq)]
struct Reg {
    handle: isize,
    name: u32,
}

/// A swapchain's GL textures, their proxies opened in GL, and (for arrays)
/// the single-slice textures each layer goes through.
pub struct Images {
    ctx: Arc<Ctx>,
    app: Vec<u32>,
    target: u32,
    samples: u32,
    depth: bool,
    width: u32,
    height: u32,
    layers: u32,
    /// MSAA colour resolves here before the flipping blit.
    resolve: u32,
    /// Per image, per layer: what GL writes. With one layer the proxy itself.
    regs: Vec<Vec<Reg>>,
    /// Per image, per layer (arrays only): the D3D11 texture behind `regs`.
    slices: Vec<Vec<ID3D11Texture2D>>,
    proxies: Vec<ID3D11Texture2D>,
}

impl Drop for Images {
    fn drop(&mut self) {
        let ctx = self.ctx.clone();
        let done = unsafe {
            ctx.with_context(|gl| {
                for r in self.regs.iter().flatten() {
                    (gl.wglDXUnregisterObjectNV)(ctx.device, r.handle);
                    (gl.glDeleteTextures)(1, &r.name);
                }
                (gl.glDeleteTextures)(self.app.len() as i32, self.app.as_ptr());
                if self.resolve != 0 {
                    (gl.glDeleteTextures)(1, &self.resolve);
                }
            })
        };
        if done.is_none() {
            xlog!("xrDestroySwapchain: the app's GL context is not current; its textures are left");
        }
    }
}

/// What to copy for one eye or layer: from the app's texture into its proxy.
#[derive(Clone, PartialEq)]
pub struct GlCopy {
    app: u32,
    target: u32,
    samples: u32,
    depth: bool,
    layer: u32,
    width: u32,
    height: u32,
    resolve: u32,
    reg: Reg,
    /// For an array layer: its single-slice texture, the proxy, the slice.
    slice: Option<(ID3D11Texture2D, ID3D11Texture2D, u32)>,
}

/// The GL textures to hand to the app (xrEnumerateSwapchainImages).
pub unsafe fn write_images(images: &Images, out: *mut xr::SwapchainImageBaseHeader) -> xr::Result {
    let out = out as *mut xr::SwapchainImageOpenGLKHR;
    for (i, name) in images.app.iter().enumerate() {
        let o = &mut *out.add(i);
        if o.ty != xr::StructureType::SWAPCHAIN_IMAGE_OPENGL_KHR {
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        o.image = *name;
    }
    xr::Result::SUCCESS
}

/// The copy an eye or layer needs.
pub fn copy_for(images: &Images, idx: u32, array_index: u32) -> GlCopy {
    let i = idx as usize;
    let layer = array_index.min(images.layers - 1);
    let regs = &images.regs[i];
    GlCopy {
        app: images.app[i],
        target: images.target,
        samples: images.samples,
        depth: images.depth,
        layer,
        width: images.width,
        height: images.height,
        resolve: images.resolve,
        reg: regs[(layer as usize).min(regs.len() - 1)],
        slice: images.slices[i]
            .get(layer as usize)
            .map(|s| (s.clone(), images.proxies[i].clone(), layer)),
    }
}

/// The app's sub-image rectangle counts rows from the bottom (GL); the
/// proxies are the right way up, so the D3D11 path gets it from the top.
pub fn flip_rect(images: &Images, mut r: xr::Rect2Di) -> xr::Rect2Di {
    r.offset.y = images.height as i32 - (r.offset.y + r.extent.height);
    r
}

/// XR_KHR_opengl_enable: GL 4.5 or newer.
pub unsafe extern "system" fn requirements(
    instance: xr::Instance,
    system: xr::SystemId,
    req: *mut xr::GraphicsRequirementsOpenGLKHR,
) -> xr::Result {
    crate::traced!("xrGetOpenGLGraphicsRequirementsKHR", [instance, system, req], || {
        crate::needs!(req);
        if let Some(e) = crate::api::check_requirements(instance, system) {
            return e;
        }
        (*req).min_api_version_supported = xr::Version::new(4, 5, 0);
        (*req).max_api_version_supported = xr::Version::new(4, 6, 0);
        xlog!("OpenGL requirements: 4.5 to 4.6");
        xr::Result::SUCCESS
    })
}

/// A session's GL side: the app's context, the interop device on the
/// runtime's own D3D11 device, and the objects the copies use.
pub struct Bridge {
    ctx: Arc<Ctx>,
    read_fbo: u32,
    draw_fbo: u32,
    /// The depth pass: an empty vertex array, a nearest sampler with no
    /// comparison, and a program per kind of depth texture (2D, array, MSAA,
    /// MSAA array), made when first needed.
    vao: u32,
    sampler: u32,
    programs: [u32; 4],
    max_color_samples: i32,
    max_depth_samples: i32,
    checked: bool,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let (fbos, vao, sampler, programs) = ([self.read_fbo, self.draw_fbo], self.vao, self.sampler, self.programs);
        unsafe {
            self.ctx.with_context(|gl| {
                (gl.glDeleteFramebuffers)(2, fbos.as_ptr());
                if vao != 0 {
                    (gl.glDeleteVertexArrays)(1, &vao);
                }
                if sampler != 0 {
                    (gl.glDeleteSamplers)(1, &sampler);
                }
                for p in programs.into_iter().filter(|p| *p != 0) {
                    (gl.glDeleteProgram)(p);
                }
            });
        }
    }
}

unsafe fn load_gl() -> Result<Gl, String> {
    let module = match GetModuleHandleA(windows::core::s!("opengl32.dll")) {
        Ok(m) => m,
        Err(_) => LoadLibraryA(windows::core::s!("opengl32.dll")).map_err(|e| format!("opengl32.dll: {e}"))?,
    };
    let wgl_proc = GetProcAddress(module, windows::core::s!("wglGetProcAddress")).ok_or("no wglGetProcAddress")?;
    let wgl_proc: unsafe extern "system" fn(PCSTR) -> usize = std::mem::transmute(wgl_proc);
    Gl::load(wgl_proc, module)
}

unsafe fn gl_string(gl: &Gl, what: u32) -> String {
    let p = (gl.glGetString)(what);
    if p.is_null() {
        return String::new();
    }
    std::ffi::CStr::from_ptr(p as *const std::ffi::c_char).to_string_lossy().into_owned()
}

/// Clear the errors the app left unread, so that the next glGetError is about
/// our own calls. At most 16: a lost context can report an error for ever.
unsafe fn clear_errors(gl: &Gl, call: &str) {
    for _ in 0..16 {
        match (gl.glGetError)() {
            0 => break,
            e => xlog!("{call}: the app left GL error {e:#x} unread"),
        }
    }
}

/// An OpenGL session: the app's context, a D3D11 device of the runtime's own
/// on the default adapter, and that device opened for interop in the context.
pub unsafe fn session(next: *const c_void, shared: Arc<Shared>) -> Result<SessionGfx, xr::Result> {
    let fail = |what: &str, e: &dyn std::fmt::Debug| {
        xlog!("OpenGL session: {what}: {e:?}");
        xr::Result::ERROR_RUNTIME_FAILURE
    };
    let b = crate::api::find_in_chain(next, xr::StructureType::GRAPHICS_BINDING_OPENGL_WIN32_KHR)
        as *const xr::GraphicsBindingOpenGLWin32KHR;
    let (hdc, hglrc) = ((*b).h_dc, (*b).h_glrc);
    if hdc == 0 || hglrc == 0 {
        xlog!("OpenGL session: no hDC or hGLRC in the binding");
        return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
    }
    let gl = load_gl().map_err(|e| {
        xlog!("OpenGL session: {e} (the app's context must be current, with WGL_NV_DX_interop2 and GL 4.5)");
        xr::Result::ERROR_GRAPHICS_DEVICE_INVALID
    })?;
    let current = (gl.wglGetCurrentContext)();
    if current != hglrc {
        xlog!("OpenGL session: the binding's context is not current on this thread");
        return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
    }
    let (mut major, mut minor) = (0, 0);
    (gl.glGetIntegerv)(GL_MAJOR_VERSION, &mut major);
    (gl.glGetIntegerv)(GL_MINOR_VERSION, &mut minor);
    if (major, minor) < (4, 5) {
        xlog!("OpenGL session: the context is GL {major}.{minor}; 4.5 is needed");
        return Err(xr::Result::ERROR_GRAPHICS_DEVICE_INVALID);
    }
    let luid = crate::d3d::default_adapter_luid().ok_or_else(|| fail("no adapter", &()))?;
    let (d11, _fence, handle) = crate::vkd3d::runtime_device(luid).map_err(|e| fail("D3D11 side", &e))?;
    let _ = CloseHandle(handle);
    let device = (gl.wglDXOpenDeviceNV)(d11.as_raw());
    if device == 0 {
        return Err(fail("wglDXOpenDeviceNV", &windows::core::Error::from_thread()));
    }
    let (mut max_color_samples, mut max_depth_samples) = (1, 1);
    (gl.glGetIntegerv)(GL_MAX_COLOR_TEXTURE_SAMPLES, &mut max_color_samples);
    (gl.glGetIntegerv)(GL_MAX_DEPTH_TEXTURE_SAMPLES, &mut max_depth_samples);
    let mut fbos = [0u32; 2];
    (gl.glCreateFramebuffers)(2, fbos.as_mut_ptr());
    xlog!(
        "OpenGL session: {} ({}); frames go through D3D11 on adapter {:#x}:{:#x} (WGL_NV_DX_interop2)",
        gl_string(&gl, GL_RENDERER),
        gl_string(&gl, GL_VERSION),
        luid.HighPart,
        luid.LowPart
    );
    let ctx = Arc::new(Ctx { gl, hdc, hglrc, device, _d11: d11.clone() });
    let mut gfx = SessionGfx::new(d11, shared);
    gfx.gl = Some(Box::new(Bridge {
        ctx,
        read_fbo: fbos[0],
        draw_fbo: fbos[1],
        vao: 0,
        sampler: 0,
        programs: [0; 4],
        max_color_samples,
        max_depth_samples,
        checked: false,
    }));
    Ok(gfx)
}

/// A D3D11 texture GL can write: one slice, one mip, bindable as a target.
unsafe fn d3d_texture(d11: &ID3D11Device, w: u32, h: u32, layers: u32, format: DXGI_FORMAT) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: layers,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    d11.CreateTexture2D(&desc, None, Some(&mut tex)).map_err(|e| format!("CreateTexture2D: {e}"))?;
    tex.ok_or_else(|| "no texture".into())
}

const VS: &str = "#version 450
void main() {
    vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";

/// The depth pass's fragment shader for a kind of texture: writes the depth
/// of the app's row h - 1 - y into row y (the picture the right way up).
fn depth_fs(kind: usize) -> String {
    let (sampler, size, fetch) = [
        ("sampler2D", "textureSize(d, 0)", "texelFetch(d, q, 0)"),
        ("sampler2DArray", "textureSize(d, 0)", "texelFetch(d, ivec3(q, layer), 0)"),
        ("sampler2DMS", "textureSize(d)", "texelFetch(d, q, 0)"),
        ("sampler2DMSArray", "textureSize(d)", "texelFetch(d, ivec3(q, layer), 0)"),
    ][kind];
    format!(
        "#version 450
layout(binding = 0) uniform {sampler} d;
layout(location = 0) uniform int layer;
layout(location = 0) out float o;
void main() {{
    ivec2 p = ivec2(gl_FragCoord.xy);
    int h = {size}.y;
    ivec2 q = ivec2(p.x, h - 1 - p.y);
    o = {fetch}.r;
}}
"
    )
}

unsafe fn compile(gl: &Gl, kind: u32, src: &str) -> Result<u32, String> {
    let s = (gl.glCreateShader)(kind);
    let (p, n) = (src.as_ptr(), src.len() as i32);
    (gl.glShaderSource)(s, 1, &p, &n);
    (gl.glCompileShader)(s);
    let mut ok = 0;
    (gl.glGetShaderiv)(s, GL_COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = vec![0u8; 4096];
        let mut len = 0;
        (gl.glGetShaderInfoLog)(s, buf.len() as i32, &mut len, buf.as_mut_ptr());
        (gl.glDeleteShader)(s);
        return Err(String::from_utf8_lossy(&buf[..len.max(0) as usize]).into_owned());
    }
    Ok(s)
}

unsafe fn program(gl: &Gl, fs: &str) -> Result<u32, String> {
    let v = compile(gl, GL_VERTEX_SHADER, VS)?;
    let f = compile(gl, GL_FRAGMENT_SHADER, fs).inspect_err(|_| (gl.glDeleteShader)(v))?;
    let p = (gl.glCreateProgram)();
    (gl.glAttachShader)(p, v);
    (gl.glAttachShader)(p, f);
    (gl.glLinkProgram)(p);
    (gl.glDeleteShader)(v);
    (gl.glDeleteShader)(f);
    let mut ok = 0;
    (gl.glGetProgramiv)(p, GL_LINK_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = vec![0u8; 4096];
        let mut len = 0;
        (gl.glGetProgramInfoLog)(p, buf.len() as i32, &mut len, buf.as_mut_ptr());
        (gl.glDeleteProgram)(p);
        return Err(String::from_utf8_lossy(&buf[..len.max(0) as usize]).into_owned());
    }
    Ok(p)
}

/// The GL state the copies change, as the app left it.
struct Saved {
    scissor: u8,
    srgb: u8,
    rasterizer_discard: u8,
    mask: [u8; 4],
    /// The depth pass's state (only when it runs).
    draw: Option<SavedDraw>,
}

struct SavedDraw {
    draw_fbo: i32,
    program: i32,
    vao: i32,
    viewport: [f32; 4],
    active: i32,
    /// Unit 0's texture for each of the four targets, and its sampler.
    textures: [i32; 4],
    sampler: i32,
    blend: u8,
    cull: u8,
    depth: u8,
    stencil: u8,
}

const TARGETS: [(u32, u32); 4] = [
    (GL_TEXTURE_2D, GL_TEXTURE_BINDING_2D),
    (GL_TEXTURE_2D_ARRAY, GL_TEXTURE_BINDING_2D_ARRAY),
    (GL_TEXTURE_2D_MULTISAMPLE, GL_TEXTURE_BINDING_2D_MULTISAMPLE),
    (GL_TEXTURE_2D_MULTISAMPLE_ARRAY, GL_TEXTURE_BINDING_2D_MULTISAMPLE_ARRAY),
];

fn set(gl: &Gl, cap: u32, on: u8) {
    unsafe {
        if on != 0 {
            (gl.glEnable)(cap)
        } else {
            (gl.glDisable)(cap)
        }
    }
}

fn set_i(gl: &Gl, cap: u32, on: u8) {
    unsafe {
        if on != 0 {
            (gl.glEnablei)(cap, 0)
        } else {
            (gl.glDisablei)(cap, 0)
        }
    }
}

impl Saved {
    unsafe fn take(gl: &Gl, depth: bool) -> Saved {
        let mut mask = [0u8; 4];
        (gl.glGetBooleani_v)(GL_COLOR_WRITEMASK, 0, mask.as_mut_ptr());
        let saved = Saved {
            scissor: (gl.glIsEnabledi)(GL_SCISSOR_TEST, 0),
            srgb: (gl.glIsEnabled)(GL_FRAMEBUFFER_SRGB),
            rasterizer_discard: (gl.glIsEnabled)(GL_RASTERIZER_DISCARD),
            mask,
            draw: depth.then(|| {
                let get = |what| {
                    let mut v = 0;
                    (gl.glGetIntegerv)(what, &mut v);
                    v
                };
                let mut viewport = [0f32; 4];
                (gl.glGetFloati_v)(GL_VIEWPORT, 0, viewport.as_mut_ptr());
                let active = get(GL_ACTIVE_TEXTURE);
                (gl.glActiveTexture)(GL_TEXTURE0);
                SavedDraw {
                    draw_fbo: get(GL_DRAW_FRAMEBUFFER_BINDING),
                    program: get(GL_CURRENT_PROGRAM),
                    vao: get(GL_VERTEX_ARRAY_BINDING),
                    viewport,
                    active,
                    textures: TARGETS.map(|(_, binding)| get(binding)),
                    sampler: get(GL_SAMPLER_BINDING),
                    blend: (gl.glIsEnabledi)(GL_BLEND, 0),
                    cull: (gl.glIsEnabled)(GL_CULL_FACE),
                    depth: (gl.glIsEnabled)(GL_DEPTH_TEST),
                    stencil: (gl.glIsEnabled)(GL_STENCIL_TEST),
                }
            }),
        };
        (gl.glDisablei)(GL_SCISSOR_TEST, 0);
        (gl.glDisable)(GL_FRAMEBUFFER_SRGB);
        (gl.glDisable)(GL_RASTERIZER_DISCARD);
        (gl.glColorMaski)(0, 1, 1, 1, 1);
        if depth {
            (gl.glDisablei)(GL_BLEND, 0);
            (gl.glDisable)(GL_CULL_FACE);
            (gl.glDisable)(GL_DEPTH_TEST);
            (gl.glDisable)(GL_STENCIL_TEST);
        }
        saved
    }

    unsafe fn restore(&self, gl: &Gl) {
        set_i(gl, GL_SCISSOR_TEST, self.scissor);
        set(gl, GL_FRAMEBUFFER_SRGB, self.srgb);
        set(gl, GL_RASTERIZER_DISCARD, self.rasterizer_discard);
        let m = self.mask;
        (gl.glColorMaski)(0, m[0], m[1], m[2], m[3]);
        if let Some(d) = &self.draw {
            (gl.glBindFramebuffer)(GL_DRAW_FRAMEBUFFER, d.draw_fbo as u32);
            (gl.glUseProgram)(d.program as u32);
            (gl.glBindVertexArray)(d.vao as u32);
            let v = d.viewport;
            (gl.glViewportIndexedf)(0, v[0], v[1], v[2], v[3]);
            (gl.glActiveTexture)(GL_TEXTURE0);
            for ((target, _), t) in TARGETS.iter().zip(d.textures) {
                (gl.glBindTexture)(*target, t as u32);
            }
            (gl.glBindSampler)(0, d.sampler as u32);
            (gl.glActiveTexture)(d.active as u32);
            set_i(gl, GL_BLEND, d.blend);
            set(gl, GL_CULL_FACE, d.cull);
            set(gl, GL_DEPTH_TEST, d.depth);
            set(gl, GL_STENCIL_TEST, d.stencil);
        }
    }
}

impl Bridge {
    /// The app's swapchain textures (made in its context), and a proxy for each.
    pub fn create_swapchain(
        &self,
        d11: &ID3D11Device,
        session: u64,
        ci: &xr::SwapchainCreateInfo,
    ) -> Result<SwapchainData, xr::Result> {
        let internal = ci.format as u32;
        let depth = DEPTH.contains(&internal);
        let proxy_format = match COLOR.iter().find(|c| c.0 == internal) {
            Some(c) => c.1,
            None if depth => DXGI_FORMAT_R32_FLOAT,
            None => return Err(xr::Result::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED),
        };
        if ci.face_count != 1 && ci.face_count != 6 || ci.width == 0 || ci.height == 0 {
            return Err(xr::Result::ERROR_VALIDATION_FAILURE);
        }
        if ci.face_count == 6 {
            xlog!("cube map swapchains are not supported for OpenGL apps");
            return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
        }
        let samples = ci.sample_count.max(1);
        let max = if depth { self.max_depth_samples } else { self.max_color_samples };
        if samples > 1 && (ci.mip_count > 1 || samples as i32 > max) {
            xlog!("swapchain: {samples} samples unsupported (format {internal:#x}, mips {}, max {max})", ci.mip_count);
            return Err(xr::Result::ERROR_FEATURE_UNSUPPORTED);
        }
        let layers = ci.array_size.max(1);
        let mips = ci.mip_count.max(1);
        let array = layers > 1;
        let target = match (samples > 1, array) {
            (false, false) => GL_TEXTURE_2D,
            (false, true) => GL_TEXTURE_2D_ARRAY,
            (true, false) => GL_TEXTURE_2D_MULTISAMPLE,
            (true, true) => GL_TEXTURE_2D_MULTISAMPLE_ARRAY,
        };
        let (w, h) = (ci.width as i32, ci.height as i32);
        let ctx = self.ctx.clone();
        let made = unsafe {
            ctx.with_context(|gl| -> Result<Images, String> {
                clear_errors(gl, "xrCreateSwapchain");
                let mut app = vec![0u32; 3];
                (gl.glCreateTextures)(target, 3, app.as_mut_ptr());
                for &t in &app {
                    match target {
                        GL_TEXTURE_2D => (gl.glTextureStorage2D)(t, mips as i32, internal, w, h),
                        GL_TEXTURE_2D_ARRAY => (gl.glTextureStorage3D)(t, mips as i32, internal, w, h, layers as i32),
                        GL_TEXTURE_2D_MULTISAMPLE => (gl.glTextureStorage2DMultisample)(t, samples as i32, internal, w, h, 1),
                        _ => (gl.glTextureStorage3DMultisample)(t, samples as i32, internal, w, h, layers as i32, 1),
                    }
                }
                let mut resolve = 0;
                if samples > 1 && !depth {
                    (gl.glCreateTextures)(GL_TEXTURE_2D, 1, &mut resolve);
                    (gl.glTextureStorage2D)(resolve, 1, internal, w, h);
                }
                let mut images = Images {
                    ctx: ctx.clone(),
                    app,
                    target,
                    samples,
                    depth,
                    width: ci.width,
                    height: ci.height,
                    layers,
                    resolve,
                    regs: Vec::new(),
                    slices: Vec::new(),
                    proxies: Vec::new(),
                };
                let err = (gl.glGetError)();
                if err != 0 {
                    return Err(format!("GL error {err:#x} making the textures"));
                }
                // On failure from here `images` unregisters what it holds.
                for _ in 0..3 {
                    let proxy = d3d_texture(d11, ci.width, ci.height, layers, proxy_format)?;
                    let slices: Vec<ID3D11Texture2D> = if array {
                        (0..layers).map(|_| d3d_texture(d11, ci.width, ci.height, 1, proxy_format)).collect::<Result<_, _>>()?
                    } else {
                        Vec::new()
                    };
                    let mut regs = Vec::new();
                    for tex in if array { slices.iter().collect::<Vec<_>>() } else { vec![&proxy] } {
                        let mut name = 0;
                        (gl.glGenTextures)(1, &mut name);
                        let handle = (gl.wglDXRegisterObjectNV)(ctx.device, tex.as_raw(), name, GL_TEXTURE_2D, WGL_ACCESS_WRITE_DISCARD_NV);
                        if handle == 0 {
                            (gl.glDeleteTextures)(1, &name);
                            images.regs.push(regs);
                            return Err(format!(
                                "wglDXRegisterObjectNV (DXGI format {}): {}",
                                proxy_format.0,
                                windows::core::Error::from_thread()
                            ));
                        }
                        regs.push(Reg { handle, name });
                    }
                    images.regs.push(regs);
                    images.slices.push(slices);
                    images.proxies.push(proxy);
                }
                Ok(images)
            })
        };
        let images = match made {
            Some(Ok(i)) => i,
            Some(Err(e)) => {
                xlog!("OpenGL swapchain ({}x{} x{layers}, format {internal:#x}): {e}", ci.width, ci.height);
                return Err(xr::Result::ERROR_RUNTIME_FAILURE);
            }
            None => {
                xlog!("xrCreateSwapchain: the app's GL context is not current");
                return Err(xr::Result::ERROR_RUNTIME_FAILURE);
            }
        };
        xlog!(
            "OpenGL swapchain {}x{} array {layers} mips {mips} samples {samples} format {internal:#x} usage {:?}",
            ci.width,
            ci.height,
            ci.usage_flags
        );
        Ok(SwapchainData {
            session,
            images: images.proxies.clone(),
            width: ci.width,
            height: ci.height,
            array_size: layers,
            faces: 1,
            // The D3D11 path sees the proxies: one mip, one sample.
            mip_count: 1,
            sample_count: 1,
            format: if depth { DXGI_FORMAT_D32_FLOAT } else { proxy_format },
            next_index: 0,
            acquired: Default::default(),
            last_released: None,
            vk: None,
            d12: None,
            gl: Some(images),
        })
    }

    /// The depth pass's program for a kind of texture (see depth_fs).
    unsafe fn depth_program(&mut self, kind: usize) -> Option<u32> {
        if self.programs[kind] == 0 {
            let gl = &self.ctx.gl;
            match program(gl, &depth_fs(kind)) {
                Ok(p) => self.programs[kind] = p,
                Err(e) => {
                    xlog!("OpenGL depth pass: {e}");
                    return None;
                }
            }
            if self.vao == 0 {
                (gl.glCreateVertexArrays)(1, &mut self.vao);
                (gl.glCreateSamplers)(1, &mut self.sampler);
                (gl.glSamplerParameteri)(self.sampler, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
                (gl.glSamplerParameteri)(self.sampler, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
                (gl.glSamplerParameteri)(self.sampler, GL_TEXTURE_COMPARE_MODE, 0);
            }
        }
        Some(self.programs[kind])
    }

    /// Copy this frame's images into their proxies, in the app's context
    /// (it is current during xrEndFrame), the right way up.
    pub fn copy(&mut self, sources: &[&EyeSource], context: &ID3D11DeviceContext) -> Result<(), String> {
        let mut copies: Vec<GlCopy> = Vec::new();
        for c in sources.iter().filter_map(|s| s.gl.as_ref()) {
            if !copies.contains(c) {
                copies.push(c.clone());
            }
        }
        if copies.is_empty() {
            return Ok(());
        }
        let ctx = self.ctx.clone();
        let gl = &ctx.gl;
        unsafe {
            if (gl.wglGetCurrentContext)() != ctx.hglrc {
                return Err("the session's GL context is not current at xrEndFrame".into());
            }
            let mut handles: Vec<isize> = Vec::new();
            for c in &copies {
                if !handles.contains(&c.reg.handle) {
                    handles.push(c.reg.handle);
                }
            }
            if (gl.wglDXLockObjectsNV)(ctx.device, handles.len() as i32, handles.as_mut_ptr()) == 0 {
                return Err(format!("wglDXLockObjectsNV failed: {}", windows::core::Error::from_thread()));
            }
            if !self.checked {
                clear_errors(gl, "xrEndFrame");
            }
            let any_depth = copies.iter().any(|c| c.depth);
            let saved = Saved::take(gl, any_depth);
            for c in &copies {
                if c.depth {
                    self.copy_depth(c);
                } else {
                    self.copy_colour(c);
                }
            }
            saved.restore(gl);
            if !self.checked {
                self.checked = true;
                let status = (gl.glCheckNamedFramebufferStatus)(self.draw_fbo, GL_DRAW_FRAMEBUFFER);
                let err = (gl.glGetError)();
                if err != 0 || status != GL_FRAMEBUFFER_COMPLETE {
                    xlog!("OpenGL frame copy: GL error {err:#x}, proxy framebuffer status {status:#x}");
                } else {
                    xlog!("OpenGL frame copy: first frame copied");
                }
            }
            // Detach the proxies before handing them back to D3D11.
            (gl.glNamedFramebufferTexture)(self.draw_fbo, GL_COLOR_ATTACHMENT0, 0, 0);
            (gl.glNamedFramebufferTexture)(self.read_fbo, GL_COLOR_ATTACHMENT0, 0, 0);
            (gl.wglDXUnlockObjectsNV)(ctx.device, handles.len() as i32, handles.as_mut_ptr());
            (gl.glFlush)();
            // Array layers: from their single-slice textures into the proxies.
            for c in &copies {
                if let Some((slice, proxy, layer)) = &c.slice {
                    context.CopySubresourceRegion(proxy, *layer, 0, 0, 0, slice, 0, None);
                }
            }
        }
        Ok(())
    }

    /// Attach the app's texture (its layer, mip 0) as the read framebuffer's colour.
    unsafe fn attach_app(&self, c: &GlCopy, texture: u32, layered: bool) {
        let gl = &self.ctx.gl;
        if layered {
            (gl.glNamedFramebufferTextureLayer)(self.read_fbo, GL_COLOR_ATTACHMENT0, texture, 0, c.layer as i32);
        } else {
            (gl.glNamedFramebufferTexture)(self.read_fbo, GL_COLOR_ATTACHMENT0, texture, 0);
        }
    }

    unsafe fn copy_colour(&self, c: &GlCopy) {
        let gl = &self.ctx.gl;
        let (w, h) = (c.width as i32, c.height as i32);
        let layered = matches!(c.target, GL_TEXTURE_2D_ARRAY | GL_TEXTURE_2D_MULTISAMPLE_ARRAY);
        self.attach_app(c, c.app, layered);
        if c.samples > 1 {
            // Resolve first: a resolving blit cannot flip.
            (gl.glNamedFramebufferTexture)(self.draw_fbo, GL_COLOR_ATTACHMENT0, c.resolve, 0);
            (gl.glBlitNamedFramebuffer)(self.read_fbo, self.draw_fbo, 0, 0, w, h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST as u32);
            self.attach_app(c, c.resolve, false);
        }
        (gl.glNamedFramebufferTexture)(self.draw_fbo, GL_COLOR_ATTACHMENT0, c.reg.name, 0);
        (gl.glBlitNamedFramebuffer)(self.read_fbo, self.draw_fbo, 0, 0, w, h, 0, h, w, 0, GL_COLOR_BUFFER_BIT, GL_NEAREST as u32);
    }

    unsafe fn copy_depth(&mut self, c: &GlCopy) {
        let kind = TARGETS.iter().position(|t| t.0 == c.target).unwrap_or(0);
        let Some(prog) = self.depth_program(kind) else { return };
        let gl = &self.ctx.gl;
        (gl.glNamedFramebufferTexture)(self.draw_fbo, GL_COLOR_ATTACHMENT0, c.reg.name, 0);
        (gl.glBindFramebuffer)(GL_DRAW_FRAMEBUFFER, self.draw_fbo);
        (gl.glViewportIndexedf)(0, 0.0, 0.0, c.width as f32, c.height as f32);
        (gl.glUseProgram)(prog);
        (gl.glProgramUniform1i)(prog, 0, c.layer as i32);
        (gl.glBindVertexArray)(self.vao);
        (gl.glActiveTexture)(GL_TEXTURE0);
        (gl.glBindTexture)(c.target, c.app);
        (gl.glBindSampler)(0, self.sampler);
        (gl.glDrawArrays)(GL_TRIANGLES, 0, 3);
    }
}
