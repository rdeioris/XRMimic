// The renderer's shaders, compiled now (DXC, fetched by compushady) and
// embedded: DXIL for D3D12 on Windows, SPIR-V for Vulkan everywhere.

use compushady::{shaders, ShaderBinaryType};
use std::fmt::Write;
use std::path::PathBuf;

const SHADERS: &[(&str, &[(&str, &str)])] = &[
    ("shapes", &[("vs", "vs_6_0"), ("ps", "ps_6_0")]),
    ("ink", &[("vs", "vs_6_0"), ("ps", "ps_6_0")]),
    ("full", &[("vs_full", "vs_6_0"), ("ps_down", "ps_6_0"), ("ps_seen", "ps_6_0"), ("ps_scene", "ps_6_0"), ("ps_spread", "ps_6_0"), ("ps_ground", "ps_6_0")]),
];

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    println!("cargo:rerun-if-changed=shaders");
    let common = std::fs::read_to_string("shaders/common.hlsl").unwrap();
    let mut code = String::new();
    for (file, entries) in SHADERS {
        let source = format!("{common}\n{}", std::fs::read_to_string(format!("shaders/{file}.hlsl")).unwrap());
        for (entry, profile) in *entries {
            let mut kinds = vec![(ShaderBinaryType::Spirv, "spv")];
            if windows {
                kinds.push((ShaderBinaryType::Dxil, "dxil"));
            }
            for (kind, ext) in kinds {
                let blob = shaders::compile_hlsl(&source, entry, profile, kind)
                    .unwrap_or_else(|e| panic!("shaders/{file}.hlsl {entry} ({ext}): {e}"));
                let name = format!("{file}_{entry}.{ext}");
                std::fs::write(out.join(&name), &blob.code).unwrap();
                let id = format!("{}_{}_{}", file, entry, ext).to_uppercase();
                let named = blob.entry_point.clone().unwrap_or_else(|| entry.to_string());
                writeln!(code, "pub const {id}: (&[u8], &str) = (include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}\")), {named:?});").unwrap();
            }
        }
    }
    std::fs::write(out.join("shaders.rs"), code).unwrap();
}
