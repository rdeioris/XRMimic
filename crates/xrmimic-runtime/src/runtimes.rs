//! The OpenXR runtimes installed on this machine, and switching the system's
//! active one (HKLM\SOFTWARE\Khronos\OpenXR\1\ActiveRuntime). Shared by the
//! headset window's runtime list and `xrmimic-select`.

use std::path::{Path, PathBuf};

pub const KEY: &str = r"SOFTWARE\Khronos\OpenXR\1";

/// Tests: point every read and write at an HKCU key instead of HKLM's.
pub const TEST_ROOT_VAR: &str = "XRMIMIC_SELECT_REG_ROOT";
pub const TEST_ROOT_DEFAULT: &str = r"Software\XRMimicTest\OpenXR\1";

/// Where the previous `ActiveRuntime` is kept (HKCU), for "Restore previous".
pub const PREVIOUS_KEY: &str = r"Software\XRMimic";
pub const PREVIOUS_VALUE: &str = "PreviousActiveRuntime";

/// The SID of ALL APPLICATION PACKAGES: Chrome's sandboxed XR process
/// (an AppContainer) can read only what grants it access.
pub const ALL_APP_PACKAGES: &str = "*S-1-15-2-1";

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeEntry {
    pub name: String,
    pub manifest: String,
    pub active: bool,
}

impl RuntimeEntry {
    pub fn label(&self) -> String {
        format!("{}{}  ({})", if self.active { "\u{25CF} " } else { "" }, self.name, self.manifest)
    }
}

/// Where the runtime keys are: HKLM, or (tests) an HKCU key.
#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    Machine,
    /// A key under HKCU standing in for `HKLM\SOFTWARE\Khronos\OpenXR\1`.
    Test(String),
}

impl Root {
    /// From `XRMIMIC_SELECT_REG_ROOT`: unset or empty is HKLM; a key path
    /// (`HKCU\...` or a path under HKCU) is that key; any other value is
    /// `HKCU\Software\XRMimicTest\OpenXR\1`.
    pub fn from_env() -> Root {
        Root::parse(std::env::var(TEST_ROOT_VAR).ok().as_deref())
    }

    pub fn parse(v: Option<&str>) -> Root {
        let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) else { return Root::Machine };
        // Linux: a folder standing in for $XDG_CONFIG_HOME.
        if cfg!(not(windows)) {
            return Root::Test(v.to_string());
        }
        let upper = v.to_ascii_uppercase();
        for prefix in [r"HKCU\", r"HKEY_CURRENT_USER\"] {
            if upper.starts_with(prefix) {
                return Root::Test(v[prefix.len()..].trim_matches('\\').to_string());
            }
        }
        if v.contains('\\') {
            Root::Test(v.trim_matches('\\').to_string())
        } else {
            Root::Test(TEST_ROOT_DEFAULT.to_string())
        }
    }

    pub fn describe(&self) -> String {
        #[cfg(not(windows))]
        return match self {
            Root::Machine => "$XDG_CONFIG_HOME/openxr/1/active_runtime.json".into(),
            Root::Test(k) => format!("{k}/openxr/1/active_runtime.json (test)"),
        };
        #[cfg(windows)]
        match self {
            Root::Machine => format!(r"HKLM\{KEY}"),
            Root::Test(k) => format!(r"HKCU\{k} (test)"),
        }
    }
}

fn parse_manifest(json: &str) -> Option<serde_json::Value> {
    serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()
}

/// `runtime.name` from a manifest's JSON, if present.
pub fn manifest_name(json: &str) -> Option<String> {
    parse_manifest(json)?.get("runtime")?.get("name")?.as_str().map(String::from)
}

/// `runtime.library_path` from a manifest's JSON, if present.
pub fn manifest_library(json: &str) -> Option<String> {
    parse_manifest(json)?.get("runtime")?.get("library_path")?.as_str().map(String::from)
}

/// The runtime DLL a manifest names, resolved as the loader does: a relative
/// path is relative to the manifest's folder, a bare file name (returned as
/// it is) is looked up on the system's library path.
pub fn library_path(manifest: &Path, json: &str) -> Option<PathBuf> {
    let name = manifest_library(json)?;
    let bare = !name.contains(['/', '\\']);
    let lib = PathBuf::from(name);
    if bare || lib.is_absolute() {
        return Some(lib);
    }
    // Without the "." components: "E:\pkg\./x.dll" is E:\pkg\x.dll.
    let joined = manifest.parent().unwrap_or(Path::new(".")).join(lib);
    Some(joined.components().filter(|c| *c != std::path::Component::CurDir).collect())
}

