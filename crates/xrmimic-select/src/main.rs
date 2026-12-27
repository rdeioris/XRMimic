//! xrmimic-select: make XRMimic, or any installed OpenXR runtime, the
//! system's runtime (`HKLM\SOFTWARE\Khronos\OpenXR\1\ActiveRuntime`).
//!
//!   xrmimic-select                       the window: pick a runtime, click Use
//!   xrmimic-select --list                print the runtimes, the active one marked
//!   xrmimic-select --set <manifest>      make it active (Windows asks for approval)
//!   xrmimic-select --restore             make the previous runtime (or none) active again
//!   xrmimic-select --unset               take XRMimic off the system, the runtime before it (or none) active
//!   xrmimic-select --snapshot <out.png> [--row <n>]
//!                                        open the window (row <n> selected), save a
//!                                        picture of it, exit
//!
//! `XRMIMIC_SELECT_REG_ROOT` (tests) points reads and writes at an HKCU key
//! instead of HKLM's, which needs no elevation.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod select;
#[cfg(any(windows, target_os = "linux"))]
mod gui;

use std::path::PathBuf;

const USAGE: &str = "usage: xrmimic-select [--list | --set <manifest> | --restore | --unset | --snapshot <out.png> [--row <n>]]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(any(windows, target_os = "linux"))]
    if args.is_empty() {
        gui::run(None);
        return;
    }
    #[cfg(windows)]
    attach_console();
    std::process::exit(cli(&args));
}

fn cli(args: &[String]) -> i32 {
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("--list") => {
            let items = select::items();
            for i in &items {
                println!("{}", i.line());
            }
            println!("{}", select::status(&items));
            0
        }
        Some("--set") if args.iter().any(|a| a == "--elevated") => {
            // The elevated half, started by the other `--set`.
            let Some(m) = value("--set") else { return select::code::USAGE };
            select::run_elevated_set(&m, value("--log").map(PathBuf::from).as_deref())
        }
        Some("--unset") if args.iter().any(|a| a == "--elevated") => {
            select::run_elevated_unset(value("--back").as_deref(), value("--log").map(PathBuf::from).as_deref())
        }
        Some("--set") => match value("--set") {
            Some(m) => report(select::set(&m)),
            None => usage(),
        },
        Some("--unset") => report(select::unset()),
        Some("--restore") => match select::previous() {
            Some(p) => report(select::restore(&p)),
            None => {
                eprintln!("no previous runtime saved");
                1
            }
        },
        #[cfg(any(windows, target_os = "linux"))]
        Some("--snapshot") => match value("--snapshot") {
            Some(out) => gui::run(Some((PathBuf::from(out), value("--row").and_then(|r| r.parse().ok())))),
            None => usage(),
        },
        _ => usage(),
    }
}

fn report(result: Result<select::Outcome, (i32, String)>) -> i32 {
    match result {
        Ok(o) => {
            for l in &o.log {
                println!("{l}");
            }
            println!("{}", select::status(&select::items()));
            0
        }
        Err((code, e)) => {
            eprintln!("{e}");
            code
        }
    }
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    select::code::USAGE
}

/// A windows-subsystem exe has no console: print to the one it was started
/// from, unless its output already goes somewhere (a pipe, a file).
#[cfg(windows)]
fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
    unsafe {
        let has_out = GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
        if !has_out {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
