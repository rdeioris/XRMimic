//! A webcam as the passthrough backdrop: Media Foundation's source reader on
//! a thread of its own, keeping the newest frame (BGRA, rows top down) for
//! the headset window to upload.
//!
//! XRMIMIC_PASSTHROUGH_CAMERA picks the camera: unset = the first one, a
//! number = that index, `off` = none (the simulated room only), any other
//! text = the first camera whose name contains it (ignoring case).
//! XRMIMIC_PASSTHROUGH_VIDEO=<file> plays a video file instead, in a loop at
//! its own speed (any format Media Foundation reads: MP4, MOV, WMV, ...).

use crate::xlog;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{Interface, PWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED};

/// Which camera XRMIMIC_PASSTHROUGH_CAMERA asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Off,
    /// A video file, played in a loop.
    Video(std::path::PathBuf),
    First,
    Index(usize),
    Name(String),
}

pub fn choice() -> Choice {
    if let Some(v) = std::env::var_os("XRMIMIC_PASSTHROUGH_VIDEO").filter(|v| !v.is_empty()) {
        return Choice::Video(v.into());
    }
    match std::env::var("XRMIMIC_PASSTHROUGH_CAMERA") {
        Err(_) => Choice::First,
        Ok(v) => {
            let v = v.trim().to_string();
            if v.is_empty() {
                Choice::First
            } else if v.eq_ignore_ascii_case("off") {
                Choice::Off
            } else if let Ok(i) = v.parse() {
                Choice::Index(i)
            } else {
                Choice::Name(v)
            }
        }
    }
}

/// One camera picture: rows top down, B, G, R, 255.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Default)]
struct State {
    name: Option<String>,
    failed: Option<String>,
    frame: Option<Frame>,
    seq: u64,
}

/// An open (or opening) camera. Dropping it closes the camera: its thread
/// stops after the frame it is waiting for.
pub struct Camera {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Camera {
    pub fn open(choice: Choice) -> Camera {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(State::default()));
        let (s, st) = (stop.clone(), state.clone());
        let spawned = std::thread::Builder::new().name("xrmimic-camera".into()).spawn(move || unsafe {
            let co = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let r = match MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                Ok(()) => {
                    let r = capture(&choice, &s, &st);
                    let _ = MFShutdown();
                    r
                }
                Err(e) => Err(format!("Media Foundation did not start: {e}")),
            };
            if co {
                CoUninitialize();
            }
            let name = st.lock().unwrap().name.clone();
            match (r, name) {
                (Err(e), None) => {
                    xlog!("passthrough camera not opened, using the simulated room: {e}");
                    st.lock().unwrap().failed = Some(e);
                }
                (Err(e), Some(n)) => {
                    xlog!("passthrough camera \"{n}\" failed, using the simulated room: {e}");
                    let mut g = st.lock().unwrap();
                    g.failed = Some(e);
                    g.name = None;
                }
                (Ok(()), Some(n)) => xlog!("passthrough camera \"{n}\" closed"),
                (Ok(()), None) => {}
            }
        });
        let thread = match spawned {
            Ok(t) => Some(t),
            Err(e) => {
                state.lock().unwrap().failed = Some(format!("no camera thread: {e}"));
                None
            }
        };
        Camera { stop, state, thread }
    }

    /// The camera's name once it delivers pictures.
    pub fn name(&self) -> Option<String> {
        let s = self.state.lock().unwrap();
        if s.seq > 0 {
            s.name.clone()
        } else {
            None
        }
    }

    pub fn failed(&self) -> bool {
        self.state.lock().unwrap().failed.is_some()
    }

    /// The newest picture, if there is one the caller has not had (`seen`).
    pub fn take_frame(&self, seen: &mut u64) -> Option<Frame> {
        let mut s = self.state.lock().unwrap();
        if s.seq == *seen {
            return None;
        }
        *seen = s.seq;
        s.frame.take()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Let the thread let go of the camera (it ends after the frame it
        // waits for), but do not hang the window on a stuck one.
        let Some(t) = self.thread.take() else { return };
        let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while !t.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if t.is_finished() {
            let _ = t.join();
        }
    }
}

unsafe fn device_name(d: &IMFActivate) -> String {
    let mut p = PWSTR::null();
    let mut n = 0u32;
    if d.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut p, &mut n).is_err() || p.is_null() {
        return "camera".into();
    }
    let s = p.to_string().unwrap_or_else(|_| "camera".into());
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// Width and height packed in MF_MT_FRAME_SIZE.
unsafe fn frame_size(t: &IMFMediaType) -> Option<(u32, u32)> {
    let v = t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
    Some(((v >> 32) as u32, v as u32))
}

/// A Media Foundation error as "what: error".
fn e(what: &str) -> impl FnOnce(windows::core::Error) -> String + '_ {
    move |err| format!("{what}: {err}")
}

