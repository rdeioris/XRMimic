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

/// `xrmimic.json` beside this exe, or the checkout's it was built in
/// (`xrmimic-linux.json` on Linux): listed, registered or not.
pub fn own_manifest() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let checkout = if cfg!(windows) { "xrmimic.json" } else { "xrmimic-linux.json" };
    let built = || dir.ends_with(Path::new("target").join("release")).then(|| dir.join("..").join("..").join(checkout));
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
/// Linux: links resolved, as `runtimes` shows the active runtime.
pub fn absolute(manifest: &str) -> String {
    let p = Path::new(manifest.trim().trim_matches('"'));
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    #[cfg(not(windows))]
    let abs = std::fs::canonicalize(&abs).unwrap_or(abs);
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
    // (A bare file name, on the system's path, has the empty folder.)
    if let Some(lib_dir) = lib.and_then(|l| l.parent().map(Path::to_path_buf)).filter(|d| !d.as_os_str().is_empty()) {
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
    icacls(dir, "/grant", &format!("{}:(OI)(CI)(RX)", runtimes::ALL_APP_PACKAGES))
}

#[cfg(windows)]
fn icacls(dir: &Path, action: &str, who: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("icacls");
    cmd.arg(dir).arg(action).arg(who).arg("/Q");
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
    // The manifest may be active_runtime.json itself: a link from here on, so followed again.
    #[cfg(not(windows))]
    let manifest = {
        runtimes::keep_active_file(&root).map_err(|e| (code::REGISTRY, format!("{e:?}")))?;
        absolute(&manifest)
    };
    let previous = runtimes::active_runtime_in(&root);
    let mut log = Vec::new();
    let result = match apply(&root, &manifest, &mut log) {
        Err((code::REGISTRY, _)) if root == Root::Machine && !elevated() => {
            run_self_elevated(&format!(r#"--set "{manifest}""#)).map(|l| log.extend(l))
        }
        r => r,
    };
    let now = runtimes::active_runtime_in(&root);
    let changed = now.as_deref().is_some_and(|n| runtimes::same_path(n, &manifest));
    // Keep what it replaced, even when a later step (the grant) failed.
    if changed {
        match runtimes::remember(&root, previous.as_deref(), &manifest) {
            Ok(true) => log.push(format!("previous runtime saved: {}", previous.unwrap_or_default())),
            Ok(false) => {}
            Err(e) => log.push(format!("warning: {e}")),
        }
    }
    result?;
    if !changed {
        return Err((code::REGISTRY, format!("ActiveRuntime is still {now:?}")));
    }
    Ok(Outcome { log })
}

/// XRMimic's manifests on the system: the active runtime, the listed ones.
fn registered(root: &Root) -> Vec<String> {
    let mut all = runtimes::available_runtimes(root);
    all.extend(runtimes::active_runtime_in(root).filter(|a| !all.iter().any(|m| runtimes::same_path(m, a))));
    all.retain(|m| runtimes::is_ours(m));
    all
}

/// Make `back` active, then take each XRMimic in `root` off it and out of
/// Chrome's sandbox's reach.
fn withdraw(root: &Root, back: Option<&str>, log: &mut Vec<String>) -> Result<(), (i32, String)> {
    if let Some(b) = back {
        apply(root, b, log)?;
    }
    for manifest in registered(root) {
        match runtimes::remove(root, &manifest) {
            Ok(true) => log.push(format!("removed from {}: {manifest}", root.describe())),
            Ok(false) => {} // Linux: only listed
            Err(WriteError::Denied) => return Err((code::REGISTRY, format!("not allowed to write {}", root.describe()))),
            Err(WriteError::Other(e)) => return Err((code::REGISTRY, e)),
        }
        #[cfg(windows)]
        for dir in grant_dirs(&manifest).into_iter().filter(|d| d.is_dir()) {
            icacls(&dir, "/remove:g", runtimes::ALL_APP_PACKAGES).map_err(|e| (code::GRANT, e))?;
            log.push(format!("took ALL APPLICATION PACKAGES' access to {} back", dir.display()));
        }
    }
    Ok(())
}

/// Undo what `set` left for XRMimic: its `AvailableRuntimes` values, the
/// grants, its place as the runtime to restore, and `ActiveRuntime` when it is
/// XRMimic's. That goes back to the runtime saved, or to none without one.
pub fn unset() -> Result<Outcome, (i32, String)> {
    let root = Root::from_env();
    let mut log = Vec::new();
    let active = || runtimes::active_runtime_in(&root).filter(|a| runtimes::is_ours(a));
    // A file with XRMimic's manifest becomes a link to a copy: `withdraw` drops links only.
    #[cfg(not(windows))]
    if active().is_some() {
        runtimes::keep_active_file(&root).map_err(|e| (code::REGISTRY, format!("{e:?}")))?;
    }
    let (ours, other) = match runtimes::previous_runtime(&root) {
        Some(p) if runtimes::is_ours(&p) => (true, None),
        p => (false, p.filter(|_| active().is_some())),
    };
    let problem = other.as_deref().and_then(runtimes::manifest_problem);
    if let Some(p) = &problem {
        log.push(format!("warning: no runtime is active now, the one before cannot be used: {p}"));
    }
    let back = other.as_deref().filter(|_| problem.is_none());
    match withdraw(&root, back, &mut log) {
        Err((code::REGISTRY, _)) if root == Root::Machine && !elevated() => {
            let back = back.map(|b| format!(r#" --back "{b}""#)).unwrap_or_default();
            log.extend(run_self_elevated(&format!("--unset{back}"))?);
        }
        r => r?,
    }
    if ours {
        runtimes::save_previous(&root, "").unwrap_or_else(|e| log.push(format!("warning: {e}")));
    }
    // Linux: set for the whole system (/etc), which `set` never writes.
    if let Some(a) = active() {
        return Err((code::REGISTRY, format!("XRMimic is still the active runtime: {a}")));
    }
    Ok(Outcome { log })
}

/// What Restore goes back to: the runtime saved, or "" (none) when XRMimic
/// is active and none was before it.
pub fn previous() -> Option<String> {
    let root = Root::from_env();
    let none = || runtimes::active_runtime_in(&root).filter(|a| runtimes::is_ours(a)).map(|_| String::new());
    runtimes::previous_runtime(&root).or_else(none)
}

/// Make `previous()` active again.
pub fn restore(previous: &str) -> Result<Outcome, (i32, String)> {
    if previous.is_empty() {
        unset()
    } else {
        set(previous)
    }
}

/// Run `<this exe> <args> --elevated --log <file>` elevated and return the
/// lines it logged.
#[cfg(windows)]
fn run_self_elevated(args: &str) -> Result<Vec<String>, (i32, String)> {
    let exe = std::env::current_exe().map_err(|e| (code::NOT_ELEVATED, e.to_string()))?;
    let log_file = std::env::temp_dir().join(format!("xrmimic-select-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log_file);
    let params = format!(r#"{args} --elevated --log "{}""#, log_file.display());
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
fn run_self_elevated(_: &str) -> Result<Vec<String>, (i32, String)> {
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

/// The elevated half of `--set`.
pub fn run_elevated_set(manifest: &str, log_file: Option<&Path>) -> i32 {
    run_elevated_half(log_file, |root, log| apply(root, manifest, log))
}

/// The elevated half of `--unset`; `back` is the runtime to make active.
pub fn run_elevated_unset(back: Option<&str>, log_file: Option<&Path>) -> i32 {
    run_elevated_half(log_file, |root, log| withdraw(root, back, log))
}

/// Do `work`, write its log for the caller, return the exit code.
fn run_elevated_half(log_file: Option<&Path>, work: impl FnOnce(&Root, &mut Vec<String>) -> Result<(), (i32, String)>) -> i32 {
    let mut log = Vec::new();
    let code = match work(&Root::from_env(), &mut log) {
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
