//! What the selector does, without its window: list the runtimes, make one
//! the system's active runtime (elevating for HKLM), remember the previous.

use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
use xrmimic_runtime::runtimes::{self, Root, RuntimeEntry, WriteError};

/// Exit codes of `--set`.
pub mod code {
    pub const OK: i32 = 0;
    pub const USAGE: i32 = 2;
    /// The manifest is missing, unreadable, or its DLL is.
    pub const BAD_MANIFEST: i32 = 3;
    /// The registry write failed (or was not allowed).
    pub const REGISTRY: i32 = 4;
    /// ActiveRuntime was written, but Chrome's sandbox could not be let in.
    pub const GRANT: i32 = 5;
    /// The elevated run did not happen: Windows did not get approval.
    pub const NOT_ELEVATED: i32 = 6;
}

/// A runtime as the selector shows it.
#[derive(Clone, Debug)]
pub struct Item {
    pub entry: RuntimeEntry,
    /// Why it cannot be made active, if it cannot.
    pub problem: Option<String>,
}

impl Item {
    pub fn line(&self) -> String {
        let mut s = format!("{}{}", if self.entry.active { "\u{25CF} " } else { "  " }, self.entry.name);
        if self.entry.active {
            s.push_str(" (active)");
        }
        s.push_str(&format!("  {}", self.entry.manifest));
        if let Some(p) = &self.problem {
            s.push_str(&format!("  [cannot be used: {p}]"));
        }
        s
    }
}

/// `xrmimic.json` beside this exe, or the checkout's it was built in: listed,
/// registered or not.
pub fn own_manifest() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let built = || dir.ends_with(Path::new("target").join("release")).then(|| dir.join(r"..\..\xrmimic.json"));
    let m = Some(dir.join("xrmimic.json")).filter(|m| m.exists()).or_else(built).filter(|m| m.exists())?;
    Some(absolute(&m.display().to_string()))
}

pub fn items() -> Vec<Item> {
    let extra: Vec<String> = own_manifest().into_iter().collect();
    let only_32 = runtimes::available_runtimes_32_only(&Root::from_env());
    runtimes::list_with(&extra)
        .into_iter()
        .map(|entry| {
            let problem = if only_32.iter().any(|m| runtimes::same_path(m, &entry.manifest)) {
                Some("a 32-bit runtime (for 32-bit apps), not the system's 64-bit one".to_string())
            } else {
                runtimes::manifest_problem(&entry.manifest)
            };
            Item { problem, entry }
        })
        .collect()
}

/// An absolute manifest path (relative ones are taken from the current folder).
pub fn absolute(manifest: &str) -> String {
    let p = Path::new(manifest.trim().trim_matches('"'));
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    abs.display().to_string()
}

#[cfg(windows)]
/// The folders Chrome's sandbox must read for this manifest: the manifest's,
/// and the DLL's when it is not inside it.
fn grant_dirs(manifest: &str) -> Vec<PathBuf> {
    let m = Path::new(manifest);
    let Some(dir) = m.parent().map(Path::to_path_buf) else { return Vec::new() };
    let mut out = vec![dir.clone()];
    let lib = std::fs::read_to_string(m).ok().and_then(|j| runtimes::library_path(m, &j));
    if let Some(lib_dir) = lib.and_then(|l| l.parent().map(Path::to_path_buf)) {
        let inside = std::path::absolute(&lib_dir).is_ok_and(|l| l.starts_with(&dir));
        if !inside {
            out.push(lib_dir);
        }
    }
    out
}