unsafe fn capture(choice: &Choice, stop: &AtomicBool, state: &Mutex<State>) -> Result<(), String> {
    if let Choice::Video(path) = choice {
        return play(path, stop, state);
    }
    let mut attrs = None;
    MFCreateAttributes(&mut attrs, 1).map_err(e("MFCreateAttributes"))?;
    let attrs = attrs.ok_or("no attributes")?;
    attrs
        .SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
        .map_err(e("SetGUID"))?;
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    MFEnumDeviceSources(&attrs, &mut list, &mut n).map_err(e("MFEnumDeviceSources"))?;
    let mut devices = Vec::new();
    for i in 0..n as usize {
        if let Some(d) = (*list.add(i)).take() {
            devices.push(d);
        }
    }
    if !list.is_null() {
        CoTaskMemFree(Some(list as *const _));
    }
    let names: Vec<String> = devices.iter().map(|d| device_name(d)).collect();
    xlog!("cameras: {names:?}");
    let index = match choice {
        Choice::Off => return Err("XRMIMIC_PASSTHROUGH_CAMERA=off".into()),
        Choice::Video(_) => unreachable!("videos are played above"),
        Choice::First => 0,
        Choice::Index(i) => *i,
        Choice::Name(want) => {
            let want = want.to_lowercase();
            names
                .iter()
                .position(|n| n.to_lowercase().contains(&want))
                .ok_or_else(|| format!("no camera's name contains \"{want}\" (cameras: {names:?})"))?
        }
    };
    let Some(device) = devices.get(index) else {
        return Err(if devices.is_empty() { "no camera found".into() } else { format!("no camera {index} (cameras: {names:?})") });
    };
    let name = names[index].clone();
    let source: IMFMediaSource = device.ActivateObject().map_err(e(&format!("opening \"{name}\"")))?;
    let result = read_frames(&source, &name, stop, state);
    let _ = source.Shutdown();
    let _ = device.ShutdownObject();
    result
}

/// Reader attributes: the reader converts the source's own format (YUY2,
/// MJPG, H.264, ...) to RGB32 or NV12.
unsafe fn reader_attributes() -> Result<IMFAttributes, String> {
    let mut attrs = None;
    MFCreateAttributes(&mut attrs, 1).map_err(e("MFCreateAttributes"))?;
    let attrs = attrs.ok_or("no attributes")?;
    let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
    Ok(attrs)
}

/// A video file, in a loop, each frame shown at its own time.
unsafe fn play(path: &std::path::Path, stop: &AtomicBool, state: &Mutex<State>) -> Result<(), String> {
    let url = windows::core::HSTRING::from(path.as_os_str());
    let reader = MFCreateSourceReaderFromURL(&url, &reader_attributes()?)
        .map_err(e(&format!("opening the video {}", path.display())))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    read_frames_from(&reader, &name, true, stop, state)
}

unsafe fn read_frames(source: &IMFMediaSource, name: &str, stop: &AtomicBool, state: &Mutex<State>) -> Result<(), String> {
    let reader = MFCreateSourceReaderFromMediaSource(source, &reader_attributes()?)
        .map_err(e("MFCreateSourceReaderFromMediaSource"))?;
    read_frames_from(&reader, name, false, stop, state)
}

