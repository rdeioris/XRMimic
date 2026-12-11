//! The "headset": a desktop window on its own thread and its own D3D11 device.
//! It shows the latest submitted frame (both eyes side by side) and turns
//! mouse, keyboard and gamepad input into the simulated user's motion.

use crate::passthrough::Passthrough;
use crate::shared::Shared;
use crate::xlog;
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;
use windows::core::{s, w, Interface, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::XboxController::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use crate::runtimes::{self, RuntimeEntry};
use windows::core::HSTRING;
use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT, HBRUSH};
use xrmimic_core::sim::{ControllerInput, InputFrame, SimState, LEFT, RIGHT};

pub struct Window {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Window {
    /// `luid`: the app's graphics adapter (low, high part): the window
    /// opens the frames on the same one.
    pub fn spawn(luid: (u32, i32), sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> Window {
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("xrmimic-window".into())
            .spawn(move || {
                let luid = LUID { LowPart: luid.0, HighPart: luid.1 };
                let r = if d3d11() { run_d3d11(luid, sim, s) } else { run(luid, sim, s) };
                if let Err(e) = r {
                    xlog!("window thread failed: {e:?}");
                }
            })
            .ok();
        Window { shared, thread }
    }

    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// XRMIMIC_WINDOW=d3d11: the window as it was, drawn with Direct3D 11 (else
/// with compushady, crate::canvas).
pub(crate) fn d3d11() -> bool {
    std::env::var("XRMIMIC_WINDOW").is_ok_and(|v| v.eq_ignore_ascii_case("d3d11"))
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Look,
    Pan,
    /// Ctrl + left drag: move the active controller.
    Hand,
    /// Ctrl + right drag: turn it.
    HandTurn,
}

struct WinInput {
    keys: [bool; 256],
    mouse_dx: f32,
    mouse_dy: f32,
    pan_dx: f32,
    pan_dy: f32,
    zoom: f32,
    /// The active controller's own motion (see InputFrame::hand_dx).
    hand: [f32; 5],
    hand_reset: bool,
    /// A mouse drag in progress on the view: what it does and the last cursor position.
    drag: Option<(Drag, i32, i32)>,
    toggle: bool,
    resized: Option<(u32, u32)>,
    /// The runtime list is open (so a selection is a deliberate choice).
    dropped: bool,
    /// Runtime picked from the list, by index.
    choose: Option<usize>,
    refresh: bool,
    /// Take the headset off or put it back on (the toolbar button, P).
    presence: bool,
}

impl Default for WinInput {
    fn default() -> Self {
        WinInput {
            keys: [false; 256],
            mouse_dx: 0.0,
            mouse_dy: 0.0,
            pan_dx: 0.0,
            pan_dy: 0.0,
            zoom: 0.0,
            hand: [0.0; 5],
            hand_reset: false,
            drag: None,
            toggle: false,
            resized: None,
            dropped: false,
            choose: None,
            refresh: false,
            presence: false,
        }
    }
}

/// MK_CONTROL in a mouse message's wParam: Ctrl is held.
const MK_CONTROL: usize = 0x0008;
/// Height of the strip above the eye view that holds the runtime list.
const TOOLBAR: i32 = 34;
const ID_COMBO: usize = 100;
const ID_DEPTH: usize = 101;
const ID_CENTRE: usize = 102;
const ID_PANEL: usize = 103;
const ID_REPROJECT: usize = 104;
/// "Take off" / "Put on" (XR_EXT_user_presence).
const ID_PRESENCE: usize = 120;
/// Width of the toolbar's Take off / Put on button.
const PRESENCE_W: i32 = 70;
/// "Record" / "Stop rec": record the user as a script (crate::record); F9 too.
const ID_RECORD: usize = 121;
const RECORD_W: i32 = 70;
const ID_MASK: usize = 110;
/// Quad views: the width of the soft edge where a focus view blends into its
/// context view, as a fraction of the inset (the shader's fe.y).
const FOCUS_EDGE: f32 = 0.06;
/// The visibility mask's hidden mesh as the window draws it: its triangles'
/// corners (the shader's `mv` array) and how dark it leaves what it covers.
const MASK_VERTICES: usize = xrmimic_core::mask::SEGMENTS * 6;
const _: () = assert!(MASK_VERTICES == 384, "the shader's mv[384]");
/// Width of the toolbar's blend-mode label.
const BLEND_LABEL_W: i32 = 250;
/// Width of the panel on the right that holds the Logs, Device and Input tabs.
const PANEL_W: i32 = 600;
const BS_AUTOCHECKBOX: u32 = 0x0003;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const WM_RUNTIME_SWITCHED: u32 = WM_APP + 1;
const CBS_DROPDOWNLIST: u32 = 0x0003;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_RESETCONTENT: u32 = 0x014B;
const CB_SETCURSEL: u32 = 0x014E;
const CBN_SELCHANGE: u32 = 1;
const CBN_DROPDOWN: u32 = 7;
const CBN_CLOSEUP: u32 = 8;
const CBN_SELENDOK: u32 = 9;

#[derive(Clone, Copy)]
struct Hwnds {
    frame: HWND,
    view: HWND,
    combo: HWND,
    depth: HWND,
    centre: HWND,
    reproject: HWND,
    /// Dim what the visibility mask hides (XR_KHR_visibility_mask).
    mask: HWND,
    panel: HWND,
    /// The frame's blend mode: "Opaque", or where passthrough comes from.
    blend_label: HWND,
    /// Take the headset off / put it on.
    presence: HWND,
    /// Start or stop a recording.
    record: HWND,
}

thread_local! {
    static INPUT: RefCell<WinInput> = RefCell::new(WinInput::default());
    static SHARED: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
    static HWNDS: RefCell<Option<Hwnds>> = const { RefCell::new(None) };
    static ENTRIES: RefCell<Vec<RuntimeEntry>> = const { RefCell::new(Vec::new()) };
    /// The frame's client size, for laying out again when the panel toggles.
    static FRAME_SIZE: RefCell<(i32, i32)> = const { RefCell::new((0, 0)) };
}

/// Keys go back to the headset view (WASD), e.g. after a click in the panel.
pub(crate) unsafe fn focus_view() {
    if let Some(h) = hwnds() {
        let _ = SetFocus(Some(h.view));
    }
}

/// A drag on the scene is going on.
pub(crate) fn dragging() -> bool {
    with_input(|i| i.drag.is_some())
}

/// The picture's window has this size now.
pub(crate) fn resized(w: u32, h: u32) {
    with_input(|i| i.resized = Some((w, h)));
}

/// The keys drive the other hand.
pub(crate) fn switch_hand() {
    with_input(|i| i.toggle = true);
}

/// Take the headset off or put it back on.
pub(crate) fn toggle_presence() {
    with_input(|i| i.presence = true);
}

/// Closing the headset ends the session; the runtime destroys the window
/// once the app has ended it.
pub(crate) unsafe fn end_session(hwnd: HWND) {
    SHARED.with(|s| {
        if let Some(s) = s.borrow().as_ref() {
            s.close_requested.store(true, Ordering::SeqCst);
        }
    });
    let _ = ShowWindow(hwnd, SW_HIDE);
    end_drag();
}

unsafe fn panel_on() -> bool {
    hwnds().is_some_and(|h| SendMessageW(h.panel, BM_GETCHECK, None, None).0 == 1)
}

/// The headset view on the left, always shown, with the runtime list and its
/// checkboxes above it; the panel (Logs, Device, Input tabs) on the right.
unsafe fn layout_frame(w: i32, h: i32) {
    let Some(hw) = hwnds() else { return };
    FRAME_SIZE.with(|f| *f.borrow_mut() = (w, h));
    let on = panel_on();
    let panel_w = if on { PANEL_W.min(w - 240).max(0) } else { 0 };
    let view_w = (w - panel_w).max(1);
    let _ = MoveWindow(hw.view, 0, TOOLBAR, view_w, (h - TOOLBAR).max(1), true);
    // Right to left: Panel, Centre, Depth, Reproject, Mask, Take off, Record, the blend label.
    let _ = MoveWindow(hw.combo, 8, 6, (view_w - 8 - 416 - PRESENCE_W - RECORD_W - BLEND_LABEL_W).max(120), 320, true);
    let _ = MoveWindow(hw.blend_label, view_w - 404 - PRESENCE_W - RECORD_W - BLEND_LABEL_W, 10, BLEND_LABEL_W, 18, true);
    let _ = MoveWindow(hw.record, view_w - 398 - PRESENCE_W - RECORD_W, 6, RECORD_W, 24, true);
    let _ = MoveWindow(hw.presence, view_w - 392 - PRESENCE_W, 6, PRESENCE_W, 24, true);
    let _ = MoveWindow(hw.mask, view_w - 384, 8, 58, 20, true);
    let _ = MoveWindow(hw.reproject, view_w - 322, 8, 82, 20, true);
    let _ = MoveWindow(hw.depth, view_w - 236, 8, 64, 20, true);
    let _ = MoveWindow(hw.centre, view_w - 166, 8, 70, 20, true);
    let _ = MoveWindow(hw.panel, view_w - 90, 8, 80, 20, true);
    crate::logview::layout(view_w, panel_w, h, TOOLBAR);
    crate::devicetab::layout(view_w, panel_w, h, TOOLBAR);
    crate::inputtab::layout(view_w, panel_w, h, TOOLBAR);
    crate::logview::show_tabs(on);
    show_tab(if on { crate::logview::current_tab() } else { usize::MAX });
}

fn hwnds() -> Option<Hwnds> {
    HWNDS.with(|h| *h.borrow())
}

/// Refill the runtime list and select the system's active runtime.
unsafe fn fill_combo() {
    let Some(h) = hwnds() else { return };
    let entries = runtimes::list();
    SendMessageW(h.combo, CB_RESETCONTENT, None, None);
    let mut active = None;
    for (i, e) in entries.iter().enumerate() {
        let label = HSTRING::from(e.label().as_str());
        SendMessageW(h.combo, CB_ADDSTRING, None, Some(LPARAM(label.as_ptr() as isize)));
        if e.active {
            active = Some(i);
        }
    }
    let sel = active.map(|i| i as isize).unwrap_or(-1);
    SendMessageW(h.combo, CB_SETCURSEL, Some(WPARAM(sel as usize)), None);
    ENTRIES.with(|en| *en.borrow_mut() = entries);
}

fn with_input<R>(f: impl FnOnce(&mut WinInput) -> R) -> R {
    INPUT.with(|i| f(&mut i.borrow_mut()))
}

/// Cursor position in a mouse message (client coordinates, may be negative).
fn mouse_pos(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32)
}

/// Start a drag on the view. The cursor stays visible; Win32 capture keeps the
/// drag going if it leaves the window.
unsafe fn begin_drag(hwnd: HWND, kind: Drag, lp: LPARAM) {
    let _ = SetFocus(Some(hwnd));
    let (x, y) = mouse_pos(lp);
    with_input(|i| i.drag = Some((kind, x, y)));
    SetCapture(hwnd);
}

unsafe fn end_drag() {
    if with_input(|i| i.drag.take()).is_some() {
        let _ = ReleaseCapture();
    }
}

/// The panel's page: 0 = Logs, 1 = Device, 2 = Input (anything else: none,
/// the panel is hidden). The headset view stays visible either way.
unsafe fn show_tab(tab: usize) {
    crate::logview::show(tab == 0);
    crate::devicetab::show(tab == 1);
    crate::inputtab::show(tab == 2);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The interface over the scene has the first word.
    if let Some(r) = crate::glass::message(hwnd, msg, wp, lp) {
        return r;
    }
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = (wp.0 & 0xff) as usize;
            let repeat = lp.0 & (1 << 30) != 0;
            with_input(|i| {
                i.keys[vk] = true;
                if vk == VK_TAB.0 as usize && !repeat {
                    i.toggle = true;
                }
            });
            // R: the active controller follows the head again.
            if vk == b'R' as usize && !repeat {
                with_input(|i| i.hand_reset = true);
            }
            // H: put the controllers down / pick them up.
            if vk == b'H' as usize && !repeat {
                crate::inputtab::toggle_hands();
            }
            // P: take the headset off / put it back on.
            if vk == b'P' as usize && !repeat {
                with_input(|i| i.presence = true);
            }
            // F9: start or stop recording the user.
            if vk == VK_F9.0 as usize && !repeat {
                crate::record::toggle();
            }
            if msg == WM_SYSKEYDOWN && vk == VK_F4.0 as usize {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            LRESULT(0)
        }
        WM_KEYUP | WM_SYSKEYUP => {
            with_input(|i| i.keys[(wp.0 & 0xff) as usize] = false);
            LRESULT(0)
        }
        // On the view: left drag looks around, right drag pans, the wheel
        // zooms; with Ctrl they move and turn the active controller instead.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            if hwnds().is_some_and(|h| h.view == hwnd) || crate::glass::is(hwnd) {
                let ctrl = wp.0 & MK_CONTROL != 0;
                let kind = match (msg == WM_LBUTTONDOWN, ctrl) {
                    (true, false) => Drag::Look,
                    (false, false) => Drag::Pan,
                    (true, true) => Drag::Hand,
                    (false, true) => Drag::HandTurn,
                };
                begin_drag(hwnd, kind, lp);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_pos(lp);
            with_input(|i| {
                if let Some((kind, lx, ly)) = i.drag {
                    let (dx, dy) = ((x - lx) as f32, (y - ly) as f32);
                    match kind {
                        Drag::Look => {
                            i.mouse_dx += dx;
                            i.mouse_dy += dy;
                        }
                        Drag::Pan => {
                            i.pan_dx += dx;
                            i.pan_dy += dy;
                        }
                        Drag::Hand => {
                            i.hand[0] += dx;
                            i.hand[1] += dy;
                        }
                        Drag::HandTurn => {
                            i.hand[3] += dx;
                            i.hand[4] += dy;
                        }
                    }
                    i.drag = Some((kind, x, y));
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let kinds = if msg == WM_LBUTTONUP { [Drag::Look, Drag::Hand] } else { [Drag::Pan, Drag::HandTurn] };
            if with_input(|i| i.drag.is_some_and(|(k, _, _)| kinds.contains(&k))) {
                end_drag();
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with_input(|i| i.drag = None);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.0;
            if wp.0 & MK_CONTROL != 0 {
                with_input(|i| i.hand[2] += notches);
            } else {
                with_input(|i| i.zoom += notches);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            end_drag();
            with_input(|i| i.keys = [false; 256]);
            LRESULT(0)
        }
        WM_SIZE => {
            let (w, h) = ((lp.0 & 0xffff) as u32, ((lp.0 >> 16) & 0xffff) as u32);
            if hwnds().is_some_and(|hw| hw.frame == hwnd) {
                // The frame lays out its children; the view reports its own size.
                layout_frame(w as i32, h as i32);
                return LRESULT(0);
            }
            with_input(|i| i.resized = Some((w, h)));
            LRESULT(0)
        }
        WM_COMMAND if (wp.0 & 0xffff) == ID_COMBO => {
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            match code {
                CBN_DROPDOWN => {
                    with_input(|i| i.dropped = true);
                    fill_combo(); // pick up changes made by other tools
                }
                CBN_SELENDOK if with_input(|i| i.dropped) => {
                    let sel = SendMessageW(HWND(lp.0 as _), CB_GETCURSEL, None, None).0;
                    if sel >= 0 {
                        with_input(|i| i.choose = Some(sel as usize));
                    }
                }
                // Typing in the closed list (e.g. W/A/S/D) must not switch runtimes.
                CBN_SELCHANGE if !with_input(|i| i.dropped) => fill_combo(),
                CBN_CLOSEUP => {
                    with_input(|i| i.dropped = false);
                    if let Some(h) = hwnds() {
                        let _ = SetFocus(Some(h.view));
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND if (wp.0 & 0xffff) == ID_PRESENCE => {
            with_input(|i| i.presence = true);
            focus_view();
            LRESULT(0)
        }
        WM_COMMAND if (wp.0 & 0xffff) == ID_RECORD => {
            crate::record::toggle();
            focus_view();
            LRESULT(0)
        }
        WM_COMMAND if (wp.0 & 0xffff) == ID_PANEL => {
            let (w, h) = FRAME_SIZE.with(|f| *f.borrow());
            layout_frame(w, h);
            focus_view();
            LRESULT(0)
        }
        WM_COMMAND if matches!(wp.0 & 0xffff, ID_DEPTH | ID_CENTRE | ID_REPROJECT | ID_MASK) => {
            // The checkbox toggled itself; keys go back to the view (WASD).
            if let Some(h) = hwnds() {
                let _ = SetFocus(Some(h.view));
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            let id = wp.0 & 0xffff;
            if !crate::logview::on_command(id, code)
                && !crate::devicetab::on_command(id, code)
                && !crate::inputtab::on_command(id, code)
            {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            LRESULT(0)
        }
        WM_HSCROLL if lp.0 != 0 && crate::inputtab::on_scroll(HWND(lp.0 as _), wp.0 & 0xffff) => LRESULT(0),
        WM_NOTIFY => {
            if let Some(tab) = crate::logview::on_notify(lp) {
                show_tab(tab);
            }
            LRESULT(0)
        }
        WM_RUNTIME_SWITCHED => {
            with_input(|i| i.refresh = true);
            LRESULT(0)
        }
        WM_CLOSE => {
            end_session(hwnd);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

const SHADER: &str = r#"
Texture2D tex : register(t0);
SamplerState smp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    V o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = uv;
    return o;
}
// The projection layer (pb, psc, pbi: see Proj below).
cbuffer Proj : register(b4) { float4 pb; float4 psc; float4 pbi; };
float4 ps(V i) : SV_Target { return float4((tex.Sample(smp, i.uv) * psc + pbi).rgb, 1); }

// Quad and cylinder layers, placed by mvp, the texture's top row at the top.
// shape.x: 0 = quad (the unit square, sized by mvp), 1 = cylinder (shape.y =
// radius, shape.z = central angle, shape.w = height; math::cylinder_point).
// 2 = equirect (shape.y = radius, shape.z = horizontal angle, shape.w = upper
// angle, shape2.x = lower angle; math::equirect_point).
// 3 = cube (shape.y = half the cube's size): 36 vertices of a cube around
// the eye; the pixel shader looks the cube map up by direction.
// Drawn as a grid of cells of 6 vertices: 1 x 1 for a quad, 64 x 1 for a
// cylinder, 64 x 32 for an equirect, row by row.
// uvt: where the layer's (u, v) reads the texture, uv * uvt.xy + uvt.zw (an
// XR_KHR_composition_layer_equirect band; else (1, 1, 0, 0)). csc / cbi:
// XR_KHR_composition_layer_color_scale_bias, colour * csc + cbi.
cbuffer Layer : register(b0) { float4x4 mvp; float4 shape; float4 shape2; float4 uvt; float4 csc; float4 cbi; };
// dir.w = 1 for a cube: dir.xyz is then the direction in the layer's space.
// vz: the point's distance along the eye's view axis (clip w).
struct VQ { float4 pos : SV_Position; float2 uv : TEXCOORD0; float4 dir : TEXCOORD1; float vz : TEXCOORD2; };
VQ qvs(uint id : SV_VertexID) {
    VQ o;
    if (shape.x > 2.5) {
        // Faces -X +X -Y +Y -Z +Z as quads of corners (bit 0: +x, 1: +y, 2: +z).
        const uint quad[24] = { 0, 2, 6, 4,  1, 3, 7, 5,  0, 1, 5, 4,  2, 3, 7, 6,  0, 1, 3, 2,  4, 5, 7, 6 };
        const uint tri[6] = { 0, 1, 2, 0, 2, 3 };
        uint c = quad[(id / 6) * 4 + tri[id % 6]];
        float3 d = float3((c & 1) ? 1 : -1, (c & 2) ? 1 : -1, (c & 4) ? 1 : -1);
        o.pos = mul(mvp, float4(d * shape.y, 1));
        o.uv = float2(0, 0);
        o.dir = float4(d, 1);
        o.vz = o.pos.w;
        return o;
    }
    o.dir = float4(0, 0, 0, 0);
    const float2 corner[6] = { float2(0, 1), float2(0, 0), float2(1, 0),
                               float2(0, 1), float2(1, 0), float2(1, 1) };
    bool cyl = shape.x > 0.5 && shape.x < 1.5;
    bool eq = shape.x > 1.5;
    uint segs_x = (cyl || eq) ? 64 : 1;
    float segs_y = eq ? 32.0 : 1.0;
    uint cell = id / 6;
    float u = (float(cell % segs_x) + corner[id % 6].x) / float(segs_x);
    float v = (float(cell / segs_x) + corner[id % 6].y) / segs_y;
    float3 p;
    if (eq) {
        float th = (u - 0.5) * shape.z;
        float ph = shape.w - v * (shape.w - shape2.x);
        p = shape.y * float3(cos(ph) * sin(th), sin(ph), -cos(ph) * cos(th));
    } else if (cyl) {
        float a = (u - 0.5) * shape.z;
        p = float3(shape.y * sin(a), (0.5 - v) * shape.w, -shape.y * cos(a));
    } else {
        p = float3(u - 0.5, 0.5 - v, 0);
    }
    o.pos = mul(mvp, float4(p, 1));
    o.uv = float2(u, v);
    o.vz = o.pos.w;
    return o;
}
// XR_FB_composition_layer_depth_test: lt.x = 1 to test, lt.y = the
// XrCompareOpFB (0 never, 1 less, 2 equal, 3 less or equal, 4 greater, 5 not
// equal, 6 greater or equal, 7 always), comparing the layer's distance with
// the projection layer's at that pixel (nearer = less). lvp = the eye's
// viewport (x, y, w, h), lrect / linfo = its depth image as in the depth view.
cbuffer LayerDepth : register(b3) { float4 lt; float4 lrect; float4 linfo; float4 lvp; };
Texture2D<float> ldep : register(t3);
bool depth_pass(float4 pos, float vz) {
    if (lt.x < 0.5) return true;
    float2 uv = saturate((pos.xy - lvp.xy) / lvp.zw);
    float d = ldep.Load(int3(lrect.xy + uv * (lrect.zw - 1), 0));
    float z = saturate((d - linfo.x) / (linfo.y - linfo.x));
    float n = linfo.z, f = linfo.w, scene;
    if (isinf(n)) scene = f / max(z, 1e-6);
    else if (isinf(f)) scene = n / max(1 - z, 1e-6);
    else scene = n * f / (f - z * (f - n));
    bool eq = abs(vz - scene) <= 1e-3 * scene;
    uint op = (uint)(lt.y + 0.5);
    if (op == 0) return false;
    if (op == 1) return vz < scene && !eq;
    if (op == 2) return eq;
    if (op == 3) return vz < scene || eq;
    if (op == 4) return vz > scene && !eq;
    if (op == 5) return !eq;
    if (op == 6) return vz > scene || eq;
    return true;
}
// A cube's six faces sit side by side in the texture, +X -X +Y -Y +Z -Z;
// the standard cube lookup (math::cube_lookup) picks face and texel.
// Depth view: one eye's depth buffer as greys, nearer brighter
// (math::depth_distance, math::depth_shade). drect = the eye's rectangle in
// the texture (x, y, w, h texels), dinfo = (min, max, near, far).
cbuffer DepthView : register(b1) { float4 drect; float4 dinfo; };
Texture2D<float> dtex : register(t1);
float4 dps(V i) : SV_Target {
    float2 pix = drect.xy + saturate(i.uv) * (drect.zw - 1);
    float d = dtex.Load(int3(pix, 0));
    float z = saturate((d - dinfo.x) / (dinfo.y - dinfo.x));
    float n = dinfo.z, f = dinfo.w, dist;
    if (isinf(n)) dist = f / max(z, 1e-6);
    else if (isinf(f)) dist = n / max(1 - z, 1e-6);
    else dist = n * f / (f - z * (f - n));
    float g = 1 / (1 + 0.5 * max(dist, 0));
    return float4(g, g, g, 1);
}
// Centre view: a camera between the eyes (ctan = its tangents left, right,
// up, down; cq / cpos = its orientation and position, cpos.w = 1 when both
// eyes sent depth) reads the composed eyes in `tex` (left half, right half).
// Without depth each direction is read as if far away, from the left eye on
// the left and the right eye on the right (a soft seam between). With depth
// the centre ray is marched through each eye's depth buffer to the surface it
// hits, so near things land where the centre camera would see them.
// The same pass reprojects: the camera is then one eye where it is now
// (cpick.x = 0 left, 1 right: read that eye wherever it sees the point; -1
// for the centre view's blend), reading the frame drawn from older poses.
cbuffer Centre : register(b2) {
    float4 ctan; float4 cq; float4 cpos;
    float4 eq0; float4 eq1; float4 ep0; float4 ep1;
    float4 et0; float4 et1; float4 dr0; float4 dr1; float4 di0; float4 di1;
    float4 cpick;
};
Texture2D<float> cdep0 : register(t1);
Texture2D<float> cdep1 : register(t2);
float3 qrot(float4 q, float3 v) { float3 t = 2 * cross(q.xyz, v); return v + q.w * t + cross(q.xyz, t); }
float3 qinv(float4 q, float3 v) { return qrot(float4(-q.xyz, q.w), v); }
// Where a vector in eye e's own space lands in that eye (0..1), if it does.
bool eye_uv(int e, float3 local, out float2 uv) {
    float4 t = e == 0 ? et0 : et1;
    float z = -local.z;
    float2 tn = local.xy / max(z, 1e-6);
    uv = float2((tn.x - t.x) / (t.y - t.x), (t.z - tn.y) / (t.z - t.w));
    return z > 1e-6 && all(uv >= 0) && all(uv <= 1);
}
float3 to_eye(int e, float3 world) {
    return e == 0 ? qinv(eq0, world - ep0.xyz) : qinv(eq1, world - ep1.xyz);
}
float4 eye_colour(int e, float2 uv) {
    uint w, h;
    tex.GetDimensions(w, h);
    float ew = w * 0.5;
    uv.x = clamp(uv.x, 0.5 / ew, 1 - 0.5 / ew);
    return tex.SampleLevel(smp, float2((e + uv.x) * 0.5, uv.y), 0);
}
// Eye e's depth (planar, metres) at uv (math::depth_distance).
float scene_z(int e, float2 uv) {
    float4 r = e == 0 ? dr0 : dr1;
    float4 i = e == 0 ? di0 : di1;
    int3 pix = int3(r.xy + saturate(uv) * (r.zw - 1), 0);
    float d = e == 0 ? cdep0.Load(pix) : cdep1.Load(pix);
    float z = saturate((d - i.x) / (i.y - i.x));
    float n = i.z, f = i.w;
    if (isinf(n)) return f / max(z, 1e-6);
    if (isinf(f)) return n / max(1 - z, 1e-6);
    return n * f / (f - z * (f - n));
}
// March the centre ray o + dir * t (t = depth in the centre camera) through
// eye e, near to far, evenly in 1 / t. 1: it hits a surface (uv, t);
// 0: it passes behind something this eye sees in front (this eye cannot see
// that point); 2: nothing closer than 6.7 m: read it as far away.
int march(int e, float3 o, float3 dir, out float2 uv, out float t) {
    const int N = 64;
    const float s0 = 1 / 0.15;
    const float ds = s0 / N;
    float prev = s0 + ds;
    uv = float2(0, 0);
    t = 0;
    [loop] for (int k = 0; k < N; k++) {
        float s = s0 - k * ds;
        float3 l = to_eye(e, o + dir / s);
        float2 u;
        if (!eye_uv(e, l, u)) { prev = s; continue; }
        float zs = scene_z(e, u);
        if (1 / -l.z <= 1 / zs) {
            if (1 / zs - 1 / -l.z > 2.5 * ds) return 0;
            // Refine between the last point in front and this one.
            float a = prev, b = s;
            [loop] for (int j = 0; j < 6; j++) {
                float m = 0.5 * (a + b);
                float3 lm = to_eye(e, o + dir / m);
                float2 um;
                if (eye_uv(e, lm, um) && 1 / -lm.z <= 1 / scene_z(e, um)) b = m; else a = m;
            }
            eye_uv(e, to_eye(e, o + dir / b), uv);
            t = 1 / b;
            return 1;
        }
        prev = s;
    }
    // Nothing nearer than 6.7 m along the ray: read it as far away, unless
    // this eye sees something near in that direction (it is in the way).
    if (eye_uv(e, to_eye(e, o + dir * 1e4), uv) && scene_z(e, uv) < 0.9 / ds) return 0;
    return 2;
}
float4 cps(V i) : SV_Target {
    float2 p = saturate(i.uv);
    float3 dc = float3(lerp(ctan.x, ctan.y, p.x), lerp(ctan.z, ctan.w, p.y), -1);
    float3 dir = qrot(cq, dc);
    float wr = smoothstep(-0.05, 0.05, dc.x);
    float2 ul, ur;
    bool vl = eye_uv(0, qinv(eq0, dir), ul);
    bool vr = eye_uv(1, qinv(eq1, dir), ur);
    if (cpos.w > 0.5) {
        float2 hl, hr;
        float tl, tr;
        int ml = march(0, cpos.xyz, dir, hl, tl);
        int mr = march(1, cpos.xyz, dir, hr, tr);
        if (ml == 1 && mr == 1) {
            ul = hl; ur = hr; vl = true; vr = true;
            // The eyes disagree: one sees past an edge the other does not; the nearer hit wins.
            if (abs(tl - tr) > 0.1 * min(tl, tr)) wr = tr < tl ? 1 : 0;
        } else if (ml == 1) {
            ul = hl; vl = true; vr = false;
        } else if (mr == 1) {
            ur = hr; vr = true; vl = false;
        } else {
            vl = vl && ml != 0;
            vr = vr && mr != 0;
        }
    }
    if (cpick.x >= 0) {
        if (cpick.x < 0.5 && vl) wr = 0;
        else if (cpick.x > 0.5 && vr) wr = 1;
    }
    if (!vl && !vr) return float4(0, 0, 0, 1);
    if (!vl) wr = 1;
    if (!vr) wr = 0;
    float3 c = float3(0, 0, 0);
    if (wr < 1) c += (1 - wr) * eye_colour(0, ul).rgb;
    if (wr > 0) c += wr * eye_colour(1, ur).rgb;
    return float4(c, 1);
}
// Quad views (XR_VARJO_quad_views): one eye's focus view over its context
// view, at the field of view it was rendered for. fct / fft = the context and
// focus views' tangents (left, right, up, down), fq = the turn from the
// context eye's space to the focus eye's, fe.x = which half of `tex` holds
// this eye's focus view, fe.y = the soft edge's width (a fraction of the
// inset). The projection layer's colour scale and bias apply (psc, pbi).
cbuffer Focus : register(b7) { float4 fct; float4 fft; float4 fq; float4 fe; };
float4 fps(V i) : SV_Target {
    float2 p = saturate(i.uv);
    float3 d = qrot(fq, float3(lerp(fct.x, fct.y, p.x), lerp(fct.z, fct.w, p.y), -1));
    if (d.z > -1e-6) discard;
    float2 tn = d.xy / -d.z;
    float2 uv = float2((tn.x - fft.x) / (fft.y - fft.x), (fft.z - tn.y) / (fft.z - fft.w));
    if (any(uv < 0) || any(uv > 1)) discard;
    float2 m = min(uv, 1 - uv);
    float a = smoothstep(0, fe.y, min(m.x, m.y));
    uint w, h;
    tex.GetDimensions(w, h);
    float hw = w * 0.5;
    float2 t = clamp(uv, float2(0.5 / hw, 0.5 / h), float2(1 - 0.5 / hw, 1 - 0.5 / h));
    float4 c = tex.SampleLevel(smp, float2((fe.x + t.x) * 0.5, t.y), 0) * psc + pbi;
    return float4(c.rgb, a);
}
// shape2.w = 1: XR_EXT_composition_layer_inverted_alpha (alpha is 1 - a).
float4 inv_alpha(float4 c) { return (shape2.w > 0.5 ? float4(c.rgb, 1 - c.a) : c) * csc + cbi; }
float4 qps(VQ i) : SV_Target {
    if (!depth_pass(i.pos, i.vz)) discard;
    if (i.dir.w < 0.5) return inv_alpha(tex.Sample(smp, i.uv * uvt.xy + uvt.zw));
    float3 d = i.dir.xyz;
    float3 a = abs(d);
    float face, sc, tc, ma;
    if (a.x >= a.y && a.x >= a.z) {
        ma = a.x;
        if (d.x > 0) { face = 0; sc = -d.z; tc = -d.y; } else { face = 1; sc = d.z; tc = -d.y; }
    } else if (a.y >= a.z) {
        ma = a.y;
        if (d.y > 0) { face = 2; sc = d.x; tc = d.z; } else { face = 3; sc = d.x; tc = -d.z; }
    } else {
        ma = a.z;
        if (d.z > 0) { face = 4; sc = d.x; tc = -d.y; } else { face = 5; sc = -d.x; tc = -d.y; }
    }
    float2 uv = (float2(sc, tc) / ma + 1) * 0.5;
    uint w, h;
    tex.GetDimensions(w, h);
    float fw = w / 6.0;
    // Stay half a texel inside the face so filtering does not bleed into the next one.
    uv = clamp(uv, float2(0.5 / fw, 0.5 / h), float2(1 - 0.5 / fw, 1 - 0.5 / h));
    return inv_alpha(tex.SampleLevel(smp, float2((face + uv.x) / 6, uv.y), 0));
}
// Play-area boundary (bounded floor): four grid walls 2.5 m tall around the
// STAGE origin, shape.xy = half width and half depth, shape2.xyz = the head.
// Each wall shows only near the head, fading out by 1.2 m away.
struct VG { float4 pos : SV_Position; float3 world : TEXCOORD0; };
VG gvs(uint id : SV_VertexID) {
    const float2 c[4] = { float2(-1, -1), float2(1, -1), float2(1, 1), float2(-1, 1) };
    const float2 tri[6] = { float2(0, 0), float2(1, 0), float2(1, 1), float2(0, 0), float2(1, 1), float2(0, 1) };
    uint wall = id / 6;
    float2 t = tri[id % 6];
    float2 xz = lerp(c[wall] * shape.xy, c[(wall + 1) % 4] * shape.xy, t.x);
    float3 p = float3(xz.x, t.y * 2.5, xz.y);
    VG o;
    o.pos = mul(mvp, float4(p, 1));
    o.world = p;
    return o;
}
float4 gps(VG i) : SV_Target {
    float fade = saturate((1.2 - distance(i.world, shape2.xyz)) / 0.8);
    float2 q = float2(i.world.x + i.world.z, i.world.y) / 0.25;
    float2 g = abs(frac(q - 0.5) - 0.5) / max(fwidth(q), 1e-4);
    float grid = 1 - saturate(min(g.x, g.y));
    return float4(0.35, 0.7, 1.0, fade * (0.12 + 0.88 * grid));
}
// Passthrough: the projection layer over the real world. pb.x = how its alpha
// is read (0 ignored, 1 premultiplied, 2 straight), pb.y = 1: inverted alpha;
// psc / pbi: its XR_KHR_composition_layer_color_scale_bias (on the colour as
// read, its alpha inverted first).
// Out comes premultiplied colour and alpha, for an alpha-blend state (ONE,
// INV_SRC_ALPHA) or an additive one (ONE, ONE).
float4 pps(V i) : SV_Target {
    float4 c = tex.Sample(smp, i.uv);
    if (pb.y > 0.5) c.a = 1 - c.a;
    c = c * psc + pbi;
    float a = pb.x < 0.5 ? 1 : c.a;
    return float4(pb.x > 1.5 ? c.rgb * a : c.rgb, a);
}
// The real world behind a passthrough frame, for one eye: bq / bp = the eye's
// orientation and position (STAGE), bp.w = 1 for an sRGB target, bt = its
// tangents (left, right, up, down). A room around the STAGE origin (room.x /
// room.y = half its width / depth, room.z = its height) with a table and a
// door; or, where it covers, a head-locked camera picture (cam.x = 1, cam.yz
// = tangents of half its fields of view, cam.w = 1: mirrored).
cbuffer Backdrop : register(b5) { float4 bq; float4 bp; float4 bt; float4 room; float4 cam; };
Texture2D camtex : register(t4);
// Ray o + d t against a box: the entry (or exit, from inside) distance and normal.
bool box_hit(float3 o, float3 d, float3 lo, float3 hi, bool inside, out float t, out float3 n) {
    float3 inv = 1 / d;
    float3 t0 = (lo - o) * inv, t1 = (hi - o) * inv;
    float3 tn3 = min(t0, t1), tf3 = max(t0, t1);
    float tn = max(max(tn3.x, tn3.y), tn3.z), tf = min(min(tf3.x, tf3.y), tf3.z);
    n = float3(0, 0, 0);
    t = 0;
    if (tf < max(tn, 0)) return false;
    if (inside) {
        t = tf;
        if (tf == tf3.x) n = float3(-sign(d.x), 0, 0); else if (tf == tf3.y) n = float3(0, -sign(d.y), 0); else n = float3(0, 0, -sign(d.z));
    } else {
        if (tn <= 0) return false;
        t = tn;
        if (tn == tn3.x) n = float3(-sign(d.x), 0, 0); else if (tn == tn3.y) n = float3(0, -sign(d.y), 0); else n = float3(0, 0, -sign(d.z));
    }
    return true;
}
float grid_line(float2 q) {
    float2 g = abs(frac(q - 0.5) - 0.5) / max(fwidth(q), 1e-4);
    return 1 - saturate(min(g.x, g.y));
}
float3 room_colour(float3 o, float3 d) {
    float hw = room.x, hd = room.y, ht = room.z;
    float t;
    float3 n;
    if (!box_hit(o, d, float3(-hw, 0, -hd), float3(hw, ht, hd), true, t, n)) return float3(0.18, 0.18, 0.18);
    float3 p = o + d * t;
    float3 c;
    if (n.y > 0.5) {
        // Floor: light wood, a 0.5 m grid of seams.
        c = float3(0.52, 0.47, 0.41) * (1 - 0.35 * grid_line(p.xz / 0.5));
    } else if (n.y < -0.5) {
        c = float3(0.84, 0.84, 0.82);
    } else {
        c = float3(0.73, 0.72, 0.69);
        if (p.y < 0.1) c = float3(0.55, 0.54, 0.52); // skirting
        // A door on the front wall (-Z), left of centre.
        float dx = p.x + hw * 0.5;
        if (n.z > 0.5 && abs(dx) < 0.5 && p.y < 2.1) {
            c = (abs(dx) > 0.45 || p.y > 2.05) ? float3(0.85, 0.84, 0.8) : float3(0.47, 0.36, 0.27);
            if (length(float2(dx - 0.36, p.y - 1.0)) < 0.03) c = float3(0.75, 0.72, 0.6);
        }
        // A picture on the left wall.
        if (n.x > 0.5 && abs(p.z + 0.2) < 0.45 && abs(p.y - 1.55) < 0.3) c = float3(0.38, 0.5, 0.55);
    }
    // A table at the front right.
    float tt;
    float3 tn;
    float3 tlo = float3(min(hw * 0.3, hw - 0.9), 0, -hd + 0.15);
    float3 thi = float3(min(tlo.x + 1.0, hw - 0.1), 0.74, -hd + 0.85);
    if (box_hit(o, d, tlo, thi, false, tt, tn) && tt < t) {
        t = tt;
        n = tn;
        p = o + d * t;
        c = n.y > 0.5 ? float3(0.55, 0.42, 0.3) : float3(0.4, 0.3, 0.22);
    }
    // Light from the ceiling's middle, a little shadow in the corners.
    float3 l = float3(0, ht - 0.05, 0) - p;
    float lit = n.y < -0.5 ? 0.9 : 0.6 + 0.4 * saturate(dot(n, normalize(l))) / (1 + 0.08 * dot(l, l));
    float edge = min(min(hw - abs(p.x), hd - abs(p.z)), min(p.y, ht - p.y));
    lit *= 0.82 + 0.18 * saturate(edge / 0.4);
    return c * lit;
}
float4 bps(V i) : SV_Target {
    float2 uv = saturate(i.uv);
    float3 dl = float3(lerp(bt.x, bt.y, uv.x), lerp(bt.z, bt.w, uv.y), -1);
    float3 c;
    float2 cu = float2(0.5 + dl.x / (2 * cam.y), 0.5 - dl.y / (2 * cam.z));
    if (cam.w > 0.5) cu.x = 1 - cu.x;
    bool seen = cam.x > 0.5 && all(cu >= 0) && all(cu <= 1);
    if (seen) {
        c = camtex.SampleLevel(smp, cu, 0).rgb;
    } else {
        c = room_colour(bp.xyz, qrot(bq, dl));
        // Seen through cameras: a little grey, a little grain.
        float g = dot(c, float3(0.299, 0.587, 0.114));
        c = lerp(float3(g, g, g), c, 0.7);
        float2 px = floor(i.pos.xy);
        c += (frac(sin(dot(px, float2(12.9898, 78.233))) * 43758.5453) - 0.5) * 0.025;
        c = saturate(c);
        if (bp.w > 0.5) c = pow(c, 2.2);
    }
    return float4(c, 1);
}
// XR_KHR_visibility_mask: the hidden triangle mesh over one eye, dimmed.
// mtan = the eye's tangents (left, right, up, down) its viewport spans, mv =
// the triangles' corners (tangent x, y), three a triangle.
cbuffer Mask : register(b6) { float4 mtan; float4 mv[384]; }; // MASK_VERTICES
float4 mvs(uint id : SV_VertexID) : SV_Position {
    float2 t = mv[id].xy;
    return float4(2 * (t.x - mtan.x) / (mtan.y - mtan.x) - 1, 2 * (t.y - mtan.w) / (mtan.z - mtan.w) - 1, 0, 1);
}
float4 mps(float4 pos : SV_Position) : SV_Target { return float4(0, 0, 0, 0.6); } // MASK_DIM
"#;

unsafe fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<Vec<u8>> {
    let mut blob = None;
    let mut err = None;
    let r = D3DCompile(
        SHADER.as_ptr() as *const _,
        SHADER.len(),
        s!("xrmimic"),
        None,
        None,
        entry,
        target,
        0,
        0,
        &mut blob,
        Some(&mut err),
    );
    if let Err(e) = r {
        if let Some(err) = err {
            let msg = std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize());
            xlog!("shader: {}", String::from_utf8_lossy(msg));
        }
        return Err(e);
    }
    let blob = blob.unwrap();
    Ok(std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec())
}

/// Where in the window the picture goes, in pixels.
#[derive(Clone, Copy)]
struct Stage {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// The centre view's width over its height: square pixels, so the ratio of
/// its camera's tangent extents.
fn centre_aspect(views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)]) -> f32 {
    let (_, f) = xrmimic_core::math::centre_eye((&views[0].0, views[0].1), (&views[1].0, views[1].1));
    (f.right.tan() - f.left.tan()) / (f.up.tan() - f.down.tan())
}

/// The centre view's pass: one camera between the eyes (math::centre_eye)
/// reads the composed eyes, through their depth buffers when both sent one.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_centre(
    context: &ID3D11DeviceContext,
    rtv: &ID3D11RenderTargetView,
    comp: &(u32, u32, bool, ID3D11RenderTargetView, ID3D11ShaderResourceView),
    views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)],
    depth: &[crate::gfx::DepthSlot],
    opened_depth: &[Option<OpenedQuad>],
    latest: usize,
    stage: Stage,
    (vs, cps, cb): (Option<&ID3D11VertexShader>, Option<&ID3D11PixelShader>, &ID3D11Buffer),
) {
    use xrmimic_core::math::centre_eye;
    let (cpose, cfov) = centre_eye((&views[0].0, views[0].1), (&views[1].0, views[1].1));
    let aspect = centre_aspect(views);
    let (cw, ch) = (stage.w, stage.h);
    let (mut w, mut h) = (cw, cw / aspect);
    if h > ch {
        h = ch;
        w = ch * aspect;
    }
    let vp = D3D11_VIEWPORT {
        TopLeftX: stage.x + (cw - w) * 0.5,
        TopLeftY: stage.y + (ch - h) * 0.5,
        Width: w,
        Height: h,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    draw_view(context, rtv, comp, views, depth, opened_depth, latest, (&cpose, cfov), -1.0, vp, (vs, cps, cb));
}

/// One camera (`camera`, drawn into `vp`) reading the composed eyes, through
/// their depth buffers when both sent one: the centre view (`pick` -1), or
/// an eye reprojected to where it is now (`pick` = that eye).
#[allow(clippy::too_many_arguments)]
unsafe fn draw_view(
    context: &ID3D11DeviceContext,
    rtv: &ID3D11RenderTargetView,
    comp: &(u32, u32, bool, ID3D11RenderTargetView, ID3D11ShaderResourceView),
    views: &[(xrmimic_core::math::Pose, xrmimic_core::math::Fov)],
    depth: &[crate::gfx::DepthSlot],
    opened_depth: &[Option<OpenedQuad>],
    latest: usize,
    (cpose, cfov): (&xrmimic_core::math::Pose, xrmimic_core::math::Fov),
    pick: f32,
    vp: D3D11_VIEWPORT,
    (vs, cps, cb): (Option<&ID3D11VertexShader>, Option<&ID3D11PixelShader>, &ID3D11Buffer),
) {
    use xrmimic_core::math::{Fov, Pose};
    let tans = |f: Fov| [f.left.tan(), f.right.tan(), f.up.tan(), f.down.tan()];
    let ct = tans(cfov);
    // Both eyes' depth buffers, or none.
    let find = |e: usize| {
        depth
            .iter()
            .enumerate()
            .find(|(i, d)| d.eye == e && opened_depth.get(*i).is_some_and(|o| o.is_some()))
    };
    let (dl, dr) = (find(0), find(1));
    let has_depth = dl.is_some() && dr.is_some();
    let q4 = |p: &Pose| [p.orientation.x, p.orientation.y, p.orientation.z, p.orientation.w];
    let p4 = |p: &Pose, w: f32| [p.position.x, p.position.y, p.position.z, w];
    let rect = |d: Option<(usize, &crate::gfx::DepthSlot)>| {
        d.map(|(_, d)| [d.rect[0] as f32, d.rect[1] as f32, d.rect[2] as f32, d.rect[3] as f32]).unwrap_or([0.0; 4])
    };
    let info = |d: Option<(usize, &crate::gfx::DepthSlot)>| {
        d.map(|(_, d)| [d.info.min, d.info.max, d.info.near, d.info.far]).unwrap_or([0.0, 1.0, 1.0, 2.0])
    };
    let mut v: Vec<f32> = Vec::with_capacity(56);
    v.extend(ct);
    v.extend(q4(cpose));
    v.extend(p4(cpose, if has_depth { 1.0 } else { 0.0 }));
    v.extend(q4(&views[0].0));
    v.extend(q4(&views[1].0));
    v.extend(p4(&views[0].0, 0.0));
    v.extend(p4(&views[1].0, 0.0));
    v.extend(tans(views[0].1));
    v.extend(tans(views[1].1));
    v.extend(rect(dl));
    v.extend(rect(dr));
    v.extend(info(dl));
    v.extend(info(dr));
    v.extend([pick, 0.0, 0.0, 0.0]);
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    if context.Map(cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
        std::ptr::copy_nonoverlapping(v.as_ptr(), mapped.pData as *mut f32, v.len());
        context.Unmap(cb, 0);
    }
    context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
    context.RSSetViewports(Some(&[vp]));
    context.VSSetShader(vs, None);
    context.PSSetShader(cps, None);
    context.PSSetConstantBuffers(2, Some(&[Some(cb.clone())]));
    let depth_srv = |d: Option<(usize, &crate::gfx::DepthSlot)>| {
        d.and_then(|(i, _)| opened_depth[i].as_ref()).map(|o| o.srvs[latest % o.srvs.len()].clone())
    };
    let srvs = if has_depth { [Some(comp.4.clone()), depth_srv(dl), depth_srv(dr)] } else { [Some(comp.4.clone()), None, None] };
    context.PSSetShaderResources(0, Some(&srvs));
    context.Draw(3, 0);
    context.PSSetShaderResources(0, Some(&[None, None, None]));
}

struct OpenedQuad {
    generation: u64,
    srvs: Vec<ID3D11ShaderResourceView>,
}

/// A layer's picture with a full mip chain, so layers seen small or at a
/// slant are filtered instead of aliasing: the newest ring texture is copied
/// into mip 0 and the rest generated, once per new frame.
struct MippedLayer {
    generation: u64,
    rings: Vec<ID3D11Texture2D>,
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    /// The ring index last copied in (a new frame always moves it on).
    filled: Option<usize>,
}

/// A mipmapped copy of a ring texture's size and format, or None if the
/// format cannot have generated mips (the layer is then drawn from mip 0 only).
unsafe fn make_mipped(device: &ID3D11Device, ring: &ID3D11Texture2D) -> Option<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    ring.GetDesc(&mut d);
    if d.Width < 2 && d.Height < 2 {
        return None;
    }
    let desc = D3D11_TEXTURE2D_DESC {
        MipLevels: 0,
        ArraySize: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        ..d
    };
    let mut tex = None;
    if let Err(e) = device.CreateTexture2D(&desc, None, Some(&mut tex)) {
        xlog!("mipmapped layer texture {}x{} format {} failed: {e:?}", d.Width, d.Height, d.Format.0);
        return None;
    }
    let tex = tex?;
    let mut srv = None;
    device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
    Some((tex, srv?))
}

struct Opened {
    generation: u64,
    srvs: Vec<ID3D11ShaderResourceView>,
    fence: ID3D11Fence,
    aspect: f32,
    srgb_out: bool,
}

/// The window classes the window registers (the Input tab's pad among them).
const CLASSES: [PCWSTR; 3] = [w!("xrmimic-headset"), w!("xrmimic-view"), w!("xrmimic-pad")];

/// The plain Windows controls around the view (XRMIMIC_UI=classic, and tests
/// that photograph the window): the toolbar above it, the panel beside it.
unsafe fn classic_controls(
    hwnd: HWND,
    hinst: HINSTANCE,
    client_w: i32,
    snapshot: bool,
    shared: Arc<Shared>,
) -> windows::core::Result<Hwnds> {
    let combo = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("COMBOBOX"),
        None,
        WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST),
        312,
        6,
        840,
        320,
        Some(hwnd),
        Some(HMENU(ID_COMBO as _)),
        Some(hinst),
        None,
    )?;
    let font = GetStockObject(DEFAULT_GUI_FONT);
    SendMessageW(combo, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    // Depth view: each eye's depth buffer (XR_KHR_composition_layer_depth)
    // as greys instead of its colours.
    let depth_box = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Depth"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX),
        1164,
        8,
        70,
        20,
        Some(hwnd),
        Some(HMENU(ID_DEPTH as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(depth_box, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    // Tests only: start in the depth view.
    if std::env::var_os("XRMIMIC_TEST_DEPTH_VIEW").is_some_and(|v| v != "0") {
        SendMessageW(depth_box, BM_SETCHECK, Some(WPARAM(1)), None);
    }
    // Centre view: one picture from between the eyes instead of two.
    let centre_box = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Centre"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX),
        1240,
        8,
        70,
        20,
        Some(hwnd),
        Some(HMENU(ID_CENTRE as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(centre_box, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    if std::env::var_os("XRMIMIC_TEST_CENTRE_VIEW").is_some_and(|v| v != "0") {
        SendMessageW(centre_box, BM_SETCHECK, Some(WPARAM(1)), None);
    }
    // Reproject: each eye redrawn from where it is now (positional
    // timewarp through the depth buffers, rotation only without them).
    let reproject_box = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Reproject"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX),
        1160,
        8,
        82,
        20,
        Some(hwnd),
        Some(HMENU(ID_REPROJECT as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(reproject_box, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    if std::env::var_os("XRMIMIC_TEST_REPROJECT").is_some_and(|v| v != "0") {
        SendMessageW(reproject_box, BM_SETCHECK, Some(WPARAM(1)), None);
    }
    // Mask: dim what the visibility mask hides, the parts of each eye the
    // lenses do not show (on; tests that photograph the view start
    // without it unless XRMIMIC_TEST_MASK=1, as their pictures assume).
    let mask_box = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Mask"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX),
        1100,
        8,
        58,
        20,
        Some(hwnd),
        Some(HMENU(ID_MASK as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(mask_box, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    let mask_default = std::env::var("XRMIMIC_TEST_MASK").map(|v| v != "0").unwrap_or(!snapshot);
    SendMessageW(mask_box, BM_SETCHECK, Some(WPARAM(mask_default as usize)), None);
    // The panel with the Logs, Device and Input tabs; untick for a wider view.
    let panel_box = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Panel"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX),
        0,
        8,
        80,
        20,
        Some(hwnd),
        Some(HMENU(ID_PANEL as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(panel_box, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    // Tests that photograph the view start without the panel (their
    // pictures assume the view fills the window); tab tests keep it.
    let panel_default = std::env::var("XRMIMIC_TEST_PANEL")
        .map(|v| v != "0")
        .unwrap_or(!snapshot || std::env::var_os("XRMIMIC_TEST_TAB").is_some());
    SendMessageW(panel_box, BM_SETCHECK, Some(WPARAM(panel_default as usize)), None);
    // The frame's environment blend mode, and where passthrough comes from.
    let blend_label = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("STATIC"),
        w!(""),
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(0x2 | 0x80), // SS_RIGHT | SS_NOPREFIX
        0,
        10,
        BLEND_LABEL_W,
        18,
        Some(hwnd),
        None,
        Some(hinst),
        None,
    )?;
    SendMessageW(blend_label, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    // Take the headset off: the app loses focus (XR_EXT_user_presence); P too.
    let presence = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Take off"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        0,
        6,
        PRESENCE_W,
        24,
        Some(hwnd),
        Some(HMENU(ID_PRESENCE as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(presence, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    let record = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("BUTTON"),
        w!("Record"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        0,
        6,
        RECORD_W,
        24,
        Some(hwnd),
        Some(HMENU(ID_RECORD as _)),
        Some(hinst),
        None,
    )?;
    SendMessageW(record, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    let view = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("xrmimic-view"),
        None,
        WS_CHILD | WS_VISIBLE,
        0,
        TOOLBAR,
        1464,
        768,
        Some(hwnd),
        None,
        Some(hinst),
        None,
    )?;
    let made = Hwnds {
        frame: hwnd,
        view,
        combo,
        depth: depth_box,
        centre: centre_box,
        reproject: reproject_box,
        mask: mask_box,
        panel: panel_box,
        blend_label,
        presence,
        record,
    };
    HWNDS.with(|h| *h.borrow_mut() = Some(made));
    fill_combo();
    crate::logview::create(hwnd, hinst, windows::Win32::Graphics::Gdi::HFONT(font.0))?;
    crate::devicetab::create(hwnd, hinst, windows::Win32::Graphics::Gdi::HFONT(font.0))?;
    crate::inputtab::create(hwnd, hinst, windows::Win32::Graphics::Gdi::HFONT(font.0), shared)?;
    // The Input tab is the one shown first.
    crate::logview::select_tab(2);
    layout_frame(client_w, 768 + TOOLBAR);
    // Tests only: apply a preset through the Device tab, as a click would.
    if let Ok(p) = std::env::var("XRMIMIC_TEST_DEVICE_APPLY") {
        crate::devicetab::apply_preset_for_test(&p);
    }
    // Tests only: open on a given tab.
    if std::env::var("XRMIMIC_TEST_TAB").is_ok_and(|t| t == "input") {
        crate::logview::select_tab(2);
        show_tab(2);
    }
    if std::env::var("XRMIMIC_TEST_TAB").is_ok_and(|t| t == "device") {
        crate::logview::select_tab(1);
        show_tab(1);
    }
    if let Some(t) = std::env::var("XRMIMIC_TEST_TAB").ok().filter(|t| t.starts_with("logs")) {
        crate::logview::set_hide_per_frame(t == "logs-hide-frame");
        crate::logview::select_tab(0);
        show_tab(0);
    }
    Ok(made)
}

/// The headset's top-level window, made but not shown yet.
struct Frame {
    hwnd: HWND,
    hinst: HMODULE,
    client_w: i32,
    hidden: bool,
    posed: bool,
    glass_on: bool,
    /// Tests only: a snapshot of the window, taken off-screen.
    snapshot: Option<std::path::PathBuf>,
}

unsafe fn make_frame(shared: &Arc<Shared>) -> windows::core::Result<Frame> {
    SHARED.with(|s| *s.borrow_mut() = Some(shared.clone()));
    let hidden = std::env::var_os("XRMIMIC_HIDDEN").is_some_and(|v| v != "0");
    // The window classes belong to this DLL, not the app's EXE: an app
    // that unloads and reloads the runtime (Unity, at each XR restart) may
    // get it back at another address, and a class left registered under
    // the EXE would still point at the old copy's window procedure.
    let mut module = HMODULE::default();
    GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        PCWSTR(wndproc as *const u16),
        &mut module,
    )?;
    let hinst = module;
    for name in CLASSES {
        let _ = UnregisterClassW(name, Some(hinst.into()));
    }
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        hIcon: crate::icon::load(32).unwrap_or_default(),
        hIconSm: crate::icon::load(16).unwrap_or_default(),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hbrBackground: HBRUSH((15 + 1) as _), // COLOR_BTNFACE + 1,
        lpszClassName: w!("xrmimic-headset"),
        ..Default::default()
    };
    RegisterClassExW(&class);
    let view_class = WNDCLASSEXW { hbrBackground: HBRUSH::default(), lpszClassName: w!("xrmimic-view"), ..class };
    RegisterClassExW(&view_class);
    let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
    // Tests only: a snapshot of the window, taken off-screen.
    let snapshot = std::env::var_os("XRMIMIC_TEST_SNAPSHOT").map(std::path::PathBuf::from);
    let glass_on = crate::glass::wanted(snapshot.is_some());
    if glass_on {
        crate::glass::dpi_aware();
    }
    // The view as before (1464 wide) plus the panel, within the screen.
    let screen_w = GetSystemMetrics(SM_CXSCREEN);
    let client_w = (1464 + PANEL_W).min(screen_w * 95 / 100).max(1000);
    let mut r = RECT { left: 0, top: 0, right: client_w, bottom: 768 + TOOLBAR };
    let _ = AdjustWindowRect(&mut r, style, false);
    let posed = crate::glass::posed();
    let (x, y) = if posed { (-9000, -3000) } else { (CW_USEDEFAULT, CW_USEDEFAULT) };
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("xrmimic-headset"),
        w!("XRMimic"),
        style,
        x,
        y,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        Some(hinst.into()),
        None,
    )?;
    Ok(Frame { hwnd, hinst, client_w, hidden, posed, glass_on, snapshot })
}

/// The interface on the frame (glass, its renderer from `paint`, or the
/// plain controls), and the frame shown: (glass, controls, the window the
/// picture goes in).
unsafe fn dress_frame(
    f: &Frame,
    paint: impl FnOnce() -> windows::core::Result<crate::glass::Paint>,
    sim: &Arc<Mutex<SimState>>,
    shared: &Arc<Shared>,
) -> windows::core::Result<(Option<crate::glass::Glass>, Option<Hwnds>, HWND)> {
    let hwnd = f.hwnd;
    let mut glass = None;
    if f.glass_on {
        match paint().and_then(|p| crate::glass::Glass::new(hwnd, p, shared.clone(), sim.clone())) {
            Ok(g) => {
                g.place(!f.posed && !f.hidden);
                glass = Some(g);
            }
            Err(e) => xlog!("glass interface failed, using the plain one: {e:?}"),
        }
    }
    let classic = match glass {
        Some(_) => None,
        None => Some(classic_controls(hwnd, f.hinst.into(), f.client_w, f.snapshot.is_some(), shared.clone())?),
    };
    let view = classic.map_or(hwnd, |c| c.view);
    if !f.hidden || f.posed {
        let maximized = glass.as_ref().is_some_and(|g| g.maximized());
        let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNOACTIVATE });
    }
    // XRMIMIC_TOPMOST=1: keep the window above others (it opens without taking
    // focus, so otherwise it can start behind the window you are using).
    if std::env::var_os("XRMIMIC_TOPMOST").is_some_and(|v| v != "0") && !f.posed {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    Ok((glass, classic, view))
}

/// What both windows do around their drawing, frame after frame.
struct Round {
    hwnd: HWND,
    presence_shown: bool,
    record_shown: bool,
    logs_at: Instant,
    switch_result: Arc<Mutex<Option<Result<(), String>>>>,
    switching: bool,
    title_at: Instant,
    frames_at_title: u64,
    snapshot_at: Option<Instant>,
    /// Tests only: ask for a runtime switch once frames arrive, as a pick would.
    test_switch: Option<String>,
}

/// This frame's input, as the drawing needs it.
struct Turn {
    focused: bool,
    resized: Option<(u32, u32)>,
    active: usize,
    present: bool,
}

impl Round {
    fn new(hwnd: HWND) -> Round {
        Round {
            hwnd,
            presence_shown: true,
            record_shown: false,
            logs_at: Instant::now(),
            switch_result: Arc::default(),
            switching: false,
            title_at: Instant::now(),
            frames_at_title: 0,
            snapshot_at: None,
            test_switch: std::env::var("XRMIMIC_TEST_SWITCH_TO").ok(),
        }
    }

    /// Messages, runtime switches, the headset taken off, the user's input.
    unsafe fn input(
        &mut self,
        glass: &mut Option<crate::glass::Glass>,
        classic: Option<Hwnds>,
        sim: &Arc<Mutex<SimState>>,
        shared: &Arc<Shared>,
    ) -> Turn {
        let hwnd = self.hwnd;
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Runtime list: a pick switches the system runtime (UAC prompt) off-thread.
        let mut pick: Option<String> = None;
        if let Some(i) = with_input(|i| i.choose.take()) {
            match ENTRIES.with(|e| e.borrow().get(i).cloned()) {
                Some(e) if !e.active && !self.switching => pick = Some(e.manifest),
                _ => fill_combo(),
            }
        }
        if let Some(m) = glass.as_mut().and_then(|g| g.take_switch()).filter(|_| !self.switching) {
            pick = Some(m);
        }
        if !self.switching && self.test_switch.is_some() && shared.slot.lock().unwrap().frames > 0 {
            pick = pick.or_else(|| self.test_switch.take());
        }
        if let Some(manifest) = pick {
            self.switching = true;
            xlog!("switching the system runtime to {manifest}");
            let result = self.switch_result.clone();
            let frame = hwnd.0 as isize;
            std::thread::spawn(move || {
                let r = runtimes::set_active(&manifest);
                *result.lock().unwrap() = Some(r);
                let _ = PostMessageW(Some(HWND(frame as _)), WM_RUNTIME_SWITCHED, WPARAM(0), LPARAM(0));
            });
        }
        if with_input(|i| std::mem::take(&mut i.refresh)) {
            self.switching = false;
            let result = self.switch_result.lock().unwrap().take();
            match &result {
                Some(Ok(())) => xlog!("runtime switch: ok"),
                Some(Err(e)) => xlog!("runtime switch failed, unchanged: {e}"),
                None => {}
            }
            fill_combo();
            if let Some(g) = glass {
                g.switched(result);
            }
        }

        // Take off / put on: the session follows at the app's next xrPollEvent.
        if with_input(|i| std::mem::take(&mut i.presence)) {
            let mut s = sim.lock().unwrap();
            s.user_present = !s.user_present;
            xlog!("headset {} (window)", if s.user_present { "put on" } else { "taken off" });
        }
        let present = sim.lock().unwrap().user_present;
        if let Some(c) = classic.filter(|_| present != self.presence_shown) {
            self.presence_shown = present;
            let _ = SetWindowTextW(c.presence, if present { w!("Take off") } else { w!("Put on") });
        }
        // Recording (the button, F9 or the control API).
        let recording = crate::record::on();
        if let Some(c) = classic.filter(|_| recording != self.record_shown) {
            self.record_shown = recording;
            let _ = SetWindowTextW(c.record, if recording { w!("Stop rec") } else { w!("Record") });
        }
        if classic.is_some() {
            crate::inputtab::tick(sim);
        }
        // Input -> simulated user.
        let focused = GetForegroundWindow() == hwnd;
        let (frame, toggle, resized) = with_input(|i| {
            let f = input_frame(i, focused);
            i.mouse_dx = 0.0;
            i.mouse_dy = 0.0;
            i.pan_dx = 0.0;
            i.pan_dy = 0.0;
            i.zoom = 0.0;
            i.hand = [0.0; 5];
            i.hand_reset = false;
            (f, std::mem::take(&mut i.toggle), i.resized.take())
        });
        shared.input.lock().unwrap().update(&frame, toggle);
        let active = sim.lock().unwrap().active_controller;
        Turn { focused, resized, active, present }
    }

    /// How to show the eyes: the glass interface's choices, or the checkboxes.
    unsafe fn shown(glass: &Option<crate::glass::Glass>, classic: Option<Hwnds>) -> crate::glass::Views {
        match (glass, classic) {
            (Some(g), _) => g.views(),
            (None, Some(c)) => {
                let on = |b: HWND| SendMessageW(b, BM_GETCHECK, None, None).0 == 1;
                crate::glass::Views { depth: on(c.depth), centre: on(c.centre), reproject: on(c.reproject), mask: on(c.mask) }
            }
            _ => Default::default(),
        }
    }

    /// After the frame is shown: the control API's view switches and window
    /// pictures (`image`: the window's picture as it is now), the tests'
    /// snapshot, the logs, the title.
    unsafe fn after(
        &mut self,
        glass: &mut Option<crate::glass::Glass>,
        classic: Option<Hwnds>,
        shared: &Arc<Shared>,
        snapshot: &Option<std::path::PathBuf>,
        frames: u64,
        active: usize,
        image: impl Fn() -> Result<crate::shared::Image, String>,
    ) {
        let hwnd = self.hwnd;
        // The control API: views to switch, pictures of the window to take.
        let views = std::mem::take(&mut *shared.view_request.lock().unwrap());
        if let Some(g) = glass.as_mut() {
            g.request(views);
        }
        for (b, want) in classic.map(|c| [c.depth, c.centre, c.reproject]).into_iter().flatten().zip(views) {
            if let Some(on) = want {
                SendMessageW(b, BM_SETCHECK, Some(WPARAM(on as usize)), None);
            }
        }
        let waiting = std::mem::take(&mut *shared.window_requests.lock().unwrap());
        if !waiting.is_empty() {
            let image = image();
            for tx in waiting {
                let _ = tx.send(image.clone());
            }
        }
        if let Some(path) = snapshot {
            // Shortly after the first frame arrives, once.
            if frames > 0 && self.snapshot_at.is_none() {
                self.snapshot_at = Some(Instant::now());
            }
            // XRMIMIC_TEST_SNAPSHOT_DELAY: seconds after the first frame (0.8).
            let delay = std::env::var("XRMIMIC_TEST_SNAPSHOT_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(0.8f32);
            if self.snapshot_at.is_some_and(|t| t.elapsed().as_secs_f32() > delay) {
                let written = image().and_then(|i| crate::log::write_bmp(path, i.width, i.height, &i.bgra).map_err(|e| e.to_string()));
                match written {
                    Ok(()) => xlog!("window snapshot written to {}", path.display()),
                    Err(e) => xlog!("window snapshot failed: {e}"),
                }
                self.snapshot_at = Some(Instant::now() + std::time::Duration::from_secs(1 << 30));
            }
        }

        if panel_on() && crate::logview::current_tab() == 0 && self.logs_at.elapsed().as_millis() >= 150 {
            self.logs_at = Instant::now();
            crate::logview::refresh(false);
        }

        if self.title_at.elapsed().as_secs_f32() >= 0.5 {
            let secs = self.title_at.elapsed().as_secs_f32();
            let fps = (frames - self.frames_at_title) as f32 / secs;
            self.frames_at_title = frames;
            self.title_at = Instant::now();
            let app = shared.app_name.lock().unwrap().clone();
            let hand = if active == LEFT { "LEFT" } else { "RIGHT" };

            let title = if self.switching {
                "XRMimic - switching the system OpenXR runtime (answer the Windows prompt)".to_string()
            } else if glass.is_some() {
                if app.is_empty() { "XRMimic".to_string() } else { format!("XRMimic - {app}") }
            } else {
                format!(
                    "XRMimic - {app} - {fps:.0} fps - left-drag look, right-drag pan, wheel zoom, WASD/QE move - {hand} controller (Tab; F/G trigger/grip; Ctrl+drag/wheel moves it, R returns it)"
                )
            };
            let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
            let _ = SetWindowTextW(hwnd, windows::core::PCWSTR(wide.as_ptr()));
        }
    }

    /// The window is closing.
    unsafe fn close(self, hinst: HMODULE, glass: Option<crate::glass::Glass>) {
        end_drag();
        drop(glass);
        let _ = DestroyWindow(self.hwnd);
        for name in CLASSES {
            let _ = UnregisterClassW(name, Some(hinst.into()));
        }
        xlog!("window closed");
    }
}

fn run_d3d11(luid: LUID, sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> windows::core::Result<()> {
    unsafe {
        let f = make_frame(&shared)?;
        let (hwnd, hidden, posed) = (f.hwnd, f.hidden, f.posed);
        let _ = posed;
        // Own device on the app's adapter, so the shared texture opens directly.
        let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid)?;
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = device.unwrap();
        let device1: ID3D11Device1 = device.cast()?;
        let device5: ID3D11Device5 = device.cast()?;
        let context: ID3D11DeviceContext = context.unwrap();
        let context4: ID3D11DeviceContext4 = context.cast()?;

        // The interface: glass, or the plain controls.
        let (mut glass, classic, view) =
            dress_frame(&f, || Ok(crate::glass::Paint::D3d11(xrmimic_ui::win::Renderer::new(&device)?)), &sim, &shared)?;
        let mut round = Round::new(hwnd);

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let swapchain = factory.CreateSwapChainForHwnd(&device, view, &sc_desc, None, None)?;
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

        let vs_code = compile(s!("vs"), s!("vs_5_0"))?;
        let ps_code = compile(s!("ps"), s!("ps_5_0"))?;
        let qvs_code = compile(s!("qvs"), s!("vs_5_0"))?;
        let qps_code = compile(s!("qps"), s!("ps_5_0"))?;
        let gvs_code = compile(s!("gvs"), s!("vs_5_0"))?;
        let gps_code = compile(s!("gps"), s!("ps_5_0"))?;
        let dps_code = compile(s!("dps"), s!("ps_5_0"))?;
        let pps_code = compile(s!("pps"), s!("ps_5_0"))?;
        let bps_code = compile(s!("bps"), s!("ps_5_0"))?;
        let mvs_code = compile(s!("mvs"), s!("vs_5_0"))?;
        let mps_code = compile(s!("mps"), s!("ps_5_0"))?;
        let fps_code = compile(s!("fps"), s!("ps_5_0"))?;
        // The centre view's shader is compiled the first time it is needed.
        let mut cps: Option<ID3D11PixelShader> = None;
        let mut centre_cb = None;
        device.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: 14 * 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut centre_cb),
        )?;
        let centre_cb = centre_cb.unwrap();
        // The centre view's off-screen picture: both eyes side by side, with
        // their layers, at eye resolution. (width, height, sRGB, target, read),
        // and a plain (UNORM) target on it for what the window computes itself.
        type Comp = (u32, u32, bool, ID3D11RenderTargetView, ID3D11ShaderResourceView);
        let make_comp = |w: u32, h: u32, srgb: bool| -> windows::core::Result<(Comp, ID3D11RenderTargetView)> {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            device.CreateTexture2D(&desc, None, Some(&mut tex))?;
            let tex = tex.unwrap();
            let f = if srgb { DXGI_FORMAT_B8G8R8A8_UNORM_SRGB } else { DXGI_FORMAT_B8G8R8A8_UNORM };
            let rd = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: f,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
            };
            let mut rtv = None;
            device.CreateRenderTargetView(&tex, Some(&rd), Some(&mut rtv))?;
            let sd = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: f,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 },
                },
            };
            let mut srv = None;
            device.CreateShaderResourceView(&tex, Some(&sd), Some(&mut srv))?;
            let pd = D3D11_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..rd };
            let mut plain = None;
            device.CreateRenderTargetView(&tex, Some(&pd), Some(&mut plain))?;
            Ok(((w, h, srgb, rtv.unwrap(), srv.unwrap()), plain.unwrap()))
        };
        let mut comp: Option<Comp> = None;
        let mut comp_plain: Option<ID3D11RenderTargetView> = None;
        let mut dps = None;
        device.CreatePixelShader(&dps_code, None, Some(&mut dps))?;
        let mut depth_cb = None;
        device.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: 32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut depth_cb),
        )?;
        let depth_cb = depth_cb.unwrap();
        let mut opened_depth: Vec<Option<OpenedQuad>> = Vec::new();
        // Which way up the app's depth is (crate::depthwatch), made on first use.
        let mut depth_watch: Option<Option<crate::depthwatch::DepthWatch>> = None;
        let mut qvs = None;
        let mut qps = None;
        device.CreateVertexShader(&qvs_code, None, Some(&mut qvs))?;
        device.CreatePixelShader(&qps_code, None, Some(&mut qps))?;
        let (mut gvs, mut gps) = (None, None);
        device.CreateVertexShader(&gvs_code, None, Some(&mut gvs))?;
        device.CreatePixelShader(&gps_code, None, Some(&mut gps))?;
        // Quad layer state: a matrix per draw, no culling, three blend modes.
        let mut quad_cb = None;
        device.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: 144,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut quad_cb),
        )?;
        let quad_cb = quad_cb.unwrap();
        let mut layer_depth_cb = None;
        device.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: 4 * 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut layer_depth_cb),
        )?;
        let layer_depth_cb = layer_depth_cb.unwrap();
        let mut no_cull = None;
        device.CreateRasterizerState(
            &D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            Some(&mut no_cull),
        )?;
        let blend_state = |src: D3D11_BLEND| -> windows::core::Result<Option<ID3D11BlendState>> {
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
            Ok(s)
        };
        let premultiplied = blend_state(D3D11_BLEND_ONE)?;
        // Passthrough: the projection layer over the backdrop (crate::shared::FrameBlend).
        let additive = {
            let mut desc = D3D11_BLEND_DESC::default();
            desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_ONE,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut s = None;
            device.CreateBlendState(&desc, Some(&mut s))?;
            s
        };
        let (mut pps, mut bps) = (None, None);
        device.CreatePixelShader(&pps_code, None, Some(&mut pps))?;
        device.CreatePixelShader(&bps_code, None, Some(&mut bps))?;
        let dynamic_cb = |bytes: u32| -> windows::core::Result<ID3D11Buffer> {
            let mut b = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: bytes,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut b),
            )?;
            Ok(b.unwrap())
        };
        let proj_cb = dynamic_cb(3 * 16)?;
        let mask_cb = dynamic_cb((1 + MASK_VERTICES as u32) * 16)?;
        let (mut mvs, mut mps) = (None, None);
        device.CreateVertexShader(&mvs_code, None, Some(&mut mvs))?;
        device.CreatePixelShader(&mps_code, None, Some(&mut mps))?;
        let backdrop_cb = dynamic_cb(5 * 16)?;
        // Quad views: the focus views' pass, its constants, and their textures.
        let mut fps = None;
        device.CreatePixelShader(&fps_code, None, Some(&mut fps))?;
        let focus_cb = dynamic_cb(4 * 16)?;
        let mut opened_focus: Option<OpenedQuad> = None;
        let mut passthrough = Passthrough::new();
        let straight = blend_state(D3D11_BLEND_SRC_ALPHA)?;
        let mut opened_quads: Vec<Option<OpenedQuad>> = Vec::new();
        let mut mipped_quads: Vec<Option<MippedLayer>> = Vec::new();
        let mut vs = None;
        let mut ps = None;
        device.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
        device.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
        let sdesc = D3D11_SAMPLER_DESC {
            // Anisotropic: layers are often seen at a slant (a cylinder's sides,
            // an equirect band); trilinear between the layers' mips.
            Filter: D3D11_FILTER_ANISOTROPIC,
            MaxAnisotropy: 8,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        device.CreateSamplerState(&sdesc, Some(&mut sampler))?;

        let mut opened: Option<Opened> = None;
        let mut size = {
            let mut r = RECT::default();
            let _ = GetClientRect(view, &mut r);
            (r.right.max(1) as u32, r.bottom.max(1) as u32)
        };
        xlog!("window up (hidden: {hidden})");

        while !shared.stop.load(Ordering::SeqCst) {
            let Turn { focused, resized, active, present } = round.input(&mut glass, classic, &sim, &shared);

            if let Some((w, h)) = resized {
                if w > 0 && h > 0 && (w, h) != size {
                    size = (w, h);
                    if let Some(g) = &mut glass {
                        g.release();
                    }
                    let _ = swapchain.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0));
                }
            }

            // (Re)open the shared texture when the runtime made a new one.
            let (handles, fence_handle, latest, latest_value, generation, eye_w, eye_h, format, frames, views, quads) = {
                let s = shared.slot.lock().unwrap();
                (
                    s.handles.clone(),
                    s.fence,
                    s.latest,
                    s.latest_value,
                    s.generation,
                    s.eye_w,
                    s.eye_h,
                    s.format,
                    s.frames,
                    s.views.clone(),
                    s.quads.clone(),
                )
            };
            // Depth buffers' textures, likewise, read through their depth format.
            let depth = shared.slot.lock().unwrap().depth.clone();
            let blend = shared.slot.lock().unwrap().blend;
            let focus = shared.slot.lock().unwrap().focus.clone();
            // The focus views' textures (XR_VARJO_quad_views), likewise.
            if let Some(f) = &focus {
                if opened_focus.as_ref().map(|o| o.generation) != Some(f.generation) {
                    let mut srvs = Vec::new();
                    for h in &f.handles {
                        let srv = device1.OpenSharedResource1::<ID3D11Texture2D>(HANDLE(*h as _)).and_then(|tex| {
                            let mut srv = None;
                            device.CreateShaderResourceView(&tex, None, Some(&mut srv)).map(|()| srv.unwrap())
                        });
                        match srv {
                            Ok(s) => srvs.push(s),
                            Err(e) => {
                                xlog!("opening the focus views failed: {e:?}");
                                break;
                            }
                        }
                    }
                    opened_focus =
                        (srvs.len() == f.handles.len()).then_some(OpenedQuad { generation: f.generation, srvs });
                }
            }
            if let (true, Some(c)) = (passthrough.tick(blend, frames), classic) {
                let _ = SetWindowTextW(c.blend_label, &HSTRING::from(passthrough.label()));
            }
            passthrough.upload(&device);
            crate::devicetab::sync();
            opened_depth.resize_with(depth.len(), || None);
            for (i, d) in depth.iter().enumerate() {
                if opened_depth[i].as_ref().map(|o| o.generation) == Some(d.generation) {
                    continue;
                }
                let sd = D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT(d.srv_format),
                    ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 },
                    },
                };
                let mut srvs = Vec::new();
                for h in &d.handles {
                    let srv = device1.OpenSharedResource1::<ID3D11Texture2D>(HANDLE(*h as _)).and_then(|tex| {
                        let mut srv = None;
                        device.CreateShaderResourceView(&tex, Some(&sd), Some(&mut srv)).map(|()| srv.unwrap())
                    });
                    match srv {
                        Ok(s) => srvs.push(s),
                        Err(e) => {
                            xlog!("opening depth buffer {i} failed: {e:?}");
                            break;
                        }
                    }
                }
                opened_depth[i] =
                    (srvs.len() == d.handles.len()).then_some(OpenedQuad { generation: d.generation, srvs });
            }
            // Quad layers' textures, (re)opened when the runtime made new ones.
            opened_quads.resize_with(quads.len(), || None);
            mipped_quads.resize_with(quads.len(), || None);
            for (i, q) in quads.iter().enumerate() {
                if opened_quads[i].as_ref().map(|o| o.generation) == Some(q.generation) {
                    continue;
                }
                let mut srvs = Vec::new();
                let mut rings = Vec::new();
                for h in &q.handles {
                    let srv = device1
                        .OpenSharedResource1::<ID3D11Texture2D>(HANDLE(*h as _))
                        .and_then(|tex| {
                            let mut srv = None;
                            device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
                            rings.push(tex);
                            Ok(srv.unwrap())
                        });
                    match srv {
                        Ok(s) => srvs.push(s),
                        Err(e) => {
                            xlog!("opening quad layer {i} failed: {e:?}");
                            break;
                        }
                    }
                }
                let ok = srvs.len() == q.handles.len();
                opened_quads[i] = ok.then_some(OpenedQuad { generation: q.generation, srvs });
                // Cube maps keep mip 0: their faces sit side by side, and smaller
                // mips would bleed one face into the next.
                let cube = matches!(q.meta.shape, crate::shared::Shape::Cube);
                mipped_quads[i] = if ok && !cube {
                    make_mipped(&device, &rings[0]).map(|(tex, srv)| MippedLayer {
                        generation: q.generation,
                        rings,
                        tex,
                        srv,
                        filled: None,
                    })
                } else {
                    None
                };
            }
            if generation != 0 && opened.as_ref().map(|o| o.generation) != Some(generation) {
                let open = || -> windows::core::Result<(Vec<ID3D11ShaderResourceView>, ID3D11Fence)> {
                    let mut srvs = Vec::new();
                    for h in &handles {
                        let tex: ID3D11Texture2D = device1.OpenSharedResource1(HANDLE(*h as _))?;
                        let mut srv = None;
                        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
                        srvs.push(srv.unwrap());
                    }
                    let mut fence: Option<ID3D11Fence> = None;
                    device5.OpenSharedFence(HANDLE(fence_handle as _), &mut fence)?;
                    Ok((srvs, fence.unwrap()))
                };
                match open() {
                    Ok((srvs, fence)) => {
                        let f = DXGI_FORMAT(format);
                        let srgb_out = matches!(
                            f,
                            DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
                                | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
                                | DXGI_FORMAT_R16G16B16A16_FLOAT
                        );
                        opened = Some(Opened {
                            generation,
                            srvs,
                            fence,
                            aspect: (eye_w * 2) as f32 / eye_h.max(1) as f32,
                            srgb_out,
                        });
                        xlog!("window opened frame texture generation {generation}");
                    }
                    Err(e) => xlog!("OpenSharedResource1 failed: {e:?}"),
                }
            }

            let shown = Round::shown(&glass, classic);
            // Where: the whole view, or the place the interface leaves.
            let stage = match &mut glass {
                Some(g) => {
                    let eyes = opened.as_ref().filter(|_| latest_value > 0).map(|o| o.aspect);
                    let r = g.frame(crate::glass::Now {
                        aspect: if shown.centre && views.len() == 2 { eyes.map(|_| centre_aspect(&views)) } else { eyes },
                        blend: passthrough.label(),
                        frames,
                        active,
                        present,
                        focused,
                        switching: round.switching,
                    });
                    Stage { x: r.x, y: r.y, w: r.w, h: r.h }
                }
                None => Stage { x: 0.0, y: 0.0, w: size.0 as f32, h: size.1 as f32 },
            };

            // Draw.
            let back: ID3D11Texture2D = swapchain.GetBuffer(0)?;
            let srgb = opened.as_ref().is_some_and(|o| o.srgb_out);
            let rtv_desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: if srgb { DXGI_FORMAT_B8G8R8A8_UNORM_SRGB } else { DXGI_FORMAT_B8G8R8A8_UNORM },
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
            };
            let mut rtv = None;
            device.CreateRenderTargetView(&back, Some(&rtv_desc), Some(&mut rtv))?;
            let rtv = rtv.unwrap();
            // What the window computes itself (the background, the Depth view,
            // the mask, the boundary, the backdrop, the haptics bars) goes
            // through a plain UNORM view: its values land as they are, whatever
            // the eyes' format (an sRGB view would encode them).
            let rtv_plain = if srgb {
                let d = D3D11_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..rtv_desc };
                let mut p = None;
                device.CreateRenderTargetView(&back, Some(&d), Some(&mut p))?;
                p.unwrap()
            } else {
                rtv.clone()
            };
            match &mut glass {
                Some(g) => g.under(&back, &rtv_plain),
                None => context.ClearRenderTargetView(&rtv_plain, &[0.06, 0.07, 0.09, 1.0]),
            }
            if let Some(o) = &opened {
                let (cw, ch) = (stage.w, stage.h);
                let (mut vw, mut vh) = (cw, cw / o.aspect);
                if vh > ch {
                    vh = ch;
                    vw = ch * o.aspect;
                }
                let vp = D3D11_VIEWPORT {
                    TopLeftX: stage.x + (cw - vw) * 0.5,
                    TopLeftY: stage.y + (ch - vh) * 0.5,
                    Width: vw,
                    Height: vh,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                // Centre view: everything below is drawn off-screen at eye
                // resolution, then one camera between the eyes reads it.
                let centre_on = shown.centre && views.len() == 2;
                let reproject_on = !centre_on && shown.reproject && views.len() == 2;
                // Both draw the eyes off-screen first, then read them back.
                let centre_on = centre_on || reproject_on;
                if centre_on && comp.as_ref().map(|c| (c.0, c.1, c.2)) != Some((eye_w * 2, eye_h, o.srgb_out)) {
                    comp = match make_comp(eye_w * 2, eye_h, o.srgb_out) {
                        Ok((c, plain)) => {
                            comp_plain = Some(plain);
                            Some(c)
                        }
                        Err(e) => {
                            xlog!("centre view texture failed: {e:?}");
                            None
                        }
                    };
                }
                if centre_on && cps.is_none() {
                    let t = Instant::now();
                    match compile(s!("cps"), s!("ps_5_0")) {
                        Ok(code) => {
                            let _ = device.CreatePixelShader(&code, None, Some(&mut cps));
                            xlog!("centre view shader ready in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
                        }
                        Err(e) => xlog!("centre view shader failed: {e:?}"),
                    }
                }
                let centre = centre_on && comp.is_some() && cps.is_some();
                let screen_vp = vp;
                let (draw_rtv, vp) = match (&comp, centre) {
                    (Some(c), true) => (
                        c.3.clone(),
                        D3D11_VIEWPORT {
                            TopLeftX: 0.0,
                            TopLeftY: 0.0,
                            Width: (eye_w * 2) as f32,
                            Height: eye_h as f32,
                            MinDepth: 0.0,
                            MaxDepth: 1.0,
                        },
                    ),
                    _ => (rtv.clone(), vp),
                };
                let draw_plain = match (&comp_plain, centre) {
                    (Some(p), true) => p.clone(),
                    _ => rtv_plain.clone(),
                };
                if latest_value > 0 {
                    // GPU-side wait for the app's copy into this slot; the CPU
                    // and the app carry on.
                    let _ = context4.Wait(&o.fence, latest_value);
                    // Is the app's depth upside down against its colour? Turn it
                    // over if the pictures say so (unless XRMIMIC_DEPTH_FLIP fixed it).
                    if shared.depth_flip_auto.load(Ordering::Relaxed) {
                        let eye = |e: usize| {
                            depth.iter().enumerate().find_map(|(i, d)| {
                                let od = opened_depth.get(i)?.as_ref()?;
                                (d.eye == e).then(|| (od.srvs[latest % od.srvs.len()].clone(), d))
                            })
                        };
                        if let (Some((s0, d0)), Some((s1, d1)), Some(smp)) = (eye(0), eye(1), sampler.as_ref()) {
                            let watch = depth_watch.get_or_insert_with(|| crate::depthwatch::DepthWatch::new(&device));
                            if let Some(w) = watch.as_mut() {
                                use crate::depthwatch::EyeDepth;
                                let eyes = [EyeDepth { srv: &s0, slot: d0 }, EyeDepth { srv: &s1, slot: d1 }];
                                if w.tick(&context, smp, &o.srvs[latest % o.srvs.len()], eyes) {
                                    shared.depth_flip.fetch_xor(true, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                    context.OMSetRenderTargets(Some(&[Some(draw_rtv.clone())]), None);
                    context.RSSetViewports(Some(&[vp]));
                    context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    context.VSSetShader(vs.as_ref(), None);
                    context.PSSetSamplers(0, Some(&[sampler.clone()]));
                    // The projection layer's constants: how its alpha is read
                    // (passthrough) and its colour scale and bias.
                    {
                        let layer = match blend.layer {
                            crate::shared::Blend::Opaque => 0.0,
                            crate::shared::Blend::Premultiplied => 1.0,
                            crate::shared::Blend::Straight => 2.0,
                        };
                        let mut values = [0f32; 12];
                        values[..2].copy_from_slice(&[layer, if blend.inverted { 1.0 } else { 0.0 }]);
                        values[4..].copy_from_slice(&crate::shared::ScaleBias::values(blend.color));
                        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                        if context.Map(&proj_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                            std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, values.len());
                            context.Unmap(&proj_cb, 0);
                        }
                        context.PSSetConstantBuffers(4, Some(&[Some(proj_cb.clone())]));
                    }
                    // Passthrough (normal view only): the real world first, each
                    // eye from its pose, then the projection layer over it.
                    let backdrop = blend.passthrough() && !centre && views.len() == 2;
                    if backdrop {
                        // Drawn as plain values (the camera's bytes, the room's colours).
                        context.OMSetRenderTargets(Some(&[Some(draw_plain.clone())]), None);
                        context.PSSetShader(bps.as_ref(), None);
                        context.PSSetConstantBuffers(5, Some(&[Some(backdrop_cb.clone())]));
                        context.PSSetShaderResources(4, Some(&[passthrough.srv(false)]));
                        for (e, (eye, fov)) in views.iter().enumerate() {
                            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                                TopLeftX: vp.TopLeftX + e as f32 * vp.Width * 0.5,
                                Width: vp.Width * 0.5,
                                ..vp
                            }]));
                            let values = passthrough.constants(eye, *fov, false);
                            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                            if context.Map(&backdrop_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, values.len());
                                context.Unmap(&backdrop_cb, 0);
                            }
                            context.Draw(3, 0);
                        }
                        context.PSSetShaderResources(4, Some(&[None]));
                        context.OMSetRenderTargets(Some(&[Some(draw_rtv.clone())]), None);
                        context.RSSetViewports(Some(&[vp]));
                        context.PSSetShader(pps.as_ref(), None);
                        let state = if blend.env == crate::shared::FrameBlend::ADDITIVE { &additive } else { &premultiplied };
                        context.OMSetBlendState(state.as_ref(), None, 0xffff_ffff);
                    } else {
                        context.PSSetShader(ps.as_ref(), None);
                    }
                    context.PSSetShaderResources(0, Some(&[Some(o.srvs[latest % o.srvs.len()].clone())]));
                    context.Draw(3, 0);
                    context.OMSetBlendState(None, None, 0xffff_ffff);
                    // Quad views: each eye's focus view over its context view
                    // (view 2 over 0, 3 over 1), where it was rendered, its
                    // edge blended softly into the context view.
                    if let (Some(f), Some(of)) = (&focus, &opened_focus) {
                        if views.len() == 2 && f.views.len() == 2 && of.generation == f.generation {
                            use xrmimic_core::math::Fov;
                            let tans = |f: Fov| [f.left.tan(), f.right.tan(), f.up.tan(), f.down.tan()];
                            context.PSSetShader(fps.as_ref(), None);
                            context.PSSetConstantBuffers(7, Some(&[Some(focus_cb.clone())]));
                            context.OMSetBlendState(straight.as_ref(), None, 0xffff_ffff);
                            context.PSSetShaderResources(0, Some(&[Some(of.srvs[latest % of.srvs.len()].clone())]));
                            for e in 0..2 {
                                context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                                    TopLeftX: vp.TopLeftX + e as f32 * vp.Width * 0.5,
                                    Width: vp.Width * 0.5,
                                    ..vp
                                }]));
                                let ((cp, cf), (fp, ff)) = (views[e], f.views[e]);
                                let q = fp.orientation.conjugate() * cp.orientation;
                                let mut values = [0f32; 16];
                                values[..4].copy_from_slice(&tans(cf));
                                values[4..8].copy_from_slice(&tans(ff));
                                values[8..12].copy_from_slice(&[q.x, q.y, q.z, q.w]);
                                values[12..14].copy_from_slice(&[e as f32, FOCUS_EDGE]);
                                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                if context.Map(&focus_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                    std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, 16);
                                    context.Unmap(&focus_cb, 0);
                                }
                                context.Draw(3, 0);
                            }
                            context.OMSetBlendState(None, None, 0xffff_ffff);
                            context.RSSetViewports(Some(&[vp]));
                        }
                    }
                    // Quad layers, in order, over each eye, from that eye's pose.
                    if views.len() == 2 && !quads.is_empty() {
                        // Fill each layer's mip chain from its newest picture.
                        for m in mipped_quads.iter_mut().flatten() {
                            let k = latest % m.rings.len();
                            if m.filled != Some(k) {
                                context.CopySubresourceRegion(&m.tex, 0, 0, 0, 0, &m.rings[k], 0, None);
                                context.GenerateMips(&m.srv);
                                m.filled = Some(k);
                            }
                        }
                        context.VSSetShader(qvs.as_ref(), None);
                        context.PSSetShader(qps.as_ref(), None);
                        context.RSSetState(no_cull.as_ref());
                        context.VSSetConstantBuffers(0, Some(&[Some(quad_cb.clone())]));
                        for (e, (eye, fov)) in views.iter().enumerate() {
                            let half = D3D11_VIEWPORT {
                                TopLeftX: vp.TopLeftX + e as f32 * vp.Width * 0.5,
                                Width: vp.Width * 0.5,
                                ..vp
                            };
                            context.RSSetViewports(Some(&[half]));
                            for (i, q) in quads.iter().enumerate() {
                                let visible = if e == 0 { q.meta.left } else { q.meta.right };
                                let Some(oq) = opened_quads.get(i).and_then(|o| o.as_ref()) else { continue };
                                if !visible {
                                    continue;
                                }
                                use crate::shared::Shape;
                                let mut pose = q.meta.pose;
                                let mut uvt = [1.0f32, 1.0, 0.0, 0.0];
                                let (size, shape, vertices) = match q.meta.shape {
                                    Shape::Quad { width, height } => ((width, height), [0.0; 8], 6),
                                    Shape::Cylinder { radius, central_angle, height } => {
                                        ((1.0, 1.0), [1.0, radius, central_angle, height, 0.0, 0.0, 0.0, 0.0], 6 * 64)
                                    }
                                    Shape::Equirect { radius, h_angle, upper, lower, infinite, uv } => {
                                        if infinite {
                                            pose.position = eye.position;
                                        }
                                        uvt = uv;
                                        ((1.0, 1.0), [2.0, radius, h_angle, upper, lower, 0.0, 0.0, 0.0], 6 * 64 * 32)
                                    }
                                    Shape::Cube => {
                                        pose.position = eye.position;
                                        let half = xrmimic_core::math::FAR_SPHERE_RADIUS;
                                        ((1.0, 1.0), [3.0, half, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 36)
                                    }
                                };
                                let m = xrmimic_core::math::quad_clip_matrix(eye, *fov, &pose, size);
                                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                if context.Map(&quad_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                    std::ptr::copy_nonoverlapping(m.as_ptr(), mapped.pData as *mut f32, 16);
                                    let mut shape = shape;
                                    shape[7] = if q.meta.inverted { 1.0 } else { 0.0 };
                                    std::ptr::copy_nonoverlapping(shape.as_ptr(), (mapped.pData as *mut f32).add(16), 8);
                                    std::ptr::copy_nonoverlapping(uvt.as_ptr(), (mapped.pData as *mut f32).add(24), 4);
                                    let color = crate::shared::ScaleBias::values(q.meta.color);
                                    std::ptr::copy_nonoverlapping(color.as_ptr(), (mapped.pData as *mut f32).add(28), 8);
                                    context.Unmap(&quad_cb, 0);
                                }
                                context.PSSetConstantBuffers(0, Some(&[Some(quad_cb.clone())]));
                                let blend = match q.meta.blend {
                                    crate::shared::Blend::Opaque => None,
                                    crate::shared::Blend::Premultiplied => premultiplied.as_ref(),
                                    crate::shared::Blend::Straight => straight.as_ref(),
                                };
                                context.OMSetBlendState(blend, None, 0xffff_ffff);
                                let srv = match mipped_quads.get(i).and_then(|m| m.as_ref()) {
                                    Some(m) if m.generation == oq.generation && m.filled.is_some() => m.srv.clone(),
                                    _ => oq.srvs[latest % oq.srvs.len()].clone(),
                                };
                                context.PSSetShaderResources(0, Some(&[Some(srv)]));
                                // Depth-tested layers: against this eye's depth, if it sent one.
                                let eye_depth = q.meta.depth_test.and_then(|op| {
                                    let (i, d) = depth.iter().enumerate().find(|(_, d)| d.eye == e)?;
                                    let od = opened_depth.get(i)?.as_ref()?;
                                    Some((op, d, od.srvs[latest % od.srvs.len()].clone()))
                                });
                                let mut values = [0f32; 16];
                                if let Some((op, d, _)) = &eye_depth {
                                    let r = d.rect;
                                    values = [
                                        1.0,
                                        *op as f32,
                                        0.0,
                                        0.0,
                                        r[0] as f32,
                                        r[1] as f32,
                                        r[2] as f32,
                                        r[3] as f32,
                                        d.info.min,
                                        d.info.max,
                                        d.info.near,
                                        d.info.far,
                                        half.TopLeftX,
                                        half.TopLeftY,
                                        half.Width,
                                        half.Height,
                                    ];
                                }
                                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                if context.Map(&layer_depth_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                    std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, 16);
                                    context.Unmap(&layer_depth_cb, 0);
                                }
                                context.PSSetConstantBuffers(3, Some(&[Some(layer_depth_cb.clone())]));
                                context.PSSetShaderResources(3, Some(&[eye_depth.map(|(_, _, srv)| srv)]));
                                context.Draw(vertices, 0);
                            }
                        }
                        context.OMSetBlendState(None, None, 0xffff_ffff);
                        context.RSSetState(None);
                        context.PSSetShaderResources(3, Some(&[None]));
                    }
                    // The play-area boundary, where the head comes near it.
                    let [pw, pd] = crate::devstore::current().play_area;
                    let head = sim.lock().unwrap().head_pose().position;
                    let gap = (pw * 0.5 - head.x.abs()).min(pd * 0.5 - head.z.abs());
                    // From here on the window draws its own values (see rtv_plain).
                    context.OMSetRenderTargets(Some(&[Some(draw_plain.clone())]), None);
                    if views.len() == 2 && pw > 0.0 && pd > 0.0 && gap < 1.2 {
                        context.VSSetShader(gvs.as_ref(), None);
                        context.PSSetShader(gps.as_ref(), None);
                        context.RSSetState(no_cull.as_ref());
                        context.OMSetBlendState(straight.as_ref(), None, 0xffff_ffff);
                        context.VSSetConstantBuffers(0, Some(&[Some(quad_cb.clone())]));
                        context.PSSetConstantBuffers(0, Some(&[Some(quad_cb.clone())]));
                        for (e, (eye, fov)) in views.iter().enumerate() {
                            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                                TopLeftX: vp.TopLeftX + e as f32 * vp.Width * 0.5,
                                Width: vp.Width * 0.5,
                                ..vp
                            }]));
                            let m = xrmimic_core::math::quad_clip_matrix(eye, *fov, &xrmimic_core::math::Pose::IDENTITY, (1.0, 1.0));
                            let shape = [pw * 0.5, pd * 0.5, 0.0, 0.0, head.x, head.y, head.z, 0.0];
                            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                            if context.Map(&quad_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                std::ptr::copy_nonoverlapping(m.as_ptr(), mapped.pData as *mut f32, 16);
                                std::ptr::copy_nonoverlapping(shape.as_ptr(), (mapped.pData as *mut f32).add(16), 8);
                                context.Unmap(&quad_cb, 0);
                            }
                            context.Draw(24, 0);
                        }
                        context.OMSetBlendState(None, None, 0xffff_ffff);
                        context.RSSetState(None);
                        context.RSSetViewports(Some(&[vp]));
                    }
                    let depth_on = shown.depth;
                    // The visibility mask (normal view): what each eye's
                    // lenses hide, dimmed, from the device's field of view.
                    if shown.mask && !centre && !depth_on && views.len() == 2 {
                        let device = crate::devstore::current();
                        context.VSSetShader(mvs.as_ref(), None);
                        context.PSSetShader(mps.as_ref(), None);
                        context.RSSetState(no_cull.as_ref());
                        context.OMSetBlendState(straight.as_ref(), None, 0xffff_ffff);
                        context.VSSetConstantBuffers(6, Some(&[Some(mask_cb.clone())]));
                        for (e, (_, fov)) in views.iter().enumerate() {
                            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                                TopLeftX: vp.TopLeftX + e as f32 * vp.Width * 0.5,
                                Width: vp.Width * 0.5,
                                ..vp
                            }]));
                            use xrmimic_core::mask;
                            let Some(m) = mask::mask(device.fov(e), e, mask::HIDDEN_TRIANGLE_MESH) else { continue };
                            let mut values = vec![fov.left.tan(), fov.right.tan(), fov.up.tan(), fov.down.tan()];
                            for i in m.indices.iter().take(MASK_VERTICES) {
                                let v = m.vertices[*i as usize];
                                values.extend([v[0], v[1], 0.0, 0.0]);
                            }
                            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                            if context.Map(&mask_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, values.len());
                                context.Unmap(&mask_cb, 0);
                            }
                            context.Draw(m.indices.len().min(MASK_VERTICES) as u32, 0);
                        }
                        context.OMSetBlendState(None, None, 0xffff_ffff);
                        context.RSSetState(None);
                        context.RSSetViewports(Some(&[vp]));
                    }
                    // Depth view: over everything, each eye that sent depth.
                    if depth_on {
                        context.VSSetShader(vs.as_ref(), None);
                        context.PSSetShader(dps.as_ref(), None);
                        context.PSSetConstantBuffers(1, Some(&[Some(depth_cb.clone())]));
                        for (i, d) in depth.iter().enumerate() {
                            let Some(od) = opened_depth.get(i).and_then(|o| o.as_ref()) else { continue };
                            if d.eye > 1 {
                                continue;
                            }
                            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                                TopLeftX: vp.TopLeftX + d.eye as f32 * vp.Width * 0.5,
                                Width: vp.Width * 0.5,
                                ..vp
                            }]));
                            let r = d.rect;
                            let values =
                                [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32, d.info.min, d.info.max, d.info.near, d.info.far];
                            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                            if context.Map(&depth_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                                std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, 8);
                                context.Unmap(&depth_cb, 0);
                            }
                            context.PSSetShaderResources(1, Some(&[Some(od.srvs[latest % od.srvs.len()].clone())]));
                            context.Draw(3, 0);
                        }
                        context.PSSetShaderResources(1, Some(&[None]));
                    }
                    // Haptics: a bar on that hand's side of the view while it vibrates.
                    let amps = {
                        let now = crate::time::now_ns();
                        let h = shared.haptics.lock().unwrap();
                        [h[LEFT].shown(now), h[RIGHT].shown(now)]
                    };
                    if centre && reproject_on {
                        // Each eye where it is now, from the frame drawn at its older pose.
                        let now = {
                            let s = sim.lock().unwrap();
                            [s.eye_pose(0), s.eye_pose(1)]
                        };
                        for (e, (_, fov)) in views.iter().enumerate() {
                            let half = D3D11_VIEWPORT {
                                TopLeftX: screen_vp.TopLeftX + e as f32 * screen_vp.Width * 0.5,
                                Width: screen_vp.Width * 0.5,
                                ..screen_vp
                            };
                            draw_view(
                                &context,
                                &rtv,
                                comp.as_ref().unwrap(),
                                &views,
                                &depth,
                                &opened_depth,
                                latest,
                                (&now[e], *fov),
                                e as f32,
                                half,
                                (vs.as_ref(), cps.as_ref(), &centre_cb),
                            );
                        }
                    } else if centre {
                        draw_centre(
                            &context,
                            &rtv,
                            comp.as_ref().unwrap(),
                            &views,
                            &depth,
                            &opened_depth,
                            latest,
                            stage,
                            (vs.as_ref(), cps.as_ref(), &centre_cb),
                        );
                    }
                    context.PSSetShaderResources(0, Some(&[None]));
                    for (hand, a) in amps.into_iter().enumerate() {
                        if a <= 0.0 {
                            continue;
                        }
                        let (x0, y0) = (stage.x + (cw - vw) * 0.5, stage.y + (ch - vh) * 0.5);
                        let bw = 4.0 + 14.0 * a;
                        let left = if hand == LEFT { x0 } else { x0 + vw - bw };
                        let r = RECT { left: left as i32, top: y0 as i32, right: (left + bw) as i32, bottom: (y0 + vh) as i32 };
                        context4.ClearView(&rtv_plain, &[1.0, 0.45 + 0.3 * (1.0 - a), 0.05, 1.0], Some(&[r]));
                    }
                }
            }
            context.OMSetRenderTargets(None, None);
            if let Some(g) = &mut glass {
                g.over(&back, &rtv_plain);
            }
            drop(rtv);
            drop(rtv_plain);
            drop(back);
            let _ = swapchain.Present(1, DXGI_PRESENT(0));
            if hidden {
                std::thread::sleep(std::time::Duration::from_millis(8));
            }

            round.after(&mut glass, classic, &shared, &f.snapshot, frames, active, || window_image(hwnd, None));
            // Eye captures, from the frame as the window has it (an app's own
            // process may answer first when the headset runs there).
            if let (Some(o), true) = (&opened, latest_value > 0) {
                let waiting = std::mem::take(&mut *shared.eye_requests.lock().unwrap());
                if !waiting.is_empty() {
                    let image = read_frame(&device, &context, &o.srvs[latest % o.srvs.len()]);
                    for tx in waiting {
                        let _ = tx.send(image.clone());
                    }
                }
            }

        }
        round.close(f.hinst, glass);
        Ok(())
    }
}

