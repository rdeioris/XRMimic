//! What the headset window's GPU cost is made of: a window of the headset
//! window's size doing one more piece of its per-frame work at a time.
//!
//!   window_cost d3d11   a D3D11 flip swapchain, cleared and presented each vsync
//!   window_cost a       a D3D12 device made as the window makes it, idle
//!   window_cost b       + a compushady swapchain presenting a cleared texture
//!   window_cost c       + one empty submission a frame, waited for
//!   window_cost d       + the queue waiting on a shared D3D11 fence first
//!   window_cost e       + a hub-sized D3D11 texture imported, a copy from it a frame
//!
//! Runs until closed or killed.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "a".into());
    if let Err(e) = unsafe { run(&mode) } {
        eprintln!("window_cost: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
const SIZE: (u32, u32) = (1800, 1085);

#[cfg(windows)]
unsafe fn window() -> Result<windows::Win32::Foundation::HWND, String> {
    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            if m == WM_DESTROY {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            DefWindowProcW(h, m, w, l)
        }
    }
    let inst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
    let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: w!("window_cost"), ..Default::default() };
    RegisterClassW(&class);
    let mut r = RECT { left: 0, top: 0, right: SIZE.0 as i32, bottom: SIZE.1 as i32 };
    let _ = AdjustWindowRect(&mut r, WS_OVERLAPPEDWINDOW, false);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("window_cost"),
        w!("window_cost"),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        40,
        40,
        r.right - r.left,
        r.bottom - r.top,
        None,
        None,
        Some(inst.into()),
        None,
    )
    .map_err(|e| e.to_string())?;
    Ok(hwnd)
}

/// False once the window is closed.
#[cfg(windows)]
unsafe fn pump() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let mut msg = MSG::default();
    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
        if msg.message == WM_QUIT {
            return false;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    true
}

#[cfg(windows)]
struct QueueLock {
    held: std::sync::Mutex<bool>,
    free: std::sync::Condvar,
}

#[cfg(windows)]
static QUEUE_LOCK: QueueLock = QueueLock { held: std::sync::Mutex::new(false), free: std::sync::Condvar::new() };

#[cfg(windows)]
unsafe extern "C" fn queue_lock(ctx: *const std::ffi::c_void) {
    let l = &*(ctx as *const QueueLock);
    let mut held = l.held.lock().unwrap();
    while *held {
        held = l.free.wait(held).unwrap();
    }
    *held = true;
}

#[cfg(windows)]
unsafe extern "C" fn queue_unlock(ctx: *const std::ffi::c_void) {
    let l = &*(ctx as *const QueueLock);
    *l.held.lock().unwrap() = false;
    l.free.notify_one();
}

