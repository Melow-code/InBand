//! The code that is different on each operating system. Each system has one module, with the same
//! functions. Other modules do not use `std::os`.

use std::path::{Path, PathBuf};

use crate::config::EnvMap;

#[cfg(unix)]
#[path = "unix.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;
// Only Windows uses it; the tests run on each system.
#[cfg_attr(not(windows), allow(dead_code))]
mod acl;
#[cfg(not(target_os = "linux"))]
mod process;
#[cfg(target_os = "linux")]
#[path = "process_linux.rs"]
mod process;

pub use imp::{
    command_word, copy_access, create_new, create_private_dir, create_private_file, detach,
    find_executable, is_private, make_private, parent_process_id, remove_tree, replace_executable,
    set_access, shell_quote, shutdown_signal,
};

/// Who can use a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Only the user reads and writes it.
    Private,
    /// The user writes it, all users read it.
    Readable,
    /// A program that all users can run.
    Executable,
}

/// Returns the environment of this process. `HOME` and `PATH` have these names on each system.
#[must_use]
pub fn process_env() -> EnvMap {
    let mut env: EnvMap = std::env::vars().collect();
    imp::complete_env(&mut env);
    env
}

/// The command line and the environment of a process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessInfo {
    /// The program first.
    pub args: Vec<String>,
    pub env: EnvMap,
}

/// Returns the command line and the environment of a process of this user, or `None` when the
/// system does not give them, for example when the process ended.
#[must_use]
pub fn process_info(id: u32) -> Option<ProcessInfo> {
    let (args, variables) = process::read(id)?;
    let mut env: EnvMap = variables
        .iter()
        .filter_map(|variable| variable.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    // An empty environment is one that the system did not let this user read. During the start of a
    // program, Linux gives its new environment and a command line that is still empty.
    if args.first().is_none_or(String::is_empty) || env.is_empty() {
        return None;
    }
    imp::complete_env(&mut env);
    Some(ProcessInfo { args, env })
}

/// Returns the path of a program `name` that this user runs now, or `None`.
#[must_use]
pub fn running_program(name: &str) -> Option<std::path::PathBuf> {
    find_program(command_lines(), name)
}

fn find_program(lines: Vec<Vec<String>>, name: &str) -> Option<std::path::PathBuf> {
    lines
        .into_iter()
        .filter_map(|line| line.into_iter().next().map(std::path::PathBuf::from))
        .find(|program| {
            program.is_absolute()
                && program.is_file()
                && program
                    .file_name()
                    .and_then(|file| file.to_str())
                    .and_then(|file| file.strip_suffix(std::env::consts::EXE_SUFFIX))
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(name))
        })
}

/// Returns the command lines of the processes of this user, the program first.
#[must_use]
pub fn command_lines() -> Vec<Vec<String>> {
    process::command_lines()
}

/// Returns `true` when a process with this id runs.
#[must_use]
pub fn is_process(id: u32) -> bool {
    process::exists(id)
}

/// The install layouts: where the binary and the data go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// Linux and macOS: `~/.local/bin` and `~/.local/share/mcp-servers/inband`.
    Unix,
    /// Windows: `%LOCALAPPDATA%\Programs\inband` and `%LOCALAPPDATA%\inband`.
    Windows,
}

/// The layout of this system.
pub const SYSTEM: System = if cfg!(windows) {
    System::Windows
} else {
    System::Unix
};

/// Returns `%LOCALAPPDATA%`, else `<home>\AppData\Local`. Windows can give the name in any case.
fn local_app_data(home: &Path, env: &EnvMap) -> PathBuf {
    env.iter()
        .find(|(name, value)| name.eq_ignore_ascii_case("LOCALAPPDATA") && !value.is_empty())
        .map_or_else(
            || home.join("AppData").join("Local"),
            |(_, value)| PathBuf::from(value),
        )
}

