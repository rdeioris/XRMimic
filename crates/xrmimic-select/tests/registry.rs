//! `--set`, `--list` and `--restore` against an HKCU test key
//! (`XRMIMIC_SELECT_REG_ROOT`), which needs no elevation; HKLM is not touched.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const EXE: &str = env!("CARGO_BIN_EXE_xrmimic-select");

struct Fixture {
    dir: PathBuf,
    key: String,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let id = format!("{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(format!("xrmimic-select-test-{id}"));
        let _ = std::fs::remove_dir_all(&dir);
        for (sub, name, lib, make_lib) in [
            ("xr", "XRMimic", "./xrmimic_runtime.dll", true),
            ("other", "Other Runtime", "other.dll", true),
            ("broken", "XRMimic", "./gone.dll", false),
        ] {
            let d = dir.join(sub);
            std::fs::create_dir_all(&d).unwrap();
            let json = format!(r#"{{"file_format_version":"1.0.0","runtime":{{"name":"{name}","library_path":"{lib}"}}}}"#);
            std::fs::write(d.join(if sub == "other" { "other.json" } else { "xrmimic.json" }), json).unwrap();
            if make_lib {
                std::fs::write(d.join(lib.trim_start_matches("./")), b"MZ").unwrap();
            }
        }
        let key = format!(r"Software\XRMimicTest\{id}\OpenXR\1");
        Fixture { dir, key }
    }

    fn manifest(&self, sub: &str) -> String {
        let f = if sub == "other" { "other.json" } else { "xrmimic.json" };
        self.dir.join(sub).join(f).display().to_string()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(EXE).args(args).env("XRMIMIC_SELECT_REG_ROOT", format!(r"HKCU\{}", self.key)).output().unwrap()
    }

    fn reg(&self, args: &[&str]) -> Output {
        Command::new("reg").args(args).output().unwrap()
    }

    fn value(&self, sub: &str, name: &str) -> Option<String> {
        let key = if sub.is_empty() { format!(r"HKCU\{}", self.key) } else { format!(r"HKCU\{}\{sub}", self.key) };
        let o = self.reg(&["query", &key, "/v", name]);
        if !o.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        let line = text.lines().find(|l| l.trim_start().starts_with(name))?.to_string();
        Some(line.split("    ").filter(|s| !s.trim().is_empty()).last()?.trim().to_string())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let top = self.key.trim_end_matches(r"\OpenXR\1");
        let _ = self.reg(&["delete", &format!(r"HKCU\{top}"), "/f"]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr)
}

fn same(a: &str, b: &str) -> bool {
    Path::new(a) == Path::new(b) || a.eq_ignore_ascii_case(b)
}

#[test]
fn set_list_restore_round_trip() {
    let f = Fixture::new("round");
    let (xr, other) = (f.manifest("xr"), f.manifest("other"));

    // Start on "Other Runtime".
    let o = f.run(&["--set", &other]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(same(&f.value("", "ActiveRuntime").unwrap(), &other));
    assert_eq!(f.value("AvailableRuntimes", &other).as_deref(), Some("0x0"));
    // Not XRMimic: no grant.
    assert!(!text(&o).contains("granted"), "{}", text(&o));

    // Switch to XRMimic: listed, granted, the previous one kept.
    let o = f.run(&["--set", &xr]);
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("granted ALL APPLICATION PACKAGES"), "{out}");
    assert!(same(&f.value("", "ActiveRuntime").unwrap(), &xr));
    assert_eq!(f.value("AvailableRuntimes", &xr).as_deref(), Some("0x0"));
    assert!(same(&f.value("", "PreviousActiveRuntime").unwrap(), &other));
    let acl = Command::new("icacls").arg(f.dir.join("xr")).output().unwrap();
    assert!(String::from_utf8_lossy(&acl.stdout).contains("ALL APPLICATION PACKAGES:(OI)(CI)(RX)"));

    // --list: both, XRMimic first and marked.
    let o = f.run(&["--list"]);
    let list = text(&o);
    let first = list.lines().next().unwrap();
    assert!(first.starts_with('\u{25CF}') && first.contains("XRMimic (active)") && first.contains(&xr), "{list}");
    assert!(list.lines().any(|l| l.contains("Other Runtime") && !l.contains("(active)")), "{list}");

    // Restore: back to Other, and XRMimic becomes the previous.
    let o = f.run(&["--restore"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(same(&f.value("", "ActiveRuntime").unwrap(), &other));
    assert!(same(&f.value("", "PreviousActiveRuntime").unwrap(), &xr));
}

/// Nothing was active before XRMimic: Restore takes it off again, its listing
/// and its grant too. `--unset` leaves another runtime active.
#[test]
fn restore_to_none_and_unset() {
    let f = Fixture::new("none");
    let (xr, other) = (f.manifest("xr"), f.manifest("other"));
    assert!(f.run(&["--set", &xr]).status.success());
    let o = f.run(&["--restore"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(f.value("", "ActiveRuntime"), None);
    assert_eq!(f.value("AvailableRuntimes", &xr), None);
    let acl = Command::new("icacls").arg(f.dir.join("xr")).output().unwrap();
    assert!(!String::from_utf8_lossy(&acl.stdout).contains("ALL APPLICATION PACKAGES:(OI)(CI)(RX)"));

    // --unset with XRMimic active, and after the user went back by hand: the
    // other runtime is active, and Restore no longer names XRMimic.
    for sets in [&[&other, &xr][..], &[&other, &xr, &other]] {
        for m in sets {
            assert!(f.run(&["--set", m]).status.success());
        }
        let o = f.run(&["--unset"]);
        assert!(o.status.success(), "{}", text(&o));
        assert!(same(&f.value("", "ActiveRuntime").unwrap(), &other));
        assert_eq!(f.value("AvailableRuntimes", &xr), None);
    }
    assert_eq!(f.run(&["--restore"]).status.code(), Some(1));
}

#[test]
fn refuses_a_missing_runtime_dll() {
    let f = Fixture::new("broken");
    let other = f.manifest("other");
    assert!(f.run(&["--set", &other]).status.success());
    let o = f.run(&["--set", &f.manifest("broken")]);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(text(&o).contains("does not exist"), "{}", text(&o));
    // Unchanged, and nothing saved as previous.
    assert!(same(&f.value("", "ActiveRuntime").unwrap(), &other));
    assert_eq!(f.value("", "PreviousActiveRuntime"), None);
    // Listed as unusable once registered elsewhere.
    let o = f.reg(&["add", &format!(r"HKCU\{}\AvailableRuntimes", f.key), "/v", &f.manifest("broken"), "/t", "REG_DWORD", "/d", "0", "/f"]);
    assert!(o.status.success());
    let list = text(&f.run(&["--list"]));
    assert!(list.lines().any(|l| l.contains(&f.manifest("broken")) && l.contains("cannot be used")), "{list}");
}

#[test]
fn bad_arguments() {
    let f = Fixture::new("usage");
    assert_eq!(f.run(&["--set"]).status.code(), Some(2));
    assert_eq!(f.run(&["--bogus"]).status.code(), Some(2));
    assert_eq!(f.run(&["--set", &f.dir.join("none.json").display().to_string()]).status.code(), Some(3));
    // Nothing saved yet: no previous to restore.
    assert_eq!(f.run(&["--restore"]).status.code(), Some(1));
}