#[cfg(windows)]
unsafe fn run(mode: &str) -> Result<(), String> {
    use compushady::*;
    use windows::core::Interface;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    let e = |e: windows::core::Error| e.to_string();
    let ce = |e: compushady::Error| e.to_string();

    let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(e)?;
    let adapter = factory.EnumAdapters1(0).map_err(e)?;
    let luid = adapter.GetDesc1().map_err(e)?.AdapterLuid;
    let hwnd = window()?;

    // The hub's side (and the D3D11 baseline): D3D11 on the adapter.
    let mut dev = None;
    let mut ctx = None;
    D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&[D3D_FEATURE_LEVEL_11_1]), D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)).map_err(e)?;
    let (dev, ctx) = (dev.unwrap(), ctx.unwrap());

    if mode == "d3d11" {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: SIZE.0,
            Height: SIZE.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let sc = factory.CreateSwapChainForHwnd(&dev, hwnd, &desc, None, None).map_err(e)?;
        while pump() {
            let back: ID3D11Texture2D = sc.GetBuffer(0).map_err(e)?;
            let mut rtv = None;
            dev.CreateRenderTargetView(&back, None, Some(&mut rtv)).map_err(e)?;
            ctx.ClearRenderTargetView(rtv.as_ref().unwrap(), &[0.06, 0.07, 0.09, 1.0]);
            let _ = sc.Present(1, DXGI_PRESENT(0));
        }
        return Ok(());
    }

    // The window's device, as canvas::device_on makes it.
    let mut d12: Option<ID3D12Device> = None;
    D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut d12).map_err(e)?;
    let d12 = d12.unwrap();
    let q = |t| d12.CreateCommandQueue::<ID3D12CommandQueue>(&D3D12_COMMAND_QUEUE_DESC { Type: t, ..Default::default() }).map_err(e);
    let queues = [q(D3D12_COMMAND_LIST_TYPE_DIRECT)?, q(D3D12_COMMAND_LIST_TYPE_COMPUTE)?, q(D3D12_COMMAND_LIST_TYPE_COPY)?];
    let mut handles = [0u64; 8];
    handles[0] = d12.as_raw() as u64;
    for (i, q) in queues.iter().enumerate() {
        handles[i + 1] = q.as_raw() as u64;
    }
    let native = NativeDevice {
        version: NATIVE_VERSION,
        backend: NATIVE_BACKEND_D3D12,
        handles,
        features: 0,
        queue_lock: NativeLock { ctx: &QUEUE_LOCK as *const QueueLock as *const std::ffi::c_void, lock: Some(queue_lock), unlock: Some(queue_unlock) },
    };
    let device = Device::adopt_native(&native).map_err(ce)?;
    let _ = luid;
    if mode == "a" {
        while pump() {
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        return Ok(());
    }

    use raw_window_handle::*;
    let h = std::num::NonZeroIsize::new(hwnd.0 as isize).unwrap();
    let swapchain = device
        .create_swapchain(
            RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
            RawWindowHandle::Win32(Win32WindowHandle::new(h)),
            SwapchainDesc { format: Format::B8G8R8A8_UNORM, num_buffers: 2, width: SIZE.0, height: SIZE.1, ..Default::default() },
        )
        .map_err(ce)?;
    let canvas = device.create_texture(TextureDesc::d2(SIZE.0, SIZE.1, Format::B8G8R8A8_UNORM)).map_err(ce)?;
    let mut list = device.create_command_list().map_err(ce)?;
    list.begin_render(&RenderPassDesc { color: &[ColorTarget { view: &canvas, load: Load::Clear([0.06, 0.07, 0.09, 1.0]), store: true }], depth: None }).map_err(ce)?;
    list.end_render().map_err(ce)?;
    device.submit(list).map_err(ce)?.wait().map_err(ce)?;

    // d, e: the hub's fence (and texture), signalled each frame on D3D11.
    let ctx4: ID3D11DeviceContext4 = ctx.cast().map_err(e)?;
    let dev5: ID3D11Device5 = dev.cast().map_err(e)?;
    let mut fence11: Option<ID3D11Fence> = None;
    dev5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence11).map_err(e)?;
    let fence11 = fence11.unwrap();
    let fh = fence11.CreateSharedHandle(None, 0x1000_0000, None).map_err(e)?;
    let mut fence12: Option<ID3D12Fence> = None;
    d12.OpenSharedHandle(fh, &mut fence12).map_err(e)?;
    let fence12 = fence12.unwrap();
    let hub = if mode == "e" {
        let (w, h) = (3664u32, 1920u32);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED.0) as u32,
        };
        let mut tex = None;
        dev.CreateTexture2D(&desc, None, Some(&mut tex)).map_err(e)?;
        let tex = tex.unwrap();
        let handle = tex.cast::<IDXGIResource1>().map_err(e)?.CreateSharedHandle(None, (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0, None).map_err(e)?;
        let mut r: Option<ID3D12Resource> = None;
        d12.OpenSharedHandle(handle, &mut r).map_err(e)?;
        let rd = r.unwrap().GetDesc();
        let bytes = d12.GetResourceAllocationInfo(0, &[rd]).SizeInBytes;
        let shared = SharedMemory {
            version: SHARED_VERSION,
            handle_type: SHARED_HANDLE_D3D12_RESOURCE,
            handle: handle.0 as u64,
            size: bytes,
            offset: 0,
            dedicated: 1,
            memory_type: u32::MAX,
            dimension: 2,
            width: w,
            height: h,
            depth: 1,
            slices: 1,
            mips: 1,
            ..Default::default()
        };
        Some((tex, device.import_texture(&shared, TextureDesc::d2(w, h, Format::B8G8R8A8_UNORM)).map_err(ce)?))
    } else {
        None
    };

    let tiny = device.create_texture(TextureDesc::d2(4, 4, Format::B8G8R8A8_UNORM)).map_err(ce)?;
    let submits: u32 = std::env::var("WINDOW_COST_SUBMITS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let mut value = 0u64;
    while pump() {
        if matches!(mode, "c" | "d" | "e") {
            let mut list = device.create_command_list().map_err(ce)?;
            if let Some((_, imported)) = &hub {
                list.copy(imported, &canvas, &CopyRegion { width: SIZE.0, height: SIZE.1, depth: 1, ..Default::default() }).map_err(ce)?;
            }
            if matches!(mode, "d" | "e") {
                value += 1;
                ctx4.Signal(&fence11, value).map_err(e)?;
                ctx.Flush();
                queue_lock(native.queue_lock.ctx);
                let waited = queues[0].Wait(&fence12, value);
                queue_unlock(native.queue_lock.ctx);
                waited.map_err(e)?;
            }
            device.submit(list).map_err(ce)?.wait().map_err(ce)?;
            // WINDOW_COST_SUBMITS=n: n - 1 more empty submissions, each waited for.
            for _ in 1..submits {
                let mut list = device.create_command_list().map_err(ce)?;
                list.begin_render(&RenderPassDesc { color: &[ColorTarget { view: &tiny, load: Load::Clear([0.0, 0.0, 0.0, 1.0]), store: true }], depth: None }).map_err(ce)?;
                list.end_render().map_err(ce)?;
                device.submit(list).map_err(ce)?.wait().map_err(ce)?;
            }
        }
        swapchain.present(&canvas, 0, 0).map_err(ce)?;
    }
    let _ = CloseHandle(fh);
    Ok(())
}