/// The default data directory of `system`: tokens, configuration, mail.
#[must_use]
pub fn data_dir(system: System, home: &Path, env: &EnvMap) -> PathBuf {
    match system {
        System::Unix => home.join(".local/share/mcp-servers/inband"),
        System::Windows => local_app_data(home, env).join("inband"),
    }
}

/// The directory of the installed binary of `system`.
#[must_use]
pub fn bin_dir(system: System, home: &Path, env: &EnvMap) -> PathBuf {
    match system {
        System::Unix => home.join(".local").join("bin"),
        System::Windows => local_app_data(home, env).join("Programs").join("inband"),
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;

    /// The child of the test below: it waits until its input closes.
    #[test]
    #[ignore = "a child process of another test"]
    fn wait_for_the_end_of_the_input() {
        let _ = std::io::read_to_string(std::io::stdin());
    }

    #[test]
    fn the_command_line_and_the_environment_of_a_process_are_read() {
        // Not a program of the system: macOS hides the environment of those.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["wait_for_the_end_of_the_input", "--ignored"])
            .env("INBAND_HOME", "/an other/é=1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // Linux gives the environment of this process until the child runs its program.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let info = loop {
            let info = process_info(child.id());
            if info
                .as_ref()
                .is_some_and(|info| info.env.contains_key("INBAND_HOME"))
                || std::time::Instant::now() > deadline
            {
                break info;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        drop(child.stdin.take());
        child.wait().unwrap();
        let info = info.unwrap();
        assert_eq!(info.env["INBAND_HOME"], "/an other/é=1");
        assert_eq!(
            info.args[1..],
            ["wait_for_the_end_of_the_input", "--ignored"]
        );
        assert!(info.env.contains_key("PATH"));
        assert_eq!(process_info(child.id()), None, "it ended");
    }

    #[test]
    fn a_running_program_has_the_name_and_a_full_path() {
        let dir = std::env::temp_dir().join(format!("inband-running-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            std::fs::write(&path, "").unwrap();
            path.display().to_string()
        };
        let (other, codex) = (file("codex-helper"), file("codex"));
        let gone = dir.join("gone").join("codex").display().to_string();
        let line = |program: &str| vec![program.to_owned(), "app-server".to_owned()];
        let none = [line("codex"), line(&other), line(&gone), Vec::new()];
        assert_eq!(find_program(none.to_vec(), "codex"), None);
        let lines = [none.to_vec(), vec![line(&codex)]].concat();
        assert_eq!(find_program(lines, "codex"), Some(codex.into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The process of another user is not one that this user must open again.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_processes_of_this_user_are_listed() {
        use std::os::unix::fs::MetadataExt as _;
        let own = std::fs::metadata("/proc/self").unwrap().uid();
        let lines = command_lines();
        let of_others = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|entry| entry.metadata().is_ok_and(|meta| meta.uid() != own))
            .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
            .filter(|line| !line.is_empty())
            .count();
        let of_all = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().join("cmdline").exists())
            .count();
        assert!(!lines.is_empty() && (of_others == 0 || lines.len() < of_all));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn each_system_has_its_own_layout() {
        let home = Path::new("/h");
        let none = EnvMap::new();
        assert_eq!(
            data_dir(System::Unix, home, &none),
            home.join(".local/share/mcp-servers/inband")
        );
        assert_eq!(bin_dir(System::Unix, home, &none), home.join(".local/bin"));
        let local = Path::new(r"C:\Users\dev\AppData\Local");
        let env: EnvMap = [("LocalAppData".to_owned(), local.display().to_string())].into();
        assert_eq!(data_dir(System::Windows, home, &env), local.join("inband"));
        assert_eq!(
            bin_dir(System::Windows, home, &env),
            local.join("Programs").join("inband")
        );
        assert_eq!(
            data_dir(System::Windows, home, &none),
            home.join("AppData").join("Local").join("inband")
        );
    }
}