/// Why a manifest cannot be made active, if it cannot: missing, unreadable,
/// or naming a runtime DLL that does not exist.
pub fn manifest_problem(manifest: &str) -> Option<String> {
    let path = Path::new(manifest);
    let json = match std::fs::read_to_string(path) {
        Ok(j) => j,
        Err(_) if !path.exists() => return Some("manifest not found".into()),
        Err(e) => return Some(format!("cannot read the manifest: {e}")),
    };
    if parse_manifest(&json).is_none() {
        return Some("the manifest is not valid JSON".into());
    }
    let Some(lib) = library_path(path, &json) else {
        return Some("the manifest has no runtime.library_path".into());
    };
    // A bare file name: only the loader can tell whether the system has it.
    let bare = lib.parent() == Some(Path::new(""));
    if !bare && !lib.is_file() {
        return Some(format!("its library_path points at {}, which does not exist", lib.display()));
    }
    None
}

/// Whether a manifest is XRMimic's (by its name, its DLL's or its file's).
pub fn is_xrmimic(manifest: &str, json: Option<&str>) -> bool {
    let has = |s: &str| s.to_ascii_lowercase().contains("xrmimic");
    json.and_then(manifest_name).is_some_and(|n| has(&n))
        || json.and_then(manifest_library).is_some_and(|l| has(l.rsplit(['/', '\\']).next().unwrap_or(&l)))
        || Path::new(manifest).file_name().is_some_and(|f| has(&f.to_string_lossy()))
}

/// `is_xrmimic`, reading the manifest.
pub fn is_ours(manifest: &str) -> bool {
    is_xrmimic(manifest, std::fs::read_to_string(manifest).ok().as_deref())
}

/// Keep what a switch to `manifest` replaced, for "Restore previous" ("" when
/// nothing was active). One XRMimic replacing another, or a deleted one
/// replaced, keeps the runtime from before the first. Whether `previous` was
/// saved.
pub fn remember(root: &Root, previous: Option<&str>, manifest: &str) -> Result<bool, String> {
    let previous = previous.unwrap_or_default();
    let nothing = previous.is_empty() && previous_runtime(root).is_none();
    let keep = is_ours(previous) && (is_ours(manifest) || !Path::new(previous).exists());
    if nothing || same_path(previous, manifest) || keep {
        return Ok(false);
    }
    save_previous(root, previous)?;
    Ok(!previous.is_empty())
}

/// Same path, as Windows compares them.
pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.trim().replace('/', "\\").to_ascii_lowercase();
    norm(a) == norm(b)
}

/// SteamVR's runtime folder from openvrpaths.vrpath (`"runtime": ["C:\\...\\SteamVR"]`).
pub fn steamvr_dir(vrpath_json: &str) -> Option<String> {
    let v = parse_manifest(vrpath_json)?;
    v.get("runtime")?.as_array()?.first()?.as_str().map(String::from)
}