#[cfg(windows)]
/// `icacls <dir> /grant *S-1-15-2-1:(OI)(CI)(RX)`: ALL APPLICATION PACKAGES
/// (Chrome's sandboxed XR process) may read and run what is in `dir`.
fn grant(dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("icacls");
    cmd.arg(dir).arg("/grant").arg(format!("{}:(OI)(CI)(RX)", runtimes::ALL_APP_PACKAGES)).arg("/Q");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = cmd.output().map_err(|e| format!("cannot run icacls: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stdout).trim().to_string() + String::from_utf8_lossy(&out.stderr).trim();
        Err(format!("icacls failed on {}: {msg}", dir.display()))
    }
}

/// Write `manifest` as the active runtime and, for XRMimic, let Chrome's
/// sandbox read it. `log` gets one line per step. Err(exit code, message).
pub fn apply(root: &Root, manifest: &str, log: &mut Vec<String>) -> Result<(), (i32, String)> {
    if let Some(p) = runtimes::manifest_problem(manifest) {
        return Err((code::BAD_MANIFEST, format!("{manifest}: {p}; not made active")));
    }
    match runtimes::write_active(root, manifest) {
        Ok(()) => log.push(format!("ActiveRuntime in {} = {manifest}", root.describe())),
        Err(WriteError::Denied) => return Err((code::REGISTRY, format!("not allowed to write {}", root.describe()))),
        Err(WriteError::Other(e)) => return Err((code::REGISTRY, e)),
    }
    #[cfg(windows)]
    let json = std::fs::read_to_string(manifest).ok();
    #[cfg(windows)]
    if runtimes::is_xrmimic(manifest, json.as_deref()) {
        for dir in grant_dirs(manifest) {
            grant(&dir).map_err(|e| (code::GRANT, e))?;
            log.push(format!("granted ALL APPLICATION PACKAGES (*S-1-15-2-1) read and execute on {}", dir.display()));
        }
    }
    Ok(())
}

/// What `set` did, line by line.
pub struct Outcome {
    pub log: Vec<String>,
}

/// Make `manifest` the system's active runtime: here if this process may
/// write the key, else through an elevated copy of this exe (Windows asks).
/// The runtime it replaces is saved for "Restore previous" in this user's HKCU.
pub fn set(manifest: &str) -> Result<Outcome, (i32, String)> {
    let manifest = absolute(manifest);
    if let Some(p) = runtimes::manifest_problem(&manifest) {
        return Err((code::BAD_MANIFEST, format!("{manifest}: {p}; not made active")));
    }
    let root = Root::from_env();
    let previous = runtimes::active_runtime_in(&root);
    let mut log = Vec::new();
    let result = match apply(&root, &manifest, &mut log) {
        Err((code::REGISTRY, _)) if root == Root::Machine && !elevated() => set_elevated(&manifest).map(|l| log.extend(l)),
        r => r,
    };
    let now = runtimes::active_runtime_in(&root);
    let changed = now.as_deref().is_some_and(|n| runtimes::same_path(n, &manifest));
    // Keep what it replaced, even when a later step (the grant) failed.
    if changed {
        if let Some(prev) = previous.as_deref().filter(|p| !runtimes::same_path(p, &manifest)) {
            match runtimes::save_previous(&root, prev) {
                Ok(()) => log.push(format!("previous runtime saved: {prev}")),
                Err(e) => log.push(format!("warning: {e}")),
            }
        }
    }
    result?;
    if !changed {
        return Err((code::REGISTRY, format!("ActiveRuntime is still {now:?}")));
    }
    Ok(Outcome { log })
}

/// Run `<this exe> --set <manifest> --elevated --log <file>` elevated and
/// return the lines it logged.
#[cfg(windows)]
fn set_elevated(manifest: &str) -> Result<Vec<String>, (i32, String)> {
    let exe = std::env::current_exe().map_err(|e| (code::NOT_ELEVATED, e.to_string()))?;
    let log_file = std::env::temp_dir().join(format!("xrmimic-select-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log_file);
    let params = format!(r#"--set "{manifest}" --elevated --log "{}""#, log_file.display());
    let exe_w = windows::core::HSTRING::from(exe.as_os_str());
    let result = runtimes::run_elevated(&exe_w, &params, true).map_err(|e| (code::NOT_ELEVATED, e));
    let lines: Vec<String> = std::fs::read_to_string(&log_file)
        .unwrap_or_default()
        .lines()
        .map(|l| format!("(elevated) {l}"))
        .collect();
    let _ = std::fs::remove_file(&log_file);
    match result? {
        0 => Ok(lines),
        c => Err((c as i32, if lines.is_empty() { format!("the elevated run exited with {c}") } else { lines.join("\n") })),
    }
}

#[cfg(not(windows))]
fn set_elevated(_: &str) -> Result<Vec<String>, (i32, String)> {
    Err((code::NOT_ELEVATED, "Windows only".into()))
}

/// Whether this process runs elevated (its token).
#[cfg(windows)]
pub fn elevated() -> bool {
    use windows::Win32::UI::Shell::IsUserAnAdmin;
    unsafe { IsUserAnAdmin().as_bool() }
}

#[cfg(not(windows))]
pub fn elevated() -> bool {
    false
}

/// The elevated half of `--set`: apply, write the log for the caller, exit.
pub fn run_elevated_set(manifest: &str, log_file: Option<&Path>) -> i32 {
    let root = Root::from_env();
    let mut log = Vec::new();
    let code = match apply(&root, manifest, &mut log) {
        Ok(()) => code::OK,
        Err((c, e)) => {
            log.push(format!("error: {e}"));
            c
        }
    };
    if let Some(f) = log_file {
        let _ = std::fs::write(f, log.join("\n") + "\n");
    }
    code
}

/// The status line: what is active.
pub fn status(items: &[Item]) -> String {
    let root = Root::from_env();
    let test = if root == Root::Machine { String::new() } else { format!("  [{}]", root.describe()) };
    match items.iter().find(|i| i.entry.active) {
        Some(i) => format!("Active: {} ({}){test}", i.entry.name, i.entry.manifest),
        None => format!("No OpenXR runtime is active.{test}"),
    }
}
