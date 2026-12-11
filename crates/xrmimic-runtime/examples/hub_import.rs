//! Can the compushady window read the hub? A D3D11 texture shared by NT
//! handle, written on D3D11 and fenced with a shared D3D11 fence, imported
//! into compushady (D3D12, the same adapter picked by LUID), waited for on
//! the GPU and read back.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    if let Err(e) = unsafe { probe() } {
        eprintln!("hub_import: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
unsafe fn probe() -> Result<(), String> {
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

    // The hub's side: D3D11 on the first hardware adapter.
    let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(e)?;
    let adapter = factory.EnumAdapters1(0).map_err(e)?;
    let luid = adapter.GetDesc1().map_err(e)?.AdapterLuid;
    let mut dev = None;
    let mut ctx = None;
    D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&[D3D_FEATURE_LEVEL_11_1]), D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)).map_err(e)?;
    let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
    let dev5: ID3D11Device5 = dev.cast().map_err(e)?;
    let ctx4: ID3D11DeviceContext4 = ctx.cast().map_err(e)?;
    let (w, h) = (64u32, 32u32);
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED.0) as u32,
    };
    let mut tex = None;
    dev.CreateTexture2D(&desc, None, Some(&mut tex)).map_err(e)?;
    let tex = tex.unwrap();
    let res1: IDXGIResource1 = tex.cast().map_err(e)?;
    let handle = res1.CreateSharedHandle(None, (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0, None).map_err(e)?;
    let mut fence: Option<ID3D11Fence> = None;
    dev5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence).map_err(e)?;
    let fence = fence.unwrap();
    let fence_handle = fence.CreateSharedHandle(None, 0x1000_0000, None).map_err(e)?; // GENERIC_ALL

    // The window's side: compushady D3D12 on the same adapter.
    let device = Device::discover(BackendKind::D3D12)
        .map_err(ce)?
        .into_iter()
        .find(|d| {
            d.export_native().is_ok_and(|n| {
                let raw = n.handles[0] as *mut std::ffi::c_void;
                ID3D12Device::from_raw_borrowed(&raw).is_some_and(|d12| {
                    let l = d12.GetAdapterLuid();
                    l.LowPart == luid.LowPart && l.HighPart == luid.HighPart
                })
            })
        })
        .ok_or("no compushady D3D12 device on the hub's adapter")?;
    println!("compushady on {} (LUID matched)", device.info().name);
    let native = device.export_native().map_err(ce)?;
    let raw = native.handles[0] as *mut std::ffi::c_void;
    let d12 = ID3D12Device::from_raw_borrowed(&raw).unwrap().clone();
    let rawq = native.handles[1] as *mut std::ffi::c_void;
    let queue = ID3D12CommandQueue::from_raw_borrowed(&rawq).unwrap().clone();

    // Import the texture through compushady's own path.
    let shared = SharedMemory {
        version: SHARED_VERSION,
        handle_type: SHARED_HANDLE_D3D12_RESOURCE,
        handle: handle.0 as u64,
        size: 65536,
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
    let imported = device.import_texture(&shared, TextureDesc::d2(w, h, Format::R8G8B8A8_UNORM));
    let imported = match imported {
        Ok(t) => {
            println!("import_texture of a D3D11 NT handle: ok");
            t
        }
        Err(err) => {
            println!("import_texture of a D3D11 NT handle: {err}; adopting through OpenSharedHandle");
            let mut r: Option<ID3D12Resource> = None;
            d12.OpenSharedHandle(handle, &mut r).map_err(e)?;
            let r = r.unwrap();
            let nr = NativeResource { version: NATIVE_VERSION, handles: [r.as_raw() as u64, 0], state: NATIVE_STATE_COMMON, ..Default::default() };
            std::mem::forget(r); // adopt borrows it: keep it alive for the probe
            device.adopt_texture(&nr, TextureDesc::d2(w, h, Format::R8G8B8A8_UNORM)).map_err(ce)?
        }
    };
    let mut f12: Option<ID3D12Fence> = None;
    d12.OpenSharedHandle(fence_handle, &mut f12).map_err(e)?;
    let f12 = f12.unwrap();

    for (round, colour) in [[1.0f32, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]].iter().enumerate() {
        // The hub writes and signals; the CPU does not wait for it.
        let mut rtv = None;
        dev.CreateRenderTargetView(&tex, None, Some(&mut rtv)).map_err(e)?;
        ctx.ClearRenderTargetView(rtv.as_ref().unwrap(), colour);
        let value = round as u64 + 1;
        ctx4.Signal(&fence, value).map_err(e)?;
        ctx.Flush();
        // The window: its queue waits on the GPU, then copies and reads.
        let lock = |on: bool| {
            let f = if on { native.queue_lock.lock } else { native.queue_lock.unlock };
            if let Some(f) = f {
                f(native.queue_lock.ctx)
            }
        };
        lock(true);
        let waited = queue.Wait(&f12, value);
        lock(false);
        waited.map_err(e)?;
        let rb = device.create_buffer(BufferDesc { size: imported.size(), heap_type: HeapType::Readback, ..Default::default() }).map_err(ce)?;
        imported.copy_to(&rb, &CopyRegion::default()).map_err(ce)?;
        let px = rb.readback2d(imported.row_pitch(), w, h, 4).map_err(ce)?;
        let want = colour.map(|c| (c * 255.0) as u8);
        let ok = px.chunks(4).all(|p| p == want);
        println!("round {round}: fence {value} waited on the GPU, read {:?} want {:?}: {}", &px[..4], want, if ok { "ok" } else { "WRONG" });
        if !ok {
            return Err("the imported texture did not show the hub's write".into());
        }
    }
    let _ = CloseHandle(handle);
    let _ = CloseHandle(fence_handle);
    Ok(())
}
