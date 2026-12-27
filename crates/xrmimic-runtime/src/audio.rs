//! XR_OCULUS_audio_device_guid: which Windows audio endpoints are the
//! headset's speakers and microphone. A simulated headset has none of its own,
//! so it answers with this PC's: the default ones, or the first whose name
//! contains XRMIMIC_AUDIO_OUTPUT / XRMIMIC_AUDIO_INPUT (a full endpoint id
//! works too). Apps such as Unreal route their VR audio to what it returns.

use crate::xlog;
use openxr_sys as xr;
use windows::core::PWSTR;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;


/// Entry points of the extension.
pub fn lookup(name: &str) -> Option<xr::pfn::VoidFunction> {
    use std::mem::transmute as t;
    unsafe {
        Some(match name {
            "xrGetAudioOutputDeviceGuidOculus" => t(output_guid as xr::pfn::GetAudioOutputDeviceGuidOculus),
            "xrGetAudioInputDeviceGuidOculus" => t(input_guid as xr::pfn::GetAudioInputDeviceGuidOculus),
            _ => return None,
        })
    }
}

unsafe extern "system" fn output_guid(instance: xr::Instance, buffer: *mut u16) -> xr::Result {
    crate::traced!("xrGetAudioOutputDeviceGuidOculus", [instance], || answer(eRender, "XRMIMIC_AUDIO_OUTPUT", buffer))
}

unsafe extern "system" fn input_guid(instance: xr::Instance, buffer: *mut u16) -> xr::Result {
    crate::traced!("xrGetAudioInputDeviceGuidOculus", [instance], || answer(eCapture, "XRMIMIC_AUDIO_INPUT", buffer))
}

unsafe fn answer(flow: EDataFlow, var: &str, buffer: *mut u16) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    match endpoint(flow, std::env::var(var).ok().filter(|v| !v.is_empty())) {
        Ok((id, name)) => {
            xlog!("{} device: {name} ({id})", if flow == eRender { "audio output" } else { "audio input" });
            let wide: Vec<u16> = id.encode_utf16().take(xr::MAX_AUDIO_DEVICE_STR_SIZE_OCULUS - 1).collect();
            std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len());
            *buffer.add(wide.len()) = 0;
            xr::Result::SUCCESS
        }
        Err(e) => {
            xlog!("{var}: no audio device: {e}");
            xr::Result::ERROR_RUNTIME_FAILURE
        }
    }
}

/// The endpoint's id and friendly name: the default one, or the first active
/// one whose name (or id) contains `want`.
unsafe fn endpoint(flow: EDataFlow, want: Option<String>) -> Result<(String, String), String> {
    // Paired only when it succeeded: the app's own COM stays as it was.
    let co = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
    let found = find(flow, want);
    if co {
        CoUninitialize();
    }
    found
}

/// (A function of its own: its interfaces are gone before COM is.)
unsafe fn find(flow: EDataFlow, want: Option<String>) -> Result<(String, String), String> {
    let devices: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
    let describe = |d: &IMMDevice| -> Result<(String, String), String> {
        let raw: PWSTR = d.GetId().map_err(|e| e.to_string())?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as *const _));
        let name = d
            .OpenPropertyStore(STGM_READ)
            .and_then(|p| p.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default();
        Ok((id, name))
    };
    let Some(want) = want else {
        let d = devices.GetDefaultAudioEndpoint(flow, eConsole).map_err(|e| e.to_string())?;
        return describe(&d);
    };
    let all = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE).map_err(|e| e.to_string())?;
    let needle = want.to_lowercase();
    let mut names = Vec::new();
    for i in 0..all.GetCount().map_err(|e| e.to_string())? {
        let d = all.Item(i).map_err(|e| e.to_string())?;
        let (id, name) = describe(&d)?;
        if name.to_lowercase().contains(&needle) || id.to_lowercase() == needle {
            return Ok((id, name));
        }
        names.push(name);
    }
    Err(format!("none named like {want:?} (there are: {})", names.join(", ")))
}
