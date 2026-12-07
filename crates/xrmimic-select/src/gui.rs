//! The selector's window: the runtimes found, "Use selected runtime",
//! "Restore previous", "Refresh", and a status line. Plain Win32 controls in
//! the dialog font, as the headset window's toolbar.

use crate::select::{self, Item};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Mutex;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use xrmimic_runtime::runtimes::{self, Root};

const W: i32 = 640;
const H: i32 = 360;

const ID_LIST: i32 = 100;
const ID_USE: i32 = 101;
const ID_RESTORE: i32 = 102;
const ID_REFRESH: i32 = 103;

/// A switch finished (its result is in DONE).
const WM_SWITCHED: u32 = WM_APP + 1;

static DONE: Mutex<Option<Result<select::Outcome, (i32, String)>>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct Hwnds {
    list: HWND,
    use_btn: HWND,
    restore: HWND,
    refresh: HWND,
    status: HWND,
}

#[derive(Default)]
struct State {
    items: Vec<Item>,
    busy: bool,
    /// What the last switch did, shown under the active runtime.
    message: Option<String>,
    /// Refilling the list: its change notifications are ours.
    filling: bool,
}

thread_local! {
    static HWNDS: Cell<Option<Hwnds>> = const { Cell::new(None) };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn hwnds() -> Option<Hwnds> {
    HWNDS.with(Cell::get)
}

/// The state, borrowed only for `f`: never across a SendMessage, which may
/// come back into the window procedure.
fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// Open the window; with `snapshot`, save a picture of it there and exit.
pub fn run(snapshot: Option<(PathBuf, Option<usize>)>) -> i32 {
    match unsafe { open(snapshot) } {
        Ok(code) => code,
        Err(e) => {
            eprintln!("xrmimic-select: {e}");
            1
        }
    }
}

unsafe fn open(snapshot: Option<(PathBuf, Option<usize>)>) -> Result<i32, String> {
    let icc = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES | ICC_STANDARD_CLASSES,
    };
    let _ = InitCommonControlsEx(&icc);
    let hinst: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: xrmimic_runtime::icon::load(32).unwrap_or_default(),
        hIconSm: xrmimic_runtime::icon::load(16).unwrap_or_default(),
        hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as _),
        lpszClassName: w!("xrmimic-select"),
        ..Default::default()
    };
    RegisterClassExW(&class);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut r = RECT { left: 0, top: 0, right: W, bottom: H };
    let _ = AdjustWindowRect(&mut r, style, false);
    // A snapshot is taken off-screen, never in the user's way.
    let (x, y) = if snapshot.is_some() { (-4000, -4000) } else { (CW_USEDEFAULT, CW_USEDEFAULT) };
    let frame = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("xrmimic-select"),
        w!("XRMimic Runtime Selector"),
        style,
        x,
        y,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        Some(hinst),
        None,
    )
    .map_err(|e| e.to_string())?;
    let font = GetStockObject(DEFAULT_GUI_FONT);
    let child = |class: PCWSTR, text: PCWSTR, style: u32, x: i32, y: i32, w: i32, h: i32, id: i32| -> HWND {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            text,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
            x,
            y,
            w,
            h,
            Some(frame),
            Some(HMENU(id as _)),
            Some(hinst),
            None,
        )
        .unwrap_or_default();
        SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        hwnd
    };
    child(w!("STATIC"), w!("OpenXR runtimes on this computer:"), 0, 12, 12, 400, 16, -1);
    let list = child(
        WC_LISTVIEWW,
        PCWSTR::null(),
        (WS_TABSTOP | WS_BORDER).0 | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
        12,
        32,
        W - 24,
        214,
        ID_LIST,
    );
    SendMessageW(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        Some(WPARAM(0)),
        Some(LPARAM((LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize)),
    );
    for (i, (title, width)) in [("Runtime", 200), ("Manifest", W - 24 - 200 - 4)].iter().enumerate() {
        let text = HSTRING::from(*title);
        let col = LVCOLUMNW {
            mask: LVCF_TEXT | LVCF_WIDTH,
            cx: *width,
            pszText: PWSTR(text.as_ptr() as *mut u16),
            ..Default::default()
        };
        SendMessageW(list, LVM_INSERTCOLUMNW, Some(WPARAM(i)), Some(LPARAM(&col as *const _ as isize)));
    }
    let bs = (WS_TABSTOP.0) | BS_PUSHBUTTON as u32;
    let use_btn = child(w!("BUTTON"), w!("Use selected runtime"), bs, 12, 256, 170, 28, ID_USE);
    SendMessageW(use_btn, BCM_SETSHIELD, Some(WPARAM(0)), Some(LPARAM(1)));
    let restore = child(w!("BUTTON"), w!("Restore previous"), bs, 190, 256, 130, 28, ID_RESTORE);
    let refresh = child(w!("BUTTON"), w!("Refresh"), bs, W - 12 - 90, 256, 90, 28, ID_REFRESH);
    let status = child(w!("STATIC"), PCWSTR::null(), 0x80 /* SS_LEFT | SS_NOPREFIX */, 12, 296, W - 24, 56, -1);
    HWNDS.with(|h| h.set(Some(Hwnds { list, use_btn, restore, refresh, status })));
    fill();

    if let Some((out, row)) = snapshot {
        if let (Some(row), Some(h)) = (row, hwnds()) {
            let both = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
            let st = LVITEMW { stateMask: both, state: both, ..Default::default() };
            SendMessageW(h.list, LVM_SETITEMSTATE, Some(WPARAM(row)), Some(LPARAM(&st as *const _ as isize)));
            let _ = SetFocus(Some(h.list));
        }
        let _ = ShowWindow(frame, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(frame);
        let start = std::time::Instant::now();
        let mut msg = MSG::default();
        let mut redrawn = false;
        while start.elapsed().as_millis() < 800 {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Paint everything once more, now that the window is up.
            if !redrawn && start.elapsed().as_millis() > 300 {
                let _ = RedrawWindow(Some(frame), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW | RDW_FRAME);
                redrawn = true;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let r = save_snapshot(frame, &out);
        let _ = DestroyWindow(frame);
        return r.map(|()| {
            println!("{}", out.display());
            0
        });
    }

    let _ = ShowWindow(frame, SW_SHOWNORMAL);
    let _ = SetFocus(Some(list));
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        if !IsDialogMessageW(frame, &msg).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(0)
}

/// The selected row, if any.
unsafe fn selected(list: HWND) -> Option<usize> {
    let i = SendMessageW(list, LVM_GETNEXTITEM, Some(WPARAM(usize::MAX)), Some(LPARAM(LVNI_SELECTED as isize))).0;
    (i >= 0).then_some(i as usize)
}

/// Read the runtimes again and refill the list, keeping the selection.
unsafe fn fill() {
    let Some(h) = hwnds() else { return };
    let items = select::items();
    let keep = selected(h.list).and_then(|i| state(|s| s.items.get(i).map(|i| i.entry.manifest.clone())));
    let pick = keep
        .and_then(|k| items.iter().position(|i| runtimes::same_path(&i.entry.manifest, &k)))
        .or_else(|| items.iter().position(|i| i.entry.active))
        .or(if items.is_empty() { None } else { Some(0) });
    let rows: Vec<(String, String)> = items
        .iter()
        .map(|i| {
            let mut title = i.title();
            if i.problem.is_some() {
                title.push_str("  (cannot be used)");
            }
            (title, i.entry.manifest.clone())
        })
        .collect();
    state(|s| {
        s.items = items;
        s.filling = true;
    });
    SendMessageW(h.list, LVM_DELETEALLITEMS, None, None);
    for (row, (title, manifest)) in rows.iter().enumerate() {
        let t = HSTRING::from(title.as_str());
        let mut lv = LVITEMW { mask: LVIF_TEXT, iItem: row as i32, pszText: PWSTR(t.as_ptr() as *mut u16), ..Default::default() };
        SendMessageW(h.list, LVM_INSERTITEMW, None, Some(LPARAM(&lv as *const _ as isize)));
        let m = HSTRING::from(manifest.as_str());
        lv.iSubItem = 1;
        lv.pszText = PWSTR(m.as_ptr() as *mut u16);
        SendMessageW(h.list, LVM_SETITEMTEXTW, Some(WPARAM(row)), Some(LPARAM(&lv as *const _ as isize)));
    }
    if let Some(row) = pick {
        let both = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
        let st = LVITEMW { stateMask: both, state: both, ..Default::default() };
        SendMessageW(h.list, LVM_SETITEMSTATE, Some(WPARAM(row)), Some(LPARAM(&st as *const _ as isize)));
        SendMessageW(h.list, LVM_ENSUREVISIBLE, Some(WPARAM(row)), Some(LPARAM(0)));
    }
    state(|s| s.filling = false);
    update();
}

/// Buttons and the status line, from the selection and the registry.
unsafe fn update() {
    let Some(h) = hwnds() else { return };
    let previous = runtimes::previous_runtime(&Root::from_env());
    let sel = selected(h.list);
    let (can_use, can_restore, busy, text) = state(|s| {
        let sel = sel.and_then(|i| s.items.get(i));
        let can_use = !s.busy && sel.is_some_and(|i| !i.entry.active && i.problem.is_none());
        let active = s.items.iter().find(|i| i.entry.active).map(|i| i.entry.manifest.clone());
        let can_restore = !s.busy
            && previous.as_deref().is_some_and(|p| !active.as_deref().is_some_and(|a| runtimes::same_path(a, p)));
        // The paths are in the list: names only here.
        let root = Root::from_env();
        let mut text = match s.items.iter().find(|i| i.entry.active) {
            Some(i) => format!("Active: {}. Every OpenXR app on this computer runs on it.", i.entry.name),
            None => "No OpenXR runtime is active.".to_string(),
        };
        if root != Root::Machine {
            text.push_str(&format!("  [{}]", root.describe()));
        }
        let name_of = |p: &str| {
            s.items.iter().find(|i| runtimes::same_path(&i.entry.manifest, p)).map(|i| i.entry.name.clone()).unwrap_or_else(|| p.to_string())
        };
        if s.busy {
            text.push_str("\nSwitching: Windows asks for administrator approval...");
        } else if let Some(i) = sel.filter(|i| i.problem.is_some()) {
            let problem = i.problem.as_deref().unwrap_or_default();
            text.push_str(&format!("\n{}: {problem}. It cannot be made active.", i.entry.name));
        } else if let Some(m) = &s.message {
            text.push('\n');
            text.push_str(m);
        } else if let Some(p) = previous.as_deref().filter(|_| can_restore) {
            text.push_str(&format!("\nRestore previous goes back to {}.", name_of(p)));
        }
        (can_use, can_restore, s.busy, text)
    });
    let _ = EnableWindow(h.use_btn, can_use);
    let _ = EnableWindow(h.restore, can_restore);
    let _ = EnableWindow(h.refresh, !busy);
    let _ = SetWindowTextW(h.status, &HSTRING::from(text.as_str()));
}

/// Make `manifest` active on a worker thread (the elevated run waits for the
/// user's answer), then refresh.
unsafe fn switch_to(frame: HWND, manifest: String) {
    if state(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    state(|s| s.message = None);
    update();
    let frame = frame.0 as isize;
    std::thread::spawn(move || {
        let r = select::set(&manifest);
        *DONE.lock().unwrap() = Some(r);
        let _ = PostMessageW(Some(HWND(frame as _)), WM_SWITCHED, WPARAM(0), LPARAM(0));
    });
}

fn describe(result: Result<select::Outcome, (i32, String)>) -> String {
    match result {
        Ok(o) => {
            if o.log.iter().any(|l| l.contains("granted")) {
                "Done: every OpenXR app now uses it, and Chrome's sandbox may load it.".into()
            } else {
                "Done: every OpenXR app now uses it.".into()
            }
        }
        Err((_, e)) => format!("Not changed: {}", e.lines().last().unwrap_or("").trim_start_matches("(elevated) error: ")),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            match id {
                ID_USE => {
                    let sel = hwnds().and_then(|h| selected(h.list));
                    let pick = sel.and_then(|i| state(|s| s.items.get(i).cloned()));
                    if let Some(item) = pick.filter(|i| i.problem.is_none() && !i.entry.active) {
                        switch_to(hwnd, item.entry.manifest);
                    }
                }
                ID_RESTORE => {
                    if let Some(p) = runtimes::previous_runtime(&Root::from_env()) {
                        switch_to(hwnd, p);
                    }
                }
                ID_REFRESH => {
                    state(|s| s.message = None);
                    fill();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_NOTIFY => {
            let hdr = &*(lp.0 as *const NMHDR);
            if hdr.idFrom == ID_LIST as usize && hdr.code == LVN_ITEMCHANGED && !state(|s| s.filling) {
                update();
            }
            LRESULT(0)
        }
        WM_SWITCHED => {
            let result = DONE.lock().unwrap().take();
            state(|s| {
                s.busy = false;
                s.message = result.map(describe);
            });
            fill();
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The whole window, title bar included, as DWM composes it
/// (PrintWindow, PW_RENDERFULLCONTENT): (width, height, BGRA).
unsafe fn capture(hwnd: HWND) -> Result<(i32, i32, Vec<u8>), String> {
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    let mut r = RECT::default();
    GetWindowRect(hwnd, &mut r).map_err(|e| e.to_string())?;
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
    let ok = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(2)).as_bool();
    let bgra = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
    SelectObject(mem, old);
    let _ = DeleteObject(dib.into());
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
    if !ok {
        return Err("PrintWindow failed".into());
    }
    Ok((w, h, bgra))
}

/// Whether the status line's text is in the picture (DWM may hand over a
/// frame from before the controls painted).
unsafe fn painted(hwnd: HWND, w: i32, bgra: &[u8]) -> bool {
    let Some(h) = hwnds() else { return false };
    let (mut wr, mut sr) = (RECT::default(), RECT::default());
    if GetWindowRect(hwnd, &mut wr).is_err() || GetWindowRect(h.status, &mut sr).is_err() {
        return false;
    }
    let (x0, y0) = (sr.left - wr.left, sr.top - wr.top);
    (y0..y0 + 16).any(|y| {
        (x0..x0 + 200).any(|x| {
            let i = ((y * w + x) * 4) as usize;
            bgra.get(i..i + 3).is_some_and(|p| p.iter().all(|c| *c < 96))
        })
    })
}

/// The window as a PNG, retried until its controls are in the picture.
unsafe fn save_snapshot(hwnd: HWND, path: &std::path::Path) -> Result<(), String> {
    let mut shot = capture(hwnd)?;
    for _ in 0..40 {
        if painted(hwnd, shot.0, &shot.2) {
            break;
        }
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW | RDW_FRAME);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        shot = capture(hwnd)?;
    }
    let (w, h, bgra) = shot;
    let rgba: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())
}