/// A compushady error as the window thread reports it.
fn cs_err(e: compushady::Error) -> windows::core::Error {
    windows::core::Error::new(E_FAIL, e.to_string())
}

/// The headset window drawn with compushady (crate::canvas): its swapchain
/// on the window the picture goes in, the hub's frames opened on the GPU.
fn run(luid: LUID, sim: Arc<Mutex<SimState>>, shared: Arc<Shared>) -> windows::core::Result<()> {
    unsafe {
        let f = make_frame(&shared)?;
        let (hwnd, hidden) = (f.hwnd, f.hidden);
        let started = Instant::now();
        let device = match crate::canvas::device_on(luid) {
            Ok(d) => d,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                return Err(cs_err(e));
            }
        };
        let device_ms = started.elapsed().as_secs_f32() * 1e3;
        let paint = || xrmimic_ui::gpu::Renderer::new(&device).map(crate::glass::Paint::Gpu).map_err(cs_err);
        let (mut glass, classic, view) = dress_frame(&f, paint, &sim, &shared)?;
        let mut canvas = crate::canvas::Canvas::new(&device, view.0 as isize).map_err(cs_err)?;
        let mut round = Round::new(hwnd);
        let mut passthrough = Passthrough::new();
        // A frame that fails says so, the first few times.
        let mut failures = 0u32;
        xlog!(
            "window up (hidden: {hidden}, compushady on {}; device in {device_ms:.0} ms, all in {:.0} ms)",
            device.info().name,
            started.elapsed().as_secs_f32() * 1e3
        );

        while !shared.stop.load(Ordering::SeqCst) {
            let Turn { focused, resized: _, active, present } = round.input(&mut glass, classic, &sim, &shared);
            let size = {
                let mut r = RECT::default();
                let _ = GetClientRect(view, &mut r);
                (r.right.max(1) as u32, r.bottom.max(1) as u32)
            };
            match canvas.ensure(size) {
                Ok(true) => {
                    if let Some(g) = &mut glass {
                        g.release();
                    }
                }
                Ok(false) => {}
                Err(e) => {
                    xlog!("the window's canvas failed: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    continue;
                }
            }
            let slot = shared.slot.lock().unwrap().clone();
            canvas.open(&slot);
            if let (true, Some(c)) = (passthrough.tick(slot.blend, slot.frames), classic) {
                let _ = SetWindowTextW(c.blend_label, &HSTRING::from(passthrough.label()));
            }
            crate::devicetab::sync();
            let shown = Round::shown(&glass, classic);
            let views = &slot.views;
            // Where: the whole view, or the place the interface leaves.
            let stage = match &mut glass {
                Some(g) => {
                    let eyes = canvas.eyes_aspect().filter(|_| slot.latest_value > 0);
                    let r = g.frame(crate::glass::Now {
                        aspect: if shown.centre && views.len() == 2 { eyes.map(|_| crate::canvas::centre_aspect(views)) } else { eyes },
                        blend: passthrough.label(),
                        frames: slot.frames,
                        active,
                        present,
                        focused,
                        switching: round.switching,
                    });
                    crate::canvas::Stage { x: r.x, y: r.y, w: r.w, h: r.h }
                }
                None => crate::canvas::Stage { x: 0.0, y: 0.0, w: size.0 as f32, h: size.1 as f32 },
            };

            // Draw.
            let drawn = (|| -> compushady::Result<bool> {
                let mut list = canvas.begin()?;
                let target = canvas.target().cloned().ok_or_else(|| compushady::Error::Value("no canvas".into()))?;
                match &mut glass {
                    Some(g) => g.under_gpu(&mut list, &target)?,
                    None => canvas.clear(&mut list, [0.06, 0.07, 0.09, 1.0])?,
                }
                canvas.mark(&mut list, 1)?;
                let (head, now) = {
                    let s = sim.lock().unwrap();
                    (s.head_pose().position, [s.eye_pose(0), s.eye_pose(1)])
                };
                let amps = {
                    let now = crate::time::now_ns();
                    let h = shared.haptics.lock().unwrap();
                    [h[LEFT].shown(now), h[RIGHT].shown(now)]
                };
                let picture = passthrough.take_picture();
                let scene = crate::canvas::Scene {
                    stage,
                    shown,
                    slot: &slot,
                    play_area: crate::devstore::current().play_area,
                    head,
                    now,
                    amps,
                    passthrough: &passthrough,
                    picture,
                    depth_check: shared.depth_flip_auto.load(Ordering::Relaxed),
                };
                canvas.compose(&mut list, scene)?;
                canvas.mark(&mut list, 2)?;
                if let Some(g) = &mut glass {
                    g.over_gpu(&mut list)?;
                }
                canvas.mark(&mut list, 3)?;
                let t0 = Instant::now();
                let turn = canvas.submit(list)?;
                let t1 = Instant::now();
                canvas.present()?;
                let (sub, pre) = ((t1 - t0).as_secs_f32() * 1e3, t1.elapsed().as_secs_f32() * 1e3);
                if sub + pre > 100.0 {
                    xlog!("slow window frame: submit {sub:.1} ms, present {pre:.1} ms");
                }
                Ok(turn)
            })();
            match drawn {
                Ok(turn) => {
                    // Is the app's depth upside down against its colour? Turn it
                    // over (unless XRMIMIC_DEPTH_FLIP fixed it).
                    if turn {
                        shared.depth_flip.fetch_xor(true, Ordering::Relaxed);
                    }
                }
                Err(e) => {
                    failures += 1;
                    if failures <= 5 {
                        xlog!("window frame failed: {e}");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            if hidden {
                std::thread::sleep(std::time::Duration::from_millis(8));
            }

            let image = || {
                let pic = canvas.read_canvas()?;
                match classic {
                    Some(_) => window_image(hwnd, Some((view, &pic))),
                    None => Ok(pic),
                }
            };
            round.after(&mut glass, classic, &shared, &f.snapshot, slot.frames, active, image);
            // Eye captures, from the frame as the window has it (an app's own
            // process may answer first when the headset runs there).
            if slot.latest_value > 0 {
                let waiting = std::mem::take(&mut *shared.eye_requests.lock().unwrap());
                if !waiting.is_empty() {
                    let image = canvas.read_eyes(slot.latest);
                    for tx in waiting {
                        let _ = tx.send(image.clone());
                    }
                }
            }
        }
        // The swapchain goes before its window.
        drop(canvas);
        round.close(f.hinst, glass);
        Ok(())
    }
}

/// A frame texture the window has opened, read back (8-bit RGBA or BGRA).
unsafe fn read_frame(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    srv: &ID3D11ShaderResourceView,
) -> Result<crate::shared::Image, String> {
    let res = srv.GetResource().map_err(|e| e.to_string())?;
    let tex: ID3D11Texture2D = res.cast().map_err(|e| e.to_string())?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    tex.GetDesc(&mut desc);
    let bgra = matches!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_TYPELESS);
    let rgba = matches!(desc.Format, DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS);
    if !bgra && !rgba {
        return Err(format!("format {} not capturable", desc.Format.0));
    }
    let sdesc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
        ..desc
    };
    let mut staging = None;
    device.CreateTexture2D(&sdesc, None, Some(&mut staging)).map_err(|e| e.to_string())?;
    let staging = staging.ok_or("no staging texture")?;
    context.CopyResource(&staging, &tex);
    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
    context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).map_err(|e| e.to_string())?;
    let (w, h) = (desc.Width as usize, desc.Height as usize);
    let mut px = vec![0u8; w * h * 4];
    for y in 0..h {
        let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * 4);
        for x in 0..w {
            let s = &src[x * 4..x * 4 + 4];
            let (b, g, r) = if bgra { (s[0], s[1], s[2]) } else { (s[2], s[1], s[0]) };
            px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    context.Unmap(&staging, 0);
    Ok(crate::shared::Image { width: w as u32, height: h as u32, bgra: px })
}

/// The window's client area (toolbar and eyes) as a picture, via PrintWindow;
/// `view`: a child window's picture as drawn (its window and the picture),
/// put in its place over what PrintWindow saw there.
unsafe fn window_image(hwnd: HWND, view: Option<(HWND, &crate::shared::Image)>) -> Result<crate::shared::Image, String> {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r).map_err(|e| e.to_string())?;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let screen = GetDC(None);
    let mem = CreateCompatibleDC(Some(screen));
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let dib = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| e.to_string())?;
    let old = SelectObject(mem, dib.into());
    // PW_CLIENTONLY | PW_RENDERFULLCONTENT: includes the flip-model swapchain.
    let ok = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(3)).as_bool();
    let mut px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
    for p in px.chunks_mut(4) {
        p[3] = 255;
    }
    SelectObject(mem, old);
    let _ = DeleteObject(dib.into());
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
    if !ok {
        return Err("PrintWindow failed".into());
    }
    if let Some((child, pic)) = view {
        // Where the child's client area is in the frame's.
        let mut at = [POINT { x: 0, y: 0 }];
        windows::Win32::Graphics::Gdi::MapWindowPoints(Some(child), Some(hwnd), &mut at);
        let (x0, y0) = (at[0].x, at[0].y);
        for y in 0..pic.height as i32 {
            let ty = y0 + y;
            if ty < 0 || ty >= h {
                continue;
            }
            let (from, to) = ((x0.max(0) - x0) as usize, ((x0 + pic.width as i32).min(w) - x0).max(0) as usize);
            if from >= to {
                continue;
            }
            let src = (y as usize * pic.width as usize + from) * 4;
            let dst = (ty as usize * w as usize + (x0 + from as i32) as usize) * 4;
            px[dst..dst + (to - from) * 4].copy_from_slice(&pic.bgra[src..src + (to - from) * 4]);
        }
    }
    Ok(crate::shared::Image { width: w as u32, height: h as u32, bgra: px })
}