/// Merge candidate manifest paths into a list without duplicates, active first.
pub fn build_list(candidates: &[String], active: Option<&str>, read: impl Fn(&str) -> Option<String>) -> Vec<RuntimeEntry> {
    let mut out: Vec<RuntimeEntry> = Vec::new();
    for c in active.into_iter().map(str::to_string).chain(candidates.iter().cloned()) {
        if c.is_empty() || out.iter().any(|e| same_path(&e.manifest, &c)) {
            continue;
        }
        let name = read(&c).and_then(|j| manifest_name(&j)).unwrap_or_else(|| {
            Path::new(&c).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(c.clone())
        });
        let is_active = active.is_some_and(|a| same_path(a, &c));
        out.push(RuntimeEntry { name, manifest: c, active: is_active });
    }
    out
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::xlog;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::*;
    use windows::Win32::System::Registry::*;
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

    /// An open registry key, closed on drop.
    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn open(base: HKEY, path: &str, access: REG_SAM_FLAGS) -> Result<Key, WIN32_ERROR> {
        let mut k = HKEY::default();
        let r = unsafe { RegOpenKeyExW(base, &HSTRING::from(path), Some(0), access, &mut k) };
        if r == ERROR_SUCCESS {
            Ok(Key(k))
        } else {
            Err(r)
        }
    }

    fn create(base: HKEY, path: &str, access: REG_SAM_FLAGS) -> Result<Key, WIN32_ERROR> {
        let mut k = HKEY::default();
        let r = unsafe {
            RegCreateKeyExW(base, &HSTRING::from(path), None, None, REG_OPTION_NON_VOLATILE, access, None, &mut k, None)
        };
        if r == ERROR_SUCCESS {
            Ok(Key(k))
        } else {
            Err(r)
        }
    }

    fn message(e: WIN32_ERROR) -> String {
        windows::core::Error::from(e.to_hresult()).message().trim().to_string()
    }

    /// The root keys to read, as (base, path, view): HKLM's 64-bit view first,
    /// then its 32-bit one.
    fn read_roots(root: &Root) -> Vec<(HKEY, String, REG_SAM_FLAGS)> {
        match root {
            Root::Machine => vec![
                (HKEY_LOCAL_MACHINE, KEY.to_string(), KEY_WOW64_64KEY),
                (HKEY_LOCAL_MACHINE, KEY.to_string(), KEY_WOW64_32KEY),
            ],
            Root::Test(k) => vec![(HKEY_CURRENT_USER, k.clone(), REG_SAM_FLAGS(0))],
        }
    }

    fn get_string(key: &Key, name: &str) -> Option<String> {
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        let r = unsafe {
            RegGetValueW(
                key.0,
                None,
                &HSTRING::from(name),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut size),
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..n])).filter(|s| !s.is_empty())
    }

    fn set_string(key: &Key, name: &str, value: &str) -> Result<(), WIN32_ERROR> {
        let w: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) };
        let r = unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_SZ, Some(bytes)) };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(r)
        }
    }

    /// The system's active runtime (`ActiveRuntime`, 64-bit view).
    pub fn active_runtime() -> Option<String> {
        active_runtime_in(&Root::from_env())
    }

    pub fn active_runtime_in(root: &Root) -> Option<String> {
        let (base, path, view) = read_roots(root).into_iter().next()?;
        let k = open(base, &path, KEY_READ | view).ok()?;
        get_string(&k, "ActiveRuntime")
    }

    /// The enabled manifests under `AvailableRuntimes` (value 0), both views.
    pub fn available_runtimes(root: &Root) -> Vec<String> {
        available_in(root, read_roots(root))
    }

    /// Those listed only in HKLM's 32-bit view: runtimes for 32-bit apps,
    /// not candidates for the 64-bit `ActiveRuntime`.
    pub fn available_runtimes_32_only(root: &Root) -> Vec<String> {
        let roots = read_roots(root);
        let (wide, narrow): (Vec<_>, Vec<_>) = roots.into_iter().partition(|r| r.2 != KEY_WOW64_32KEY);
        let wide = available_in(root, wide);
        available_in(root, narrow).into_iter().filter(|m| !wide.iter().any(|w| same_path(w, m))).collect()
    }

    fn available_in(_root: &Root, roots: Vec<(HKEY, String, REG_SAM_FLAGS)>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (base, path, view) in roots {
            let Ok(sub) = open(base, &format!(r"{path}\AvailableRuntimes"), KEY_READ | view) else { continue };
            for i in 0.. {
                let mut name = vec![0u16; 1024];
                let mut len = name.len() as u32;
                let mut data = 0u32;
                let mut dlen = 4u32;
                let r = unsafe {
                    RegEnumValueW(
                        sub.0,
                        i,
                        Some(PWSTR(name.as_mut_ptr())),
                        &mut len,
                        None,
                        None,
                        Some(&mut data as *mut u32 as *mut u8),
                        Some(&mut dlen),
                    )
                };
                if r == ERROR_NO_MORE_ITEMS || i > 4096 {
                    break;
                }
                // A value of 0 means enabled; skip anything that is not a DWORD.
                if r != ERROR_SUCCESS || dlen != 4 {
                    continue;
                }
                let m = String::from_utf16_lossy(&name[..len as usize]);
                if data == 0 && !out.iter().any(|e| same_path(e, &m)) {
                    out.push(m);
                }
            }
        }
        out
    }

    /// The manifests the headset window lists besides the registry's:
    /// SteamVR, the launcher's extras, and `XRMIMIC_HOME`'s.
    fn local_candidates() -> Vec<String> {
        let mut candidates = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let vrpath = Path::new(&local).join("openvr").join("openvrpaths.vrpath");
            if let Some(dir) = std::fs::read_to_string(vrpath).ok().and_then(|j| steamvr_dir(&j)) {
                let m = Path::new(&dir).join("steamxr_win64.json");
                if m.exists() {
                    candidates.push(m.display().to_string());
                }
            }
        }
        // Runtimes the launcher found outside Chrome's sandbox (which cannot
        // read the user's AppData), separated by ';'.
        if let Ok(extra) = std::env::var("XRMIMIC_EXTRA_RUNTIMES") {
            candidates.extend(extra.split(';').filter(|s| !s.is_empty()).map(String::from));
        }
        if let Some(home) = std::env::var_os("XRMIMIC_HOME") {
            let m = Path::new(&home).join("xrmimic.json");
            if m.exists() {
                candidates.push(m.display().to_string());
            }
        }
        candidates
    }

    /// Every runtime manifest we can find, the system's active one marked.
    pub fn list() -> Vec<RuntimeEntry> {
        list_with(&[])
    }

    /// `list`, plus `extra` manifests (listed even when not registered).
    pub fn list_with(extra: &[String]) -> Vec<RuntimeEntry> {
        let root = Root::from_env();
        let mut candidates = available_runtimes(&root);
        candidates.extend(local_candidates());
        candidates.extend(extra.iter().cloned());
        let active = active_runtime_in(&root);
        build_list(&candidates, active.as_deref(), |p| std::fs::read_to_string(p).ok())
    }

    /// Why a registry write failed.
    #[derive(Debug, PartialEq)]
    pub enum WriteError {
        /// Not allowed: needs an elevated process.
        Denied,
        Other(String),
    }

    fn fail(what: &str, e: WIN32_ERROR) -> WriteError {
        if e == ERROR_ACCESS_DENIED {
            WriteError::Denied
        } else {
            WriteError::Other(format!("{what}: {}", message(e)))
        }
    }

    /// `root` and its `AvailableRuntimes` (64-bit view), both open for writing
    /// before anything changes.
    fn writable(root: &Root) -> Result<(Key, Key), WriteError> {
        let (base, path, view) = match root {
            Root::Machine => (HKEY_LOCAL_MACHINE, KEY.to_string(), KEY_WOW64_64KEY),
            Root::Test(k) => (HKEY_CURRENT_USER, k.clone(), REG_SAM_FLAGS(0)),
        };
        let k = create(base, &path, KEY_READ | KEY_SET_VALUE | view).map_err(|e| fail("cannot open the key", e))?;
        let avail = create(base, &format!(r"{path}\AvailableRuntimes"), KEY_READ | KEY_SET_VALUE | view)
            .map_err(|e| fail("cannot open AvailableRuntimes", e))?;
        Ok((k, avail))
    }

    /// Undo `write_active(manifest)`: `ActiveRuntime` when it names it, and
    /// its value in `AvailableRuntimes`. Whether there was any. HKLM needs an
    /// elevated process.
    pub fn remove(root: &Root, manifest: &str) -> Result<bool, WriteError> {
        let (k, avail) = writable(root)?;
        let delete = |key: &Key, name: &str| match unsafe { RegDeleteValueW(key.0, &HSTRING::from(name)) } {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            e => Err(fail(&format!("cannot delete {name}"), e)),
        };
        let active = get_string(&k, "ActiveRuntime").is_some_and(|a| same_path(&a, manifest)) && delete(&k, "ActiveRuntime")?;
        Ok(delete(&avail, manifest)? || active)
    }

    /// Make `manifest` the active runtime in `root` (64-bit view), and list it
    /// in `AvailableRuntimes` (enabled) if it is not there yet. HKLM needs an
    /// elevated process.
    pub fn write_active(root: &Root, manifest: &str) -> Result<(), WriteError> {
        let (k, avail) = writable(root)?;
        set_string(&k, "ActiveRuntime", manifest).map_err(|e| fail("cannot write ActiveRuntime", e))?;
        let listed = available_runtimes(root).iter().any(|m| same_path(m, manifest));
        if !listed {
            let zero = 0u32.to_le_bytes();
            let r = unsafe { RegSetValueExW(avail.0, &HSTRING::from(manifest), None, REG_DWORD, Some(&zero)) };
            if r != ERROR_SUCCESS {
                return Err(fail("cannot add it to AvailableRuntimes", r));
            }
        }
        Ok(())
    }

    fn previous_key(root: &Root) -> String {
        match root {
            Root::Machine => PREVIOUS_KEY.to_string(),
            Root::Test(k) => k.clone(),
        }
    }

    /// The `ActiveRuntime` before the last switch (this user's HKCU).
    pub fn previous_runtime(root: &Root) -> Option<String> {
        let k = open(HKEY_CURRENT_USER, &previous_key(root), KEY_READ).ok()?;
        get_string(&k, PREVIOUS_VALUE)
    }

    pub fn save_previous(root: &Root, manifest: &str) -> Result<(), String> {
        let key = previous_key(root);
        let k = create(HKEY_CURRENT_USER, &key, KEY_READ | KEY_SET_VALUE)
            .map_err(|e| format!(r"cannot open HKCU\{key}: {}", message(e)))?;
        set_string(&k, PREVIOUS_VALUE, manifest).map_err(|e| format!("cannot save the previous runtime: {}", message(e)))
    }

    pub const REQUEST: &str = "switch-request.txt";
    pub const RESULT: &str = "switch-result.txt";

    /// Make `manifest` the system's active runtime. Inside Chrome's sandbox
    /// the request goes to the launcher's helper (`XRMIMIC_SWITCH_DIR`), which
    /// runs outside it; otherwise it is done here. Blocks until it finishes.
    pub fn set_active(manifest: &str) -> Result<(), String> {
        let Some(dir) = std::env::var_os("XRMIMIC_SWITCH_DIR").map(std::path::PathBuf::from) else {
            return set_active_elevated(manifest);
        };
        let _ = std::fs::remove_file(dir.join(RESULT));
        let tmp = dir.join("switch-request.tmp");
        std::fs::write(&tmp, manifest).map_err(|e| format!("cannot write request: {e}"))?;
        std::fs::rename(&tmp, dir.join(REQUEST)).map_err(|e| format!("cannot post request: {e}"))?;
        let start = std::time::Instant::now();
        while start.elapsed().as_secs() < 600 {
            if let Ok(r) = std::fs::read_to_string(dir.join(RESULT)) {
                let _ = std::fs::remove_file(dir.join(RESULT));
                return if r.trim() == "ok" { Ok(()) } else { Err(r.trim().to_string()) };
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let _ = std::fs::remove_file(dir.join(REQUEST));
        Err("the launcher's helper did not answer (is xrmimic-launch watch running?)".into())
    }

    /// `xrmimic-select.exe` beside this runtime's DLL, beside this process's
    /// exe or in `XRMIMIC_HOME`.
    fn selector() -> Option<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let files = [crate::log::module_path().map(PathBuf::from), std::env::current_exe().ok()];
        dirs.extend(files.into_iter().flatten().filter_map(|p| p.parent().map(Path::to_path_buf)));
        if let Some(h) = std::env::var_os("XRMIMIC_HOME") {
            dirs.push(PathBuf::from(h));
        }
        dirs.into_iter().map(|d| d.join("xrmimic-select.exe")).find(|p| p.is_file())
    }

    /// Switch, Windows asking the user (UAC) every time: through
    /// `xrmimic-select --set` when it is at hand (which also keeps the
    /// previous runtime and lets Chrome's sandbox read XRMimic), else an
    /// elevated `reg add`.
    pub fn set_active_elevated(manifest: &str) -> Result<(), String> {
        let previous = active_runtime();
        if let Some(exe) = selector() {
            let out = std::process::Command::new(&exe)
                .arg("--set")
                .arg(manifest)
                .output()
                .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
            if !out.status.success() {
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(if msg.is_empty() { format!("xrmimic-select exited with {}", out.status) } else { msg });
            }
        } else {
            if let Some(p) = manifest_problem(manifest) {
                return Err(format!("{manifest}: {p}; not made active"));
            }
            let params = format!(r#"add "HKLM\{KEY}" /v ActiveRuntime /t REG_SZ /d "{manifest}" /f /reg:64"#);
            match run_elevated(&HSTRING::from("reg.exe"), &params, true)? {
                0 => {}
                code => return Err(format!("reg.exe exited with {code}")),
            }
            if let Err(e) = remember(&Root::from_env(), previous.as_deref(), manifest) {
                xlog!("{e}");
            }
        }
        xlog!("ActiveRuntime changed: {previous:?} -> {manifest}");
        Ok(())
    }

    /// Run `file` elevated ("runas": Windows asks the user) and wait for it.
    /// Ok(its exit code); Err when it did not start (e.g. the user said no).
    pub fn run_elevated(file: &HSTRING, params: &str, hide: bool) -> Result<u32, String> {
        let verb = HSTRING::from("runas");
        let params_w = HSTRING::from(params);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params_w.as_ptr()),
            nShow: if hide { SW_HIDE.0 } else { SW_SHOWNORMAL.0 },
            ..Default::default()
        };
        unsafe {
            if let Err(e) = ShellExecuteExW(&mut info) {
                return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
                    "cancelled: Windows did not get administrator approval".into()
                } else {
                    format!("not switched: {}", e.message())
                });
            }
            let mut code = 1u32;
            if !info.hProcess.is_invalid() {
                WaitForSingleObject(info.hProcess, INFINITE);
                let _ = GetExitCodeProcess(info.hProcess, &mut code);
                let _ = CloseHandle(info.hProcess);
            }
            Ok(code)
        }
    }
}

