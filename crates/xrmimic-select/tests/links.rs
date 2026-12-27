//! `--set`, `--restore` and `--unset` against a test config home
//! (`XRMIMIC_SELECT_REG_ROOT` is a folder here): Linux's active_runtime.json.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Command, Output};

const EXE: &str = env!("CARGO_BIN_EXE_xrmimic-select");

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("xrmimic-select-links-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("openxr/1")).unwrap();
        Home(dir)
    }

    /// A manifest for a library that exists, by its absolute path.
    fn manifest(&self, file: &str, name: &str) -> String {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lib = self.0.join("lib.so");
        std::fs::write(&lib, "x").unwrap();
        std::fs::write(&path, format!(r#"{{"runtime":{{"name":"{name}","library_path":"{}"}}}}"#, lib.display())).unwrap();
        path.display().to_string()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(EXE).args(args).env("XRMIMIC_SELECT_REG_ROOT", &self.0).output().unwrap()
    }

    fn ok(&self, args: &[&str]) {
        let o = self.run(args);
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    /// The name of the runtime the loader would find.
    fn active(&self) -> Option<String> {
        let j = std::fs::read_to_string(self.0.join("openxr/1/active_runtime.json")).ok()?;
        xrmimic_runtime::runtimes::manifest_name(&j)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An active_runtime.json that is a file, not a link: kept, and restored.
#[test]
fn a_regular_active_file_comes_back() {
    let h = Home::new("file");
    h.manifest("openxr/1/active_runtime.json", "Monado");
    let mimic = h.manifest("mimic/xrmimic.json", "XRMimic");
    h.ok(&["--set", &mimic]);
    assert_eq!(h.active().as_deref(), Some("XRMimic"));
    h.ok(&["--restore"]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
}

/// Two builds of XRMimic in a row: Restore goes to what was before the first.
#[test]
fn restore_skips_xrmimic_builds() {
    let h = Home::new("builds");
    let monado = h.manifest("monado/monado.json", "Monado");
    h.ok(&["--set", &monado]);
    for build in ["a", "b"] {
        let m = h.manifest(&format!("{build}/xrmimic.json"), "XRMimic");
        h.ok(&["--set", &m]);
    }
    h.ok(&["--restore"]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
}

/// XRMimic's folder deleted while active, its link left behind: a new build,
/// another runtime, Restore and --unset still know the runtime from before it.
#[test]
fn a_deleted_xrmimic_keeps_the_runtime_before_it() {
    let h = Home::new("deleted");
    let monado = h.manifest("monado/monado.json", "Monado");
    let link = h.0.join("openxr/1/active_runtime.json");
    let deleted = || {
        let m = h.manifest("a/xrmimic.json", "XRMimic");
        h.ok(&["--set", &m]);
        std::fs::remove_dir_all(h.0.join("a")).unwrap();
    };
    h.ok(&["--set", &monado]);
    deleted();
    let new = h.manifest("b/xrmimic.json", "XRMimic");
    h.ok(&["--set", &new]);
    h.ok(&["--restore"]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
    deleted();
    let steam = h.manifest("steam/steam.json", "SteamVR");
    h.ok(&["--set", &steam]);
    h.ok(&["--restore"]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
    deleted();
    h.ok(&["--unset"]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
    // Nothing before it: the link goes.
    std::fs::remove_file(&link).unwrap();
    let _ = std::fs::remove_dir_all(h.0.join("xrmimic"));
    deleted();
    h.ok(&["--unset"]);
    assert!(!link.is_symlink());
}

/// The user's link to a deleted XRMimic: --list marks the runtime the loader
/// goes on to, the system's.
#[test]
fn list_shows_what_the_loader_uses() {
    let h = Home::new("list");
    h.manifest("etc/openxr/1/active_runtime.json", "Monado");
    std::fs::create_dir_all(h.0.join("config/openxr/1")).unwrap();
    std::os::unix::fs::symlink(h.0.join("gone/xrmimic.json"), h.0.join("config/openxr/1/active_runtime.json")).unwrap();
    let mut c = Command::new(EXE);
    c.arg("--list").env_remove("XRMIMIC_SELECT_REG_ROOT").env("HOME", &h.0);
    c.env("XDG_CONFIG_HOME", h.0.join("config")).env("XDG_CONFIG_DIRS", h.0.join("etc"));
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(out.contains("Monado (active)"), "{out}");
    assert!(!out.contains("gone/xrmimic.json"), "{out}");
}

/// Nothing was active before XRMimic: Restore makes nothing active; --unset
/// leaves another active runtime alone.
#[test]
fn restore_to_none_and_unset() {
    let h = Home::new("none");
    let mimic = h.manifest("mimic/xrmimic.json", "XRMimic");
    assert_eq!(h.run(&["--restore"]).status.code(), Some(1));
    h.ok(&["--set", &mimic]);
    h.ok(&["--restore"]);
    assert_eq!(h.active(), None);
    h.ok(&["--set", &mimic]);
    h.ok(&["--unset"]);
    assert_eq!(h.active(), None);
    // A checkout set up by hand: a file holding XRMimic's manifest, not a link.
    for undo in ["--restore", "--unset"] {
        h.manifest("openxr/1/active_runtime.json", "XRMimic");
        h.ok(&[undo]);
        assert_eq!(h.active(), None, "{undo}");
    }
    let monado = h.manifest("monado/monado.json", "Monado");
    h.ok(&["--set", &monado]);
    h.ok(&["--unset"]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
}

/// XRMimic active through a file of the system's, not this user's: told, not
/// reported as taken off.
#[test]
fn unset_says_when_xrmimic_stays_active() {
    let h = Home::new("system");
    h.manifest("etc/openxr/1/active_runtime.json", "XRMimic");
    let mut c = Command::new(EXE);
    c.arg("--unset").env_remove("XRMIMIC_SELECT_REG_ROOT").env("HOME", &h.0);
    c.env("XDG_CONFIG_HOME", h.0.join("config")).env("XDG_CONFIG_DIRS", h.0.join("etc"));
    let o = c.output().unwrap();
    assert_eq!(o.status.code(), Some(4), "{}", String::from_utf8_lossy(&o.stdout));
    assert!(String::from_utf8_lossy(&o.stderr).contains("etc/openxr/1/active_runtime.json"));
}

/// --unset puts back the runtime from before XRMimic, whether XRMimic is
/// active or the user went back by hand, and Restore forgets XRMimic.
#[test]
fn unset_leaves_the_other_runtime_active() {
    let h = Home::new("unset");
    let monado = h.manifest("monado/monado.json", "Monado");
    let mimic = h.manifest("mimic/xrmimic.json", "XRMimic");
    for steps in [&[&monado, &mimic][..], &[&monado, &mimic, &monado]] {
        for m in steps {
            h.ok(&["--set", m]);
        }
        h.ok(&["--unset"]);
        assert_eq!(h.active().as_deref(), Some("Monado"));
    }
    assert_eq!(h.run(&["--restore"]).status.code(), Some(1));
}

/// A manifest named through a link is linked as what it points to, and
/// active_runtime.json itself is never linked to itself.
#[test]
fn links_are_followed() {
    let h = Home::new("follow");
    let monado = h.manifest("monado/monado.json", "Monado");
    let alias = h.0.join("alias.json");
    std::os::unix::fs::symlink(&monado, &alias).unwrap();
    h.ok(&["--set", &alias.display().to_string()]);
    let active = h.0.join("openxr/1/active_runtime.json");
    h.ok(&["--set", &active.display().to_string()]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
    // The same with a file there, not a link.
    std::fs::remove_file(&active).unwrap();
    let file = h.manifest("openxr/1/active_runtime.json", "Monado");
    h.ok(&["--set", &file]);
    assert_eq!(h.active().as_deref(), Some("Monado"));
}
