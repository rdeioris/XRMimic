//! The camera's picture on the D3D11 window's GPU.

use super::Passthrough;
use crate::xlog;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub(super) struct CameraTexture {
    width: u32,
    height: u32,
    tex: ID3D11Texture2D,
    unorm: ID3D11ShaderResourceView,
    srgb: ID3D11ShaderResourceView,
}

impl Passthrough {
    /// The D3D11 window: its newest picture on that GPU.
    pub unsafe fn upload(&mut self, device: &ID3D11Device) {
        let Some(f) = self.pending.take() else { return };
        let f = &f;
        if self.texture.as_ref().is_none_or(|t| t.width != f.width || t.height != f.height) {
            self.texture = make_texture(device, f.width, f.height);
        }
        let Some(t) = &self.texture else { return };
        let Ok(context) = device.GetImmediateContext() else { return };
        context.UpdateSubresource(&t.tex, 0, None, f.bgra.as_ptr() as *const _, f.width * 4, 0);
    }

    /// The camera picture for the shader, read as sRGB when the target is.
    pub fn srv(&self, srgb: bool) -> Option<ID3D11ShaderResourceView> {
        self.camera.as_ref()?;
        let t = self.texture.as_ref()?;
        Some(if srgb { t.srgb.clone() } else { t.unorm.clone() })
    }
}

unsafe fn make_texture(device: &ID3D11Device, width: u32, height: u32) -> Option<CameraTexture> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    if let Err(e) = device.CreateTexture2D(&desc, None, Some(&mut tex)) {
        xlog!("camera texture {width}x{height} failed: {e:?}");
        return None;
    }
    let tex = tex?;
    let view = |format: DXGI_FORMAT| {
        let sd = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
        };
        let mut srv = None;
        device.CreateShaderResourceView(&tex, Some(&sd), Some(&mut srv)).ok().and(srv)
    };
    Some(CameraTexture {
        width,
        height,
        unorm: view(DXGI_FORMAT_B8G8R8A8_UNORM)?,
        srgb: view(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)?,
        tex,
    })
}