#[cfg(windows)]
pub use win::{
    active_runtime, active_runtime_in, available_runtimes, available_runtimes_32_only, list, list_with, previous_runtime, remove, run_elevated,
    save_previous, set_active, set_active_elevated, write_active, WriteError, REQUEST, RESULT,
};

/// Linux: the OpenXR loader's files. The active runtime is
/// `$XDG_CONFIG_HOME/openxr/1/active_runtime.json` (a link to a manifest),
/// else the one under `$XDG_CONFIG_DIRS` or `/etc`; runtimes are the
/// manifests in the `openxr/1` folders of the data and config dirs. A test
/// root is a folder standing in for `$XDG_CONFIG_HOME`.
#[cfg(not(windows))]
mod unix {
    use super::*;

    fn home() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
    }

    fn env_dir(var: &str, default: &str) -> PathBuf {
        std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(default))
    }

    fn env_dirs(var: &str, default: &str) -> Vec<PathBuf> {
        let v = std::env::var(var).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string());
        v.split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect()
    }

    /// The writable config home: the user's, or the test folder.
    fn config(root: &Root) -> PathBuf {
        match root {
            Root::Machine => env_dir("XDG_CONFIG_HOME", ".config"),
            Root::Test(k) => {
                let p = PathBuf::from(k.replace('\\', "/"));
                if p.is_absolute() {
                    p
                } else {
                    std::env::temp_dir().join(p)
                }
            }
        }
    }

    fn active_file(root: &Root) -> PathBuf {
        config(root).join("openxr/1/active_runtime.json")
    }

    /// Where the loader looks for the active runtime, in its order.
    fn active_files(root: &Root) -> Vec<PathBuf> {
        let mut out = vec![active_file(root)];
        if *root == Root::Machine {
            out.extend(env_dirs("XDG_CONFIG_DIRS", "/etc/xdg").into_iter().map(|d| d.join("openxr/1/active_runtime.json")));
            out.push(PathBuf::from("/etc/openxr/1/active_runtime.json"));
        }
        out
    }

    /// A link is shown as what it points to, even when that is gone.
    fn resolved(p: &Path) -> String {
        let gone = || std::fs::read_link(p).map(|t| p.parent().unwrap_or(p).join(t));
        std::fs::canonicalize(p).or_else(|_| gone()).unwrap_or_else(|_| p.to_path_buf()).display().to_string()
    }

    pub fn active_runtime() -> Option<String> {
        active_runtime_in(&Root::from_env())
    }

    /// The loader skips a link to a manifest that is gone. The user's to a
    /// deleted XRMimic still counts here: a switch must not take it for "none
    /// was active" and forget the runtime before it, and `remove` drops it.
    /// `list_with` shows what the loader uses instead.
    pub fn active_runtime_in(root: &Root) -> Option<String> {
        let own = active_file(root);
        let counts = |f: &PathBuf| f.exists() || (*f == own && is_ours(&resolved(f)));
        active_files(root).into_iter().find(counts).map(|f| resolved(&f))
    }

    pub fn available_runtimes(root: &Root) -> Vec<String> {
        let mut dirs = vec![config(root).join("openxr/1")];
        if *root == Root::Machine {
            dirs.push(env_dir("XDG_DATA_HOME", ".local/share").join("openxr/1"));
            dirs.extend(env_dirs("XDG_DATA_DIRS", "/usr/local/share:/usr/share").into_iter().map(|d| d.join("openxr/1")));
            dirs.extend(env_dirs("XDG_CONFIG_DIRS", "/etc/xdg").into_iter().map(|d| d.join("openxr/1")));
            dirs.push(PathBuf::from("/etc/openxr/1"));
        }
        let mut out: Vec<String> = Vec::new();
        for d in dirs {
            let Ok(list) = std::fs::read_dir(&d) else { continue };
            let mut found: Vec<PathBuf> = list.flatten().map(|e| e.path()).collect();
            found.sort();
            for p in found {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if !name.ends_with(".json") || name.starts_with("active_runtime") {
                    continue;
                }
                let m = resolved(&p);
                if !out.iter().any(|o| same_path(o, &m)) {
                    out.push(m);
                }
            }
        }
        if *root == Root::Machine {
            for steam in [".steam/steam", ".local/share/Steam"] {
                let m = home().join(steam).join("steamapps/common/SteamVR/steamxr_linux64.json");
                if m.exists() && !out.iter().any(|o| same_path(o, &resolved(&m))) {
                    out.push(resolved(&m));
                }
            }
        }
        out
    }

    /// No 32-bit runtimes here.
    pub fn available_runtimes_32_only(_root: &Root) -> Vec<String> {
        Vec::new()
    }

    pub fn list() -> Vec<RuntimeEntry> {
        list_with(&[])
    }

    pub fn list_with(extra: &[String]) -> Vec<RuntimeEntry> {
        let root = Root::from_env();
        let mut candidates = available_runtimes(&root);
        candidates.extend(extra.iter().cloned());
        let active = active_files(&root).iter().find(|f| f.exists()).map(|f| resolved(f));
        candidates.extend(active.iter().cloned());
        build_list(&candidates, active.as_deref(), |p| std::fs::read_to_string(p).ok())
    }

    #[derive(Debug, PartialEq)]
    pub enum WriteError {
        Denied,
        Other(String),
    }

    fn fail(what: &str, f: &Path, e: std::io::Error) -> WriteError {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            WriteError::Denied
        } else {
            WriteError::Other(format!("{what} {}: {e}", f.display()))
        }
    }

    /// Point the link `f` at `target`, replacing what is there at once.
    fn link(target: &Path, f: &Path) -> Result<(), WriteError> {
        let tmp = f.with_extension("json.xrmimic-new");
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(target, &tmp).map_err(|e| fail("cannot link", f, e))?;
        std::fs::rename(&tmp, f).map_err(|e| fail("cannot replace", f, e))
    }

    /// The loader takes an `active_runtime.json` that is a file, not a link:
    /// make it a link to a copy of itself, so a switch does not lose it. The
    /// copy stays in the folder: its library_path may be relative to it.
    pub fn keep_active_file(root: &Root) -> Result<(), WriteError> {
        let f = active_file(root);
        if !f.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Ok(());
        }
        let mut names = (1..).map(|n| f.with_file_name(format!("kept_runtime_{n}.json")));
        let copy = names.find(|p| p.symlink_metadata().is_err()).unwrap();
        std::fs::copy(&f, &copy).map_err(|e| fail("cannot keep a copy of", &f, e))?;
        link(&copy, &f)
    }

    /// Link `active_runtime.json` in the config home to `manifest` (to the
    /// file itself when that is a link, so never to `active_runtime.json`).
    pub fn write_active(root: &Root, manifest: &str) -> Result<(), WriteError> {
        let f = active_file(root);
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(|e| fail("cannot make the folder of", &f, e))?;
        }
        keep_active_file(root)?;
        let target = std::fs::canonicalize(manifest).map_err(|e| fail("cannot link to", Path::new(manifest), e))?;
        link(&target, &f)
    }

    /// Undo `write_active(manifest)`: drop the link when it names it. Whether
    /// it did.
    pub fn remove(root: &Root, manifest: &str) -> Result<bool, WriteError> {
        let f = active_file(root);
        let linked = f.is_symlink() && same_path(&resolved(&f), manifest);
        if linked {
            std::fs::remove_file(&f).map_err(|e| fail("cannot remove", &f, e))?;
        }
        Ok(linked)
    }

    fn previous_file(root: &Root) -> PathBuf {
        config(root).join("xrmimic/previous_runtime")
    }

    pub fn previous_runtime(root: &Root) -> Option<String> {
        std::fs::read_to_string(previous_file(root)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn save_previous(root: &Root, manifest: &str) -> Result<(), String> {
        let f = previous_file(root);
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&f, manifest).map_err(|e| format!("cannot save the previous runtime: {e}"))
    }

    /// No elevation here: the user's own config.
    pub fn set_active(manifest: &str) -> Result<(), String> {
        set_active_elevated(manifest)
    }

    pub fn set_active_elevated(manifest: &str) -> Result<(), String> {
        let root = Root::from_env();
        keep_active_file(&root).map_err(|e| format!("{e:?}"))?;
        let previous = active_runtime_in(&root);
        write_active(&root, manifest).map_err(|e| format!("{e:?}"))?;
        remember(&root, previous.as_deref(), manifest).map(|_| ())
    }
}

