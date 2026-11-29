//! Windows.
//!
//! A private file or directory gets an access list with one entry, for the current user (see
//! [`super::acl`]). `icacls` sets it: the owner of a file can change its list without the rights of
//! an administrator. The other access kinds change nothing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};

use super::Access;
use crate::config::EnvMap;

/// The file types that Windows can start, in the order of preference.
const PROGRAM_EXTENSIONS: [&str; 3] = ["exe", "cmd", "bat"];

/// Windows gives the home directory in `USERPROFILE`, and writes the name `Path` as it likes.
///
/// `USERPROFILE` goes before `HOME`: Claude Code and Codex read it, and Git Bash can set `HOME` to
/// another directory, for example `H:\` in a domain.
pub(super) fn complete_env(env: &mut EnvMap) {
    for (wanted, source, replaces) in [("HOME", "USERPROFILE", true), ("PATH", "PATH", false)] {
        if !replaces && env.get(wanted).is_some_and(|value| !value.is_empty()) {
            continue;
        }
        let found = env
            .iter()
            .find(|(name, value)| name.eq_ignore_ascii_case(source) && !value.is_empty())
            .map(|(_, value)| value.clone());
        if let Some(value) = found {
            env.insert(wanted.to_owned(), value);
        }
    }
}

/// Returns the security id of the user of this process. `whoami` runs once.
fn user_sid() -> io::Result<&'static str> {
    static SID: OnceLock<Option<String>> = OnceLock::new();
    SID.get_or_init(|| {
        let output = std::process::Command::new(system_program("whoami.exe"))
            .args(["/user", "/fo", "csv", "/nh"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| super::acl::sid_from_whoami(&String::from_utf8_lossy(&output.stdout)))
            .flatten()
    })
    .as_deref()
    .ok_or_else(|| io::Error::other("whoami gave no security id for the current user"))
}

/// Gives `path` an access list with one entry: full control for the current user.
fn restrict_to_user(path: &Path, directory: bool) -> io::Result<()> {
    let args = super::acl::icacls_args(path, user_sid()?, directory);
    let output = std::process::Command::new(system_program("icacls.exe"))
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "icacls cannot restrict {} to the current user: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// Gives a file this access. A private file gets the access list of the current user only; the
/// other kinds change nothing.
///
/// # Errors
///
/// Returns an error when `icacls` fails.
pub fn set_access(path: &Path, access: Access) -> io::Result<()> {
    match access {
        Access::Private => restrict_to_user(path, path.is_dir()),
        Access::Readable | Access::Executable => Ok(()),
    }
}

/// Gives `to` the permissions of `from`. See the module description.
///
/// # Errors
///
/// Never fails on Windows.
pub fn copy_access(_from: &Path, _to: &Path) -> io::Result<()> {
    Ok(())
}

/// Creates a new file, with the access list of its directory.
///
/// # Errors
///
/// Returns an error when the file exists or cannot be created.
pub fn create_new(path: &Path, _private: bool) -> io::Result<fs::File> {
    fs::File::create_new(path)
}

/// Creates a file when it does not exist, and gives it the access list of the current user only.
///
/// # Errors
///
/// Returns an error when the file cannot be created, or `icacls` fails.
pub fn create_private_file(path: &Path) -> io::Result<()> {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    restrict_to_user(path, false)
}

/// Creates a directory and its parents when they do not exist, and gives the directory the access
/// list of the current user only. The files that are made in it later get the same list.
///
/// # Errors
///
/// Returns an error when the directory cannot be created, or `icacls` fails.
pub fn create_private_dir(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    restrict_to_user(directory, true)
}

/// Returns `true` when the file exists. The application does not read the access list: it sets
/// it with [`make_private`].
#[must_use]
pub fn is_private(path: &Path) -> bool {
    path.exists()
}

/// Gives a file or a directory the access list of the current user only. Returns `false`: the
/// application does not read the old list.
///
/// # Errors
///
/// Returns an error when the path does not exist, or `icacls` fails.
pub fn make_private(path: &Path) -> io::Result<bool> {
    let directory = fs::metadata(path)?.is_dir();
    restrict_to_user(path, directory)?;
    Ok(false)
}

/// Returns the path of a program in the directories of `search_path`.
#[must_use]
pub fn find_executable(search_path: &str, program: &str) -> Option<PathBuf> {
    std::env::split_paths(search_path)
        .flat_map(|dir| PROGRAM_EXTENSIONS.map(|ext| dir.join(format!("{program}.{ext}"))))
        .find(|candidate| candidate.is_file())
}

/// Moves the program `new` to `target`. Windows does not overwrite a program that runs, but it can
/// rename it: the old program gets the extension `old` first.
///
/// # Errors
///
/// Returns an error when a file cannot move, or when the previous old program still runs.
pub fn replace_executable(new: &Path, target: &Path) -> io::Result<()> {
    if !target.exists() {
        return fs::rename(new, target);
    }
    let old = target.with_extension("old");
    match fs::remove_file(&old) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(io::Error::other(format!(
                "{} is still in use ({error}): close your agents (Claude Code, Codex, OpenCode), \
                 then run this again",
                old.display()
            )));
        }
        _ => {}
    }
    fs::rename(target, &old)?;
    fs::rename(new, target).inspect_err(|_| {
        // The first error is the useful one: a failed restore changes nothing in it.
        let _ = fs::rename(&old, target);
    })
}

