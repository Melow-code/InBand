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

/// Returns the Codex program of the desktop application that this user runs now, or `None`.
///
/// Only a program in a directory that an agent in a sandbox cannot write: the daemon has no sandbox.
#[must_use]
pub fn running_codex_app() -> Option<std::path::PathBuf> {
    let apps = process_env()
        .get("ProgramFiles")
        .map_or_else(|| "C:/Program Files".to_owned(), Clone::clone);
    process::programs()
        .into_iter()
        .find(|(program, args)| is_codex_app(SYSTEM, &apps, &program.display().to_string(), args))
        .map(|(program, _)| program)
}

/// `Codex.exe` and `MacOS/Codex` are the window of the application, `codex` its program.
fn is_codex_app(system: System, apps: &str, program: &str, args: &[String]) -> bool {
    let slashes = |text: &str| text.replace('\\', "/");
    let program = slashes(program);
    let ours = match system {
        System::Windows => {
            let store = format!("{}/WindowsApps/OpenAI.Codex_", slashes(apps));
            program.ends_with("/codex.exe")
                && program
                    .get(..store.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(&store))
        }
        System::Unix => program.starts_with("/Applications/") && program.ends_with("/codex"),
    };
    ours && !program.contains("/../") && args.iter().any(|arg| arg == "app-server")
}

/// Returns the ids of the processes that started this one, the nearest first.
#[must_use]
pub fn ancestors() -> Vec<u32> {
    const MOST: usize = 16;
    let parent = |id: &u32| process::parent(*id).filter(|parent| *parent != 0 && parent != id);
    std::iter::successors(Some(std::process::id()), parent)
        .skip(1)
        .take(MOST)
        .collect()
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
    fn only_the_program_of_the_codex_application_wakes_codex() {
        let apps = r"C:\Program Files";
        let store = r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1_x64__2p2\app";
        let server = ["codex".to_owned(), "app-server".to_owned()];
        let is = |system, program: &str| is_codex_app(system, apps, program, &server);
        let windows = |program: &str| is(System::Windows, program);
        assert!(windows(&format!(r"{store}\resources\codex.exe")));
        assert!(!windows(&format!(r"{store}\Codex.exe")), "the window");
        assert!(!windows(r"C:\Users\dev\project\codex.exe"));
        assert!(!windows(r"C:\Users\dev\OpenAI.Codex_1\codex.exe"));
        assert!(!windows(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_1\..\..\x\codex.exe"
        ));
        let mac = |program: &str| is(System::Unix, program);
        assert!(mac("/Applications/Codex.app/Contents/Resources/codex"));
        assert!(!mac("/Applications/Codex.app/Contents/MacOS/Codex"));
        assert!(!mac("/Users/dev/project/codex"));
        let other = ["codex".to_owned(), "exec-server".to_owned()];
        let program = "/Applications/Codex.app/Contents/Resources/codex";
        assert!(!is_codex_app(System::Unix, apps, program, &other));
    }

    #[test]
    fn the_ancestors_start_with_the_parent() {
        assert_eq!(ancestors().first().copied(), parent_process_id());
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
