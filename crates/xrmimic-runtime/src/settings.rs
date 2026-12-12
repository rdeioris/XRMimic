//! What the headset window remembers from one session to the next, in
//! `%LOCALAPPDATA%\XRMimic\window.json` (Linux: `$XDG_CONFIG_HOME/XRMimic`,
//! or `~/.config/XRMimic`). Nothing is read or written in
//! automation (tests, scripts, the control API), so runs do not depend on
//! what someone did by hand before.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The window's client area, in logical pixels.
    pub size: Option<(f32, f32)>,
    pub maximized: bool,
    pub inspector: bool,
    pub tab: usize,
    pub reproject: bool,
    pub mask: bool,
    /// Ask before closing the window ends the session.
    pub ask_close: bool,
    /// The Calls tab hides the calls made every frame.
    pub hide_per_frame: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            size: None,
            maximized: false,
            inspector: true,
            tab: 0,
            reproject: false,
            mask: true,
            ask_close: true,
            hide_per_frame: true,
        }
    }
}

/// A test or a script drives this process, not (only) a person.
pub fn automated() -> bool {
    cfg!(test) || automated_by(std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())))
}

fn automated_by(vars: impl Iterator<Item = (String, String)>) -> bool {
    vars.into_iter().any(|(k, v)| {
        let set = !v.is_empty() && v != "0";
        k.starts_with("XRMIMIC_TEST_")
            || (set && matches!(k.as_str(), "XRMIMIC_HIDDEN" | "XRMIMIC_CONTROL" | "XRMIMIC_CLOCK" | "XRMIMIC_SCRIPT"))
    })
}

/// XRMimic's own folder in the user's local data (None in automation).
pub fn folder() -> Option<PathBuf> {
    if automated() {
        return None;
    }
    let dir = base()?.join("XRMimic");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Where applications keep what they remember for the user.
#[cfg(windows)]
fn base() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?))
}

#[cfg(not(windows))]
fn base() -> Option<PathBuf> {
    let set = |v: &str| std::env::var_os(v).filter(|p| !p.is_empty()).map(PathBuf::from);
    set("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).or_else(|| Some(set("HOME")?.join(".config")))
}

fn file() -> Option<PathBuf> {
    Some(folder()?.join("window.json"))
}

pub fn load() -> Settings {
    file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(s: &Settings) {
    if let (Some(p), Ok(text)) = (file(), serde_json::to_string_pretty(s)) {
        let _ = std::fs::write(p, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_missing_settings_are_fine() {
        let s: Settings = serde_json::from_str(r#"{"tab": 2, "gone": 1, "size": [1200.0, 800.0]}"#).unwrap();
        assert_eq!((s.tab, s.size, s.inspector), (2, Some((1200.0, 800.0)), true));
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), s);
    }

    #[test]
    fn automation_remembers_nothing() {
        let by = |k: &str, v: &str| automated_by([(k.to_string(), v.to_string())].into_iter());
        assert!(by("XRMIMIC_HIDDEN", "1"));
        assert!(by("XRMIMIC_TEST_SNAPSHOT", "a.bmp"));
        assert!(by("XRMIMIC_CONTROL", "127.0.0.1:0"));
        assert!(!by("XRMIMIC_HIDDEN", "0"));
        assert!(!by("XRMIMIC_DEVICE", "quest3"));
        assert!(load() == Settings::default());
    }
}
