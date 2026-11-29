//! The setup of InBand for Windows: one window, and the installer inside it.
//!
//! - With a switch of Inno Setup (`/VERYSILENT`, ...), it runs the installer with it and shows
//!   nothing: winget and scripts use it so.
//! - Without one, it shows the window, and runs the installer without any page of its own.
//! - When the window cannot open, the installer shows its pages.
//!
//! The same program without the installer is in the directory of InBand: the Start menu and the
//! list of applications open it.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
mod model;
#[cfg(feature = "preview")]
mod preview;
mod texts;
mod window;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if engine::is_embedded() {
        if args.iter().any(|arg| arg.starts_with('/')) {
            return exit(engine::pass_through(&args));
        }
        return match window::run(None, false) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => exit(engine::pass_through(&args)),
        };
    }
    let uninstall = args.iter().any(|arg| arg == "--uninstall");
    match directory(&args) {
        Directory::Copy(directory) => {
            let result = window::run(Some(directory.clone()), uninstall);
            if result.is_err() && uninstall {
                // The uninstaller has a window of its own.
                let _ = std::process::Command::new(directory.join("unins000.exe")).spawn();
            }
            remove_own_copy();
            result.map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS)
        }
        Directory::Own(directory) => run_copy(&directory, uninstall),
    }
}

fn exit(code: std::io::Result<i32>) -> ExitCode {
    code.map_or(ExitCode::FAILURE, |code| {
        ExitCode::from(u8::try_from(code).unwrap_or(1))
    })
}

/// Where InBand is.
enum Directory {
    /// This program runs from a copy, so an update or an uninstall can change its own file.
    Copy(PathBuf),
    /// This program runs in the directory of InBand.
    Own(PathBuf),
}

const FROM: &str = "--from=";

fn directory(args: &[String]) -> Directory {
    if let Some(from) = args.iter().find_map(|arg| arg.strip_prefix(FROM)) {
        return Directory::Copy(PathBuf::from(from));
    }
    let own = std::env::current_exe().unwrap_or_default();
    Directory::Own(own.parent().map(PathBuf::from).unwrap_or_default())
}

/// Starts a copy of this program. Without one, the window opens here.
fn run_copy(directory: &std::path::Path, uninstall: bool) -> ExitCode {
    let copy = std::env::temp_dir().join(format!("InBand-window-{}.exe", std::process::id()));
    let started = std::env::current_exe()
        .and_then(|own| std::fs::copy(own, &copy))
        .and_then(|_| {
            let mut command = std::process::Command::new(&copy);
            command.arg(format!("{FROM}{}", directory.display()));
            if uninstall {
                command.arg("--uninstall");
            }
            command.spawn()
        });
    if started.is_ok() {
        return ExitCode::SUCCESS;
    }
    window::run(Some(directory.to_owned()), uninstall)
        .map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS)
}

/// Removes the copy after the end of this process: Windows does not remove a program that runs.
fn remove_own_copy() {
    #[cfg(windows)]
    if let Ok(own) = std::env::current_exe() {
        use std::os::windows::process::CommandExt as _;
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_default();
        let mut command = engine::command(&system.join("System32").join("cmd.exe"));
        command.raw_arg(format!(
            "/d /c ping -n 3 127.0.0.1 >nul & del /q \"{}\"",
            own.display()
        ));
        // A copy that stays is in the temporary directory of the user.
        let _ = command.spawn();
    }
}
