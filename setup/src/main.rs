//! The setup of InBand for Windows: one window, and the installer inside it.
//!
//! - With a switch of Inno Setup (`/VERYSILENT`, ...), it runs the installer with it and shows
//!   nothing: winget and scripts use it so.
//! - Without one, it shows the window, and runs the installer without any page of its own.
//! - When the window cannot open, the installer shows its pages.
//! - Started "as administrator", it does nothing: InBand is for one account, without these rights. The
//!   window says it in one sentence; with a switch, the exit code is [`EXIT_ADMINISTRATOR`].
//!
//! The same program without the installer is in the directory of InBand: the Start menu and the
//! list of applications open it.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
mod fit;
mod model;
#[cfg(feature = "preview")]
mod preview;
mod texts;
mod window;
mod windows;
mod workdir;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use workdir::WorkDir;

/// The setup was started "as administrator". Inno Setup uses 1 to 8, and 10 is a failed install.
const EXIT_ADMINISTRATOR: u8 = 11;

fn main() -> ExitCode {
    windows::load_from_system_only();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if windows::is_start_refused() {
        let silent = args.iter().any(|arg| arg.starts_with('/'));
        if !silent {
            // Without a window, the exit code says it.
            let _ = window::refuse();
        }
        return ExitCode::from(EXIT_ADMINISTRATOR);
    }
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

/// Starts a copy of this program, in a directory of its own. Without one, the window opens here.
fn run_copy(directory: &Path, uninstall: bool) -> ExitCode {
    let started = std::env::current_exe().and_then(|own| {
        let dir = WorkDir::new()?;
        let program = dir.program(COPY, &std::fs::read(own)?)?;
        let mut command = std::process::Command::new(&program.path);
        command.arg(format!("{FROM}{}", directory.display()));
        if uninstall {
            command.arg("--uninstall");
        }
        command.spawn()?;
        // The copy removes it.
        dir.keep();
        Ok(())
    });
    if started.is_ok() {
        return ExitCode::SUCCESS;
    }
    window::run(Some(directory.to_owned()), uninstall)
        .map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS)
}

/// The name of the copy.
const COPY: &str = "InBand-window.exe";
/// The variable that names the directory of the copy for [`CLEANUP`].
#[cfg_attr(not(windows), allow(dead_code))]
const COPY_DIR: &str = "INBAND_COPY";
/// Waits, then removes the directory of the copy. The path comes from a variable: `cmd` would change a
/// `%` in it. The programs come from the directory of the system.
#[cfg_attr(not(windows), allow(dead_code))]
const CLEANUP: &str = "/d /v:off /c \"\"%SystemRoot%\\System32\\ping.exe\" -n 3 127.0.0.1 >nul & rd /s /q \"%INBAND_COPY%\"\"";

/// The directory to remove for a copy: only one that [`WorkDir`] made.
fn copy_dir(own: &Path) -> Option<&Path> {
    let dir = own.parent()?;
    let is_copy = own.file_name()?.to_str()? == COPY;
    (is_copy && workdir::is_name(dir.file_name()?.to_str()?)).then_some(dir)
}

/// Removes the copy after the end of this process: Windows does not remove a program that runs.
fn remove_own_copy() {
    let own = std::env::current_exe().unwrap_or_default();
    let Some(dir) = copy_dir(&own) else {
        return;
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let cmd = engine::system_program("cmd.exe");
        let mut command = engine::command(&cmd);
        command.env(COPY_DIR, dir);
        if let Some(system) = cmd.parent() {
            command.current_dir(system);
        }
        command.raw_arg(CLEANUP);
        // A copy that stays goes with a later run.
        let _ = command.spawn();
    }
    #[cfg(not(windows))]
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_directory_of_a_copy_is_removed() {
        let name = format!("InBand-{}", "0a".repeat(16));
        let copy = Path::new("/tmp").join(&name).join(COPY);
        assert_eq!(
            copy_dir(&copy),
            Some(Path::new("/tmp").join(&name).as_path())
        );
        for other in [
            Path::new("/tmp").join(COPY),
            Path::new("/tmp/InBand-mine").join(COPY),
            Path::new("/tmp").join(&name).join("other.exe"),
            PathBuf::new(),
        ] {
            assert_eq!(copy_dir(&other), None, "{}", other.display());
        }
    }

    #[test]
    fn the_cleanup_names_no_path_and_no_program_of_the_user() {
        assert!(CLEANUP.contains(&format!("\"%{COPY_DIR}%\"")));
        assert!(CLEANUP.contains(r#""%SystemRoot%\System32\ping.exe""#));
    }
}
