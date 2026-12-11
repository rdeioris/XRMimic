// The headset window's shaders (shaders/window.hlsl), compiled now (DXC,
// fetched by compushady) and embedded: DXIL for D3D12 on Windows, SPIR-V for
// Vulkan. The runtime runs inside browser sandboxes, where no compiler loads.

use compushady::{shaders, ShaderBinaryType};
use std::fmt::Write;
use std::path::PathBuf;

const ENTRIES: &[(&str, &str)] = &[
    ("vs", "vs_6_0"),
    ("vs_point", "vs_6_0"),
    ("qvs", "vs_6_0"),
    ("gvs", "vs_6_0"),
    ("mvs", "vs_6_0"),
    ("ps", "ps_6_0"),
    ("ps_down", "ps_6_0"),
    ("ps_fill", "ps_6_0"),
    ("qps", "ps_6_0"),
    ("dps", "ps_6_0"),
    ("cps", "ps_6_0"),
    ("fps", "ps_6_0"),
    ("gps", "ps_6_0"),
    ("pps", "ps_6_0"),
    ("bps", "ps_6_0"),
    ("mps", "ps_6_0"),
    ("ps_watch", "ps_6_0"),
];

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    println!("cargo:rerun-if-changed=shaders");
    let source = std::fs::read_to_string("shaders/window.hlsl").unwrap();
    let mut code = String::new();
    for (entry, profile) in ENTRIES {
        let mut kinds = vec![(ShaderBinaryType::Spirv, "spv")];
        if windows {
            kinds.push((ShaderBinaryType::Dxil, "dxil"));
        }
        for (kind, ext) in kinds {
            let blob = shaders::compile_hlsl(&source, entry, profile, kind)
                .unwrap_or_else(|e| panic!("shaders/window.hlsl {entry} ({ext}): {e}"));
            let name = format!("window_{entry}.{ext}");
            std::fs::write(out.join(&name), &blob.code).unwrap();
            let id = format!("{entry}_{ext}").to_uppercase();
            let named = blob.entry_point.clone().unwrap_or_else(|| entry.to_string());
            writeln!(code, "pub const {id}: (&[u8], &str) = (include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}\")), {named:?});").unwrap();
        }
    }
    std::fs::write(out.join("shaders.rs"), code).unwrap();
}
