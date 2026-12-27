// Common controls 6 (themed controls, the UAC shield on a button) and no
// elevation of its own: the selector asks for it only to write HKLM. Also
// XRMimic's icon. A MinGW build gets the icon only: the manifest goes in
// through MSVC's linker.
fn main() {
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows && msvc {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' \
             version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
    if windows {
        // The exe's icon in Explorer and the taskbar.
        println!("cargo:rerun-if-changed=../../assets/xrmimic.ico");
        embed_resource::compile("xrmimic-select.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}