/// Returns a path as the program of a command line, for `PowerShell`, `cmd` and Git Bash. A path
/// with `$` or a backtick does not run in all of them.
///
/// `PowerShell` reads a line that starts with a quote as a text, not as a command. So the quotes, if
/// the path needs them, start after the drive: `C:/"Users/A B/inband.exe"`.
#[must_use]
pub fn command_word(path: &Path) -> String {
    let text = path.display().to_string().replace('\\', "/");
    if text
        .chars()
        .all(|c| c.is_alphanumeric() || ":/._-~".contains(c))
    {
        return text;
    }
    match text.split_at_checked(3) {
        Some((drive, rest)) if drive.ends_with(":/") => format!("{drive}\"{rest}\""),
        _ => shell_quote(path),
    }
}

/// Returns a path as one word for `cmd` and for Git Bash. A Windows path cannot contain `"`.
#[must_use]
pub fn shell_quote(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "/"))
}

/// Returns the id of the process that started this one, or `None` when Windows does not give it.
#[must_use]
pub fn parent_process_id() -> Option<u32> {
    let own = sysinfo::get_current_pid().ok()?;
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[own]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system.process(own)?.parent().map(Pid::as_u32)
}

/// Returns the path of a program of Windows, so that no other file with this name can replace it.
fn system_program(name: &str) -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(
        || PathBuf::from(name),
        |root| PathBuf::from(root).join("System32").join(name),
    )
}

/// Starts `command` apart from this process: with a console that has no window, which the programs
/// that it starts share, and in its own process group, so a Ctrl+C of this console does not reach
/// it.
pub fn detach(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}

/// Removes a directory with its content, also when a file in it is read-only. It does not follow
/// links.
///
/// # Errors
///
/// Returns an error when a file cannot be removed, for example while a process uses it.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    if fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    make_writable(path);
    fs::remove_dir_all(path)
}

/// Best effort: the removal that follows reports what stays.
#[allow(
    clippy::permissions_set_readonly_false,
    reason = "on Windows, this only removes the read-only attribute"
)]
fn make_writable(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_symlink() {
        return;
    }
    let mut permissions = meta.permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            make_writable(&entry.path());
        }
    }
}

/// Waits for Ctrl+C, Ctrl+Break, the end of the console, or the shutdown of the machine.
pub async fn shutdown_signal() {
    let (Ok(mut break_key), Ok(mut close), Ok(mut shutdown)) =
        (ctrl_break(), ctrl_close(), ctrl_shutdown())
    else {
        // Without these listeners, Ctrl+C alone stops the daemon.
        let _ = tokio::signal::ctrl_c().await;
        return;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = break_key.recv() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_does_not_start_with_a_quote() {
        for (path, word) in [
            (r"C:\Users\Zoé\inband.exe", "C:/Users/Zoé/inband.exe"),
            (
                r"C:\Users\A & B\inband.exe",
                r#"C:/"Users/A & B/inband.exe""#,
            ),
        ] {
            assert_eq!(command_word(Path::new(path)), word);
        }
    }

    #[test]
    fn the_environment_gets_the_usual_names() {
        let mut env: EnvMap = [
            ("USERPROFILE".to_owned(), r"C:\Users\dev".to_owned()),
            ("Path".to_owned(), r"C:\bin".to_owned()),
        ]
        .into();
        complete_env(&mut env);
        assert_eq!(env["HOME"], r"C:\Users\dev");
        assert_eq!(env["PATH"], r"C:\bin");
        // The home of Git Bash is not the home of the clients.
        env.insert("HOME".to_owned(), r"H:\".to_owned());
        complete_env(&mut env);
        assert_eq!(env["HOME"], r"C:\Users\dev");
        // Without a profile, HOME is the only answer.
        env.insert("USERPROFILE".to_owned(), String::new());
        env.insert("HOME".to_owned(), r"H:\".to_owned());
        complete_env(&mut env);
        assert_eq!(env["HOME"], r"H:\");
    }

    #[test]
    fn replaces_a_program_twice() {
        let dir = std::env::temp_dir().join(format!("inband-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("app.exe");
        for text in ["first", "second", "third"] {
            let new = dir.join("app.new");
            fs::write(&new, text).unwrap();
            replace_executable(&new, &target).unwrap();
            assert_eq!(fs::read_to_string(&target).unwrap(), text);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