#[cfg(not(windows))]
pub use unix::{
    active_runtime, active_runtime_in, available_runtimes, available_runtimes_32_only, keep_active_file, list, list_with, previous_runtime, remove,
    save_previous, set_active, set_active_elevated, write_active, WriteError,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_runtime_name() {
        let j = r#"{ "file_format_version": "1.0.0", "runtime": { "name": "Oculus", "library_path": "x.dll" } }"#;
        assert_eq!(manifest_name(j).as_deref(), Some("Oculus"));
        assert_eq!(manifest_name(r#"{"runtime":{"library_path":"x.dll"}}"#), None);
        assert_eq!(manifest_name("not json"), None);
        assert_eq!(manifest_name("\u{feff}{\"runtime\":{\"name\":\"BOM\"}}").as_deref(), Some("BOM"));
    }

    #[test]
    #[cfg(windows)] // Windows paths
    fn reads_the_library_path() {
        let j = r#"{ "runtime": { "name": "SteamVR", "library_path": "C:\\Steam\\bin\\vrclient_x64.dll" } }"#;
        assert_eq!(manifest_library(j).as_deref(), Some(r"C:\Steam\bin\vrclient_x64.dll"));
        assert_eq!(library_path(Path::new(r"E:\x\m.json"), j), Some(PathBuf::from(r"C:\Steam\bin\vrclient_x64.dll")));
        let rel = r#"{ "runtime": { "name": "XRMimic", "library_path": "./xrmimic_runtime.dll" } }"#;
        assert_eq!(
            library_path(Path::new(r"E:\pkg\xrmimic.json"), rel),
            Some(Path::new(r"E:\pkg").join("./xrmimic_runtime.dll"))
        );
        assert_eq!(manifest_library(r#"{"runtime":{"name":"x"}}"#), None);
    }

    #[test]
    fn spots_problems_with_a_manifest() {
        let dir = std::env::temp_dir().join(format!("xrmimic-manifest-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = dir.join("xrmimic.json");
        let ms = m.display().to_string();
        assert_eq!(manifest_problem(&dir.join("none.json").display().to_string()).as_deref(), Some("manifest not found"));
        std::fs::write(&m, "{ nope").unwrap();
        assert!(manifest_problem(&ms).unwrap().contains("not valid JSON"));
        std::fs::write(&m, r#"{"runtime":{"name":"XRMimic"}}"#).unwrap();
        assert!(manifest_problem(&ms).unwrap().contains("no runtime.library_path"));
        std::fs::write(&m, r#"{"runtime":{"name":"XRMimic","library_path":"./xrmimic_runtime.dll"}}"#).unwrap();
        assert!(manifest_problem(&ms).unwrap().contains("does not exist"));
        std::fs::write(dir.join("xrmimic_runtime.dll"), b"MZ").unwrap();
        assert_eq!(manifest_problem(&ms), None);
        assert!(is_xrmimic(&ms, std::fs::read_to_string(&m).ok().as_deref()));
        let steam = r#"{"runtime":{"name":"SteamVR","library_path":"vrclient_x64.dll"}}"#;
        assert!(!is_xrmimic(r"C:\Steam\steamxr_win64.json", Some(steam)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn test_root_from_the_variable() {
        assert_eq!(Root::parse(None), Root::Machine);
        assert_eq!(Root::parse(Some("")), Root::Machine);
        assert_eq!(Root::parse(Some("1")), Root::Test(TEST_ROOT_DEFAULT.into()));
        assert_eq!(Root::parse(Some(r"HKCU\Software\X\1")), Root::Test(r"Software\X\1".into()));
        assert_eq!(Root::parse(Some(r"HKEY_CURRENT_USER\Software\Y")), Root::Test(r"Software\Y".into()));
        assert_eq!(Root::parse(Some(r"Software\Z\")), Root::Test(r"Software\Z".into()));
    }

    /// Linux: switching links active_runtime.json in a test config home.
    #[test]
    #[cfg(not(windows))]
    fn links_the_active_runtime() {
        let dir = std::env::temp_dir().join(format!("xrmimic-runtimes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = Root::Test(dir.display().to_string());
        let rt = dir.join("openxr/1");
        std::fs::create_dir_all(&rt).unwrap();
        let (a, b) = (rt.join("a.json"), rt.join("b.json"));
        std::fs::write(&a, "{}").unwrap();
        std::fs::write(&b, "{}").unwrap();
        assert_eq!(available_runtimes(&root).len(), 2);
        assert_eq!(active_runtime_in(&root), None);
        write_active(&root, &a.display().to_string()).unwrap();
        assert!(active_runtime_in(&root).is_some_and(|m| m.ends_with("a.json")));
        write_active(&root, &b.display().to_string()).unwrap();
        assert!(active_runtime_in(&root).is_some_and(|m| m.ends_with("b.json")));
        assert_eq!(available_runtimes(&root).len(), 2);
        save_previous(&root, "x").unwrap();
        assert_eq!(previous_runtime(&root).as_deref(), Some("x"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bare file name is looked up on the system's library path: it cannot
    /// be checked here, so it is no problem.
    #[test]
    fn a_bare_library_name_is_the_loaders_to_find() {
        let dir = std::env::temp_dir().join(format!("xrmimic-bare-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = dir.join("bare.json");
        std::fs::write(&m, r#"{"runtime":{"name":"X","library_path":"libopenxr_x.so"}}"#).unwrap();
        assert_eq!(manifest_problem(&m.display().to_string()), None);
        std::fs::write(&m, r#"{"runtime":{"name":"X","library_path":"./libopenxr_x.so"}}"#).unwrap();
        assert!(manifest_problem(&m.display().to_string()).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_steamvr_folder() {
        let j = r#"{ "config": ["C:\\Steam\\config"], "runtime": [ "C:\\Program Files (x86)\\Steam\\steamapps\\common\\SteamVR" ], "version": 1 }"#;
        assert_eq!(steamvr_dir(j).as_deref(), Some(r"C:\Program Files (x86)\Steam\steamapps\common\SteamVR"));
    }

    #[test]
    fn list_dedupes_and_marks_active_first() {
        let c = vec![r"C:\a\meta.json".to_string(), r"E:\xrmimic\xrmimic.json".to_string(), r"c:/A/META.json".to_string()];
        let l = build_list(&c, Some(r"E:\xrmimic\xrmimic.json"), |p| {
            Some(format!(r#"{{"runtime":{{"name":"{}"}}}}"#, if p.contains("meta") || p.contains("META") { "Meta" } else { "XRMimic" }))
        });
        assert_eq!(l.len(), 2);
        assert!(l[0].active && l[0].name == "XRMimic");
        assert!(!l[1].active && l[1].name == "Meta");
        assert!(l[0].label().starts_with('\u{25CF}'));
    }

    #[test]
    #[cfg(windows)] // Windows paths
    fn list_names_unreadable_manifests_by_file() {
        let c = vec![r"D:\gone\oculus_openxr_64.json".to_string()];
        let l = build_list(&c, None, |_| None);
        assert_eq!(l[0].name, "oculus_openxr_64");
        assert!(!l[0].active);
    }
}
