//! The depth check's grid drawn and read back with Direct3D 11.

use super::{Watch, G};
use crate::xlog;
use windows::core::s;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SHADER: &str = r#"
Texture2D col : register(t0);
Texture2D<float> d0 : register(t1);
Texture2D<float> d1 : register(t2);
SamplerState smp : register(s0);
// Per eye: depth rectangle (x, y, w, h texels) and its range (min, max, near, far).
cbuffer C : register(b0) { float4 r0; float4 r1; float4 i0; float4 i1; float4 grid; };
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float distance_of(float d, float4 i) {
    float z = saturate((d - i.x) / (i.y - i.x));
    float n = i.z, f = i.w;
    if (isinf(n)) return f / max(z, 1e-6);
    if (isinf(f)) return n / max(1 - z, 1e-6);
    return n * f / (f - z * (f - n));
}
// One texel per cell: x = luminance of the colour, y = log of the distance.
float2 ps(float4 p : SV_Position) : SV_Target {
    uint g = (uint)grid.x;
    uint x = (uint)p.x, y = (uint)p.y;
    uint e = x / g;
    float2 uv = float2(((x % g) + 0.5) / g, (y + 0.5) / g);
    float3 c = col.SampleLevel(smp, float2((e + uv.x) * 0.5, uv.y), 0).rgb;
    float4 r = e == 0 ? r0 : r1;
    int3 pix = int3(r.xy + uv * (r.zw - 1), 0);
    float d = e == 0 ? d0.Load(pix) : d1.Load(pix);
    return float2(dot(c, float3(0.299, 0.587, 0.114)), log(max(distance_of(d, e == 0 ? i0 : i1), 1e-3)));
}
"#;

unsafe fn compile(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Option<Vec<u8>> {
    let mut blob = None;
    let mut err = None;
    if D3DCompile(SHADER.as_ptr() as *const _, SHADER.len(), None, None, None, entry, target, 0, 0, &mut blob, Some(&mut err))
        .is_err()
    {
        if let Some(err) = err {
            let msg = std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize());
            xlog!("depth check shader: {}", String::from_utf8_lossy(msg));
        }
        return None;
    }
    let blob = blob?;
    Some(std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec())
}

/// One eye's depth as the window has it.
pub struct EyeDepth<'a> {
    pub srv: &'a ID3D11ShaderResourceView,
    pub slot: &'a crate::gfx::DepthSlot,
}

pub struct DepthWatch {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    target: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    watch: Watch,
}

impl DepthWatch {
    pub unsafe fn new(device: &ID3D11Device) -> Option<DepthWatch> {
        let (vs_code, ps_code) = (compile(s!("vs"), s!("vs_5_0"))?, compile(s!("ps"), s!("ps_5_0"))?);
        let (mut vs, mut ps, mut cb, mut target, mut staging, mut rtv) = (None, None, None, None, None, None);
        device.CreateVertexShader(&vs_code, None, Some(&mut vs)).ok()?;
        device.CreatePixelShader(&ps_code, None, Some(&mut ps)).ok()?;
        device
            .CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 5 * 16,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )
            .ok()?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: G * 2,
            Height: G,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        device.CreateTexture2D(&desc, None, Some(&mut target)).ok()?;
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc
        };
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).ok()?;
        let target = target?;
        device.CreateRenderTargetView(&target, None, Some(&mut rtv)).ok()?;
        Some(DepthWatch {
            vs: vs?,
            ps: ps?,
            cb: cb?,
            target,
            rtv: rtv?,
            staging: staging?,
            watch: Watch::default(),
        })
    }

    /// Called once per window frame with the newest frame's colour (both eyes
    /// side by side) and depth. Returns true when the depth should be turned
    /// over. The caller has set nothing it needs afterwards: this pass sets
    /// its own targets, viewport, shaders and resources.
    pub unsafe fn tick(
        &mut self,
        context: &ID3D11DeviceContext,
        sampler: &ID3D11SamplerState,
        colour: &ID3D11ShaderResourceView,
        eyes: [EyeDepth; 2],
    ) -> bool {
        if !self.watch.due() {
            return false;
        }
        let v = Watch::constants([eyes[0].slot, eyes[1].slot]);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if context.Map(&self.cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_err() {
            return false;
        }
        std::ptr::copy_nonoverlapping(v.as_ptr(), mapped.pData as *mut f32, v.len());
        context.Unmap(&self.cb, 0);
        context.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
        context.OMSetBlendState(None, None, 0xffff_ffff);
        context.RSSetState(None);
        context.RSSetViewports(Some(&[D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: (G * 2) as f32,
            Height: G as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]));
        context.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(&self.vs, None);
        context.PSSetShader(&self.ps, None);
        context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
        context.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
        context.PSSetShaderResources(0, Some(&[Some(colour.clone()), Some(eyes[0].srv.clone()), Some(eyes[1].srv.clone())]));
        context.Draw(3, 0);
        context.PSSetShaderResources(0, Some(&[None, None, None]));
        context.OMSetRenderTargets(None, None);
        context.CopyResource(&self.staging, &self.target);
        // Reading back stalls until the copy is done: a 128 x 64 grid, a few
        // times a second at most.
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        if context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_err() {
            return false;
        }
        let rows = |y: usize| {
            std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize) as *const f32, G as usize * 4).to_vec()
        };
        let turn = self.watch.judge(rows);
        context.Unmap(&self.staging, 0);
        turn
    }
}