/// The reader's frames into `state` until `stop`: a camera's as they come, a
/// video's (`looped`) at their timestamps and from the start again at its end.
unsafe fn read_frames_from(
    reader: &IMFSourceReader,
    name: &str,
    looped: bool,
    stop: &AtomicBool,
    state: &Mutex<State>,
) -> Result<(), String> {
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    // The camera's own format nearest 1280 x 720 (a video keeps its own).
    let mut best: Option<(u32, IMFMediaType)> = None;
    for i in if looped { 1.. } else { 0.. } {
        if looped {
            break;
        }
        let Ok(t) = reader.GetNativeMediaType(stream, i) else { break };
        let Some((w, h)) = frame_size(&t) else { continue };
        let score = w.abs_diff(1280) + h.abs_diff(720);
        if best.as_ref().is_none_or(|(s, _)| score < *s) {
            best = Some((score, t));
        }
    }
    if let Some((_, t)) = &best {
        let _ = reader.SetCurrentMediaType(stream, None, t);
    }
    let want = MFCreateMediaType().map_err(e("MFCreateMediaType"))?;
    want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e("SetGUID"))?;
    want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(e("SetGUID"))?;
    let mut nv12 = false;
    if reader.SetCurrentMediaType(stream, None, &want).is_err() {
        want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(e("SetGUID"))?;
        reader.SetCurrentMediaType(stream, None, &want).map_err(e("neither RGB32 nor NV12 output"))?;
        nv12 = true;
    }
    let layout = |reader: &IMFSourceReader| -> Result<(u32, u32, i32), String> {
        let t = reader.GetCurrentMediaType(stream).map_err(e("GetCurrentMediaType"))?;
        let (w, h) = frame_size(&t).ok_or("no frame size")?;
        let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(if nv12 { w as i32 } else { w as i32 * 4 });
        Ok((w, h, stride))
    };
    let (mut w, mut h, mut stride) = layout(&reader)?;
    xlog!(
        "passthrough {} \"{name}\" opened: {w}x{h} {}",
        if looped { "video" } else { "camera" },
        if nv12 { "NV12" } else { "RGB32" }
    );
    state.lock().unwrap().name = Some(name.to_string());
    // A video's clock: when its time 0 was, on ours.
    let mut start = std::time::Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let mut flags = 0u32;
        let mut sample = None;
        let mut time = 0i64;
        reader
            .ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))
            .map_err(e("ReadSample"))?;
        if looped && flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            // From the start again.
            let mut zero = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::default();
            (*zero.Anonymous.Anonymous).vt = windows::Win32::System::Variant::VT_I8;
            (*zero.Anonymous.Anonymous).Anonymous.hVal = 0;
            reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &zero).map_err(e("SetCurrentPosition"))?;
            start = std::time::Instant::now();
            continue;
        }
        if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
            return Err(format!("the camera stopped (flags {flags:#x})"));
        }
        if looped && sample.is_some() {
            // Shown at its time (100 ns units), not as fast as it decodes.
            let due = start + std::time::Duration::from_nanos(time.max(0) as u64 * 100);
            while std::time::Instant::now() < due && !stop.load(Ordering::SeqCst) {
                std::thread::sleep((due - std::time::Instant::now()).min(std::time::Duration::from_millis(20)));
            }
        }
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            (w, h, stride) = layout(&reader)?;
        }
        let Some(sample) = sample else { continue };
        let Ok(buf) = sample.ConvertToContiguousBuffer() else { continue };
        let frame = if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
            let mut p = std::ptr::null_mut();
            let mut pitch = 0i32;
            if b2.Lock2D(&mut p, &mut pitch).is_err() {
                continue;
            }
            let f = convert(p, pitch, w, h, nv12);
            let _ = b2.Unlock2D();
            f
        } else {
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            if buf.Lock(&mut p, None, Some(&mut len)).is_err() {
                continue;
            }
            // A negative stride: the buffer starts with the bottom row.
            let rows = if nv12 { 1 } else { h as usize };
            let need = stride.unsigned_abs() as usize * h as usize * if nv12 { 3 } else { 2 } / 2;
            let f = if (len as usize) < need {
                None
            } else {
                let first = if stride < 0 { p.add((rows - 1) * stride.unsigned_abs() as usize) } else { p };
                convert(first, stride, w, h, nv12)
            };
            let _ = buf.Unlock();
            f
        };
        if let Some(f) = frame {
            let mut s = state.lock().unwrap();
            s.frame = Some(f);
            s.seq += 1;
        }
    }
    Ok(())
}

/// A frame from its first row (`row0`) and pitch into BGRA rows top down.
unsafe fn convert(row0: *const u8, pitch: i32, w: u32, h: u32, nv12: bool) -> Option<Frame> {
    if row0.is_null() || w == 0 || h == 0 {
        return None;
    }
    let (wu, hu) = (w as usize, h as usize);
    let mut bgra = vec![255u8; wu * hu * 4];
    let row = |y: usize| row0.offset(y as isize * pitch as isize);
    if !nv12 {
        for y in 0..hu {
            let src = std::slice::from_raw_parts(row(y), wu * 4);
            let dst = &mut bgra[y * wu * 4..(y + 1) * wu * 4];
            for x in 0..wu {
                dst[x * 4..x * 4 + 3].copy_from_slice(&src[x * 4..x * 4 + 3]);
            }
        }
    } else {
        // NV12: the Y plane, then interleaved U, V at half resolution (BT.601).
        let uv0 = row0.offset(hu as isize * pitch as isize);
        for y in 0..hu {
            let ys = std::slice::from_raw_parts(row(y), wu);
            let uvs = std::slice::from_raw_parts(uv0.offset((y / 2) as isize * pitch as isize), wu);
            for x in 0..wu {
                let c = (ys[x] as f32 - 16.0) * 1.164;
                let u = uvs[x & !1] as f32 - 128.0;
                let v = uvs[(x & !1) + 1] as f32 - 128.0;
                let o = (y * wu + x) * 4;
                bgra[o] = (c + 2.017 * u).clamp(0.0, 255.0) as u8;
                bgra[o + 1] = (c - 0.392 * u - 0.813 * v).clamp(0.0, 255.0) as u8;
                bgra[o + 2] = (c + 1.596 * v).clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(Frame { width: w, height: h, bgra })
}
