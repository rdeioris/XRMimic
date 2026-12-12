//! xrmimic-server: the XRMimic headset (the simulated user, the window, the
//! control API) in a process of its own. Apps whose runtime is started with
//! XRMIMIC_SERVER=local use it over a named pipe on Windows (XRMIMIC_SERVER_PIPE,
//! default `xrmimic`), Chrome's sandboxed XR process included, or a Unix
//! socket on Linux (`$XDG_RUNTIME_DIR/xrmimic-<name>.sock`).

#[cfg(any(windows, target_os = "linux"))]
fn main() {
    std::process::exit(xrmimic_runtime::server::run());
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    eprintln!("xrmimic-server runs on Windows and Linux only");
    std::process::exit(2);
}