/// Keyboard and mouse to an input frame; controller input goes in slot 0 and
/// the caller moves it to the active controller.
fn input_frame(i: &WinInput, focused: bool) -> InputFrame {
    if !focused {
        return InputFrame::default();
    }
    let k = |c: u8| i.keys[c as usize];
    let axis = |pos: u8, neg: u8| (k(pos) as i32 - k(neg) as i32) as f32;
    let vk = |v: VIRTUAL_KEY| i.keys[v.0 as usize];
    let mut f = InputFrame {
        mouse_dx: i.mouse_dx,
        mouse_dy: i.mouse_dy,
        pan_dx: i.pan_dx,
        pan_dy: i.pan_dy,
        zoom: i.zoom,
        hand_dx: i.hand[0],
        hand_dy: i.hand[1],
        hand_push: i.hand[2],
        hand_turn_dx: i.hand[3],
        hand_turn_dy: i.hand[4],
        hand_reset: i.hand_reset,
        move_forward: axis(b'W', b'S'),
        move_right: axis(b'D', b'A'),
        move_up: axis(b'E', b'Q'),
        sprint: vk(VK_SHIFT),
        turn_rate: (vk(VK_LEFT) as i32 - vk(VK_RIGHT) as i32) as f32 * 1.5,
        ..Default::default()
    };
    f.controllers[0] = ControllerInput {
        thumbstick: [axis(b'L', b'J'), axis(b'I', b'K')],
        trigger: if k(b'F') { 1.0 } else { 0.0 },
        squeeze: if k(b'G') { 1.0 } else { 0.0 },
        button_lower: k(b'1'),
        button_upper: k(b'2'),
        thumbstick_click: k(b'3'),
        menu: k(b'M'),
        ..Default::default()
    };
    f
}

/// The first XInput gamepad's motors (left, right), 0..65535.
pub(crate) fn rumble(speeds: [u16; 2]) {
    let mut v = XINPUT_VIBRATION { wLeftMotorSpeed: speeds[0], wRightMotorSpeed: speeds[1] };
    unsafe {
        let _ = XInputSetState(0, &mut v);
    }
}

/// First XInput gamepad, mapped like a pair of Touch controllers.
pub(crate) fn gamepad() -> InputFrame {
    let mut st = XINPUT_STATE::default();
    if unsafe { XInputGetState(0, &mut st) } != ERROR_SUCCESS.0 {
        return InputFrame::default();
    }
    let g = st.Gamepad;
    let stick = |x: i16, y: i16| {
        let v = [x as f32 / 32767.0, y as f32 / 32767.0];
        let m = v[0].hypot(v[1]);
        if m < 0.24 {
            [0.0, 0.0]
        } else {
            let s = ((m - 0.24) / 0.76).min(1.0) / m;
            [v[0] * s, v[1] * s]
        }
    };
    let b = |f: XINPUT_GAMEPAD_BUTTON_FLAGS| g.wButtons.0 & f.0 != 0;
    let trig = |t: u8| if t < 30 { 0.0 } else { t as f32 / 255.0 };
    let mut f = InputFrame::default();
    f.controllers[LEFT] = ControllerInput {
        thumbstick: stick(g.sThumbLX, g.sThumbLY),
        trigger: trig(g.bLeftTrigger),
        squeeze: if b(XINPUT_GAMEPAD_LEFT_SHOULDER) { 1.0 } else { 0.0 },
        button_lower: b(XINPUT_GAMEPAD_X),
        button_upper: b(XINPUT_GAMEPAD_Y),
        thumbstick_click: b(XINPUT_GAMEPAD_LEFT_THUMB),
        menu: b(XINPUT_GAMEPAD_START),
        ..Default::default()
    };
    f.controllers[RIGHT] = ControllerInput {
        thumbstick: stick(g.sThumbRX, g.sThumbRY),
        trigger: trig(g.bRightTrigger),
        squeeze: if b(XINPUT_GAMEPAD_RIGHT_SHOULDER) { 1.0 } else { 0.0 },
        button_lower: b(XINPUT_GAMEPAD_A),
        button_upper: b(XINPUT_GAMEPAD_B),
        thumbstick_click: b(XINPUT_GAMEPAD_RIGHT_THUMB),
        ..Default::default()
    };
    // D-pad walks and turns the head itself (the sticks belong to the app).
    f.move_forward = (b(XINPUT_GAMEPAD_DPAD_UP) as i32 - b(XINPUT_GAMEPAD_DPAD_DOWN) as i32) as f32;
    f.turn_rate = (b(XINPUT_GAMEPAD_DPAD_LEFT) as i32 - b(XINPUT_GAMEPAD_DPAD_RIGHT) as i32) as f32 * 1.5;
    f
}
