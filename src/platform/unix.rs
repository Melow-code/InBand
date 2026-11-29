//! Linux and macOS.

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::signal::unix::{SignalKind, signal};

use super::Access;
use crate::config::EnvMap;

/// The permission bits of the group and of the other users.
const GROUP_OTHER_BITS: u32 = 0o077;

pub(super) fn complete_env(_env: &mut EnvMap) {}

const fn mode(access: Access) -> u32 {
    match access {
        Access::Private => 0o600,
        Access::Readable => 0o644,
        Access::Executable => 0o755,
    }
}

/// Gives a file this access.
///
/// # Errors
///
/// Returns an error when the permissions cannot change.
pub fn set_access(path: &Path, access: Access) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(mode(access)))
}

/// Gives `to` the permissions of `from`. Does nothing when `from` does not exist.
///
/// # Errors
///
/// Returns an error when the permissions cannot be read or set.
pub fn copy_access(from: &Path, to: &Path) -> io::Result<()> {
    match fs::metadata(from) {
        Ok(meta) => fs::set_permissions(
            to,
            Permissions::from_mode(meta.permissions().mode() & 0o777),
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Creates a new file. With `private`, only the user can read it.
///
/// # Errors
///
/// Returns an error when the file exists or cannot be created.
pub fn create_new(path: &Path, private: bool) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if private {
        options.mode(mode(Access::Private));
    }
    options.open(path)
}

/// Creates a file when it does not exist, and makes it private.
///
/// # Errors
///
/// Returns an error when the file cannot be created, or its permissions cannot change.
pub fn create_private_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(mode(Access::Private))
        .open(path)?;
    set_access(path, Access::Private)
}

/// Creates a directory and its parents when they do not exist, and makes it private.
///
/// # Errors
///
/// Returns an error when the directory cannot be created, or its permissions cannot change.
pub fn create_private_dir(directory: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, Permissions::from_mode(0o700))
}

/// Returns `true` when only the owner of a file can use it. A file that cannot be examined is not
/// private.
#[must_use]
pub fn is_private(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & GROUP_OTHER_BITS == 0)
}

/// Makes a file mode 600 and a directory mode 700 when the group or the other users have a right
/// on it. Returns `true` when the mode changed.
///
/// # Errors
///
/// Returns an error when the path does not exist, or its mode cannot change.
pub fn make_private(path: &Path) -> io::Result<bool> {
    let meta = fs::metadata(path)?;
    if meta.permissions().mode() & GROUP_OTHER_BITS == 0 {
        return Ok(false);
    }
    let mode = if meta.is_dir() { 0o700 } else { 0o600 };
    fs::set_permissions(path, Permissions::from_mode(mode))?;
    Ok(true)
}

/// Returns the path of a program in the directories of `search_path`.
#[must_use]
pub fn find_executable(search_path: &str, program: &str) -> Option<PathBuf> {
    std::env::split_paths(search_path)
        .map(|dir| dir.join(program))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// Moves the program `new` to `target`. A process that runs the old program keeps it.
///
/// # Errors
///
/// Returns an error when the file cannot move.
pub fn replace_executable(new: &Path, target: &Path) -> io::Result<()> {
    fs::rename(new, target)
}

/// Returns a path as one shell word.
#[must_use]
pub fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// Returns a path as the program of a command line.
#[must_use]
pub fn command_word(path: &Path) -> String {
    shell_quote(path)
}

/// Returns the id of the process that started this one.
#[must_use]
pub fn parent_process_id() -> Option<u32> {
    Some(std::os::unix::process::parent_id())
}

/// Starts `command` apart from this process: in its own process group, so the signals of this
/// terminal do not reach it.
pub fn detach(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
}

/// Removes a directory with its content, also when a directory in it does not permit a change. It
/// does not follow symbolic links.
///
/// # Errors
///
/// Returns an error when a file cannot be removed.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    if fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    make_writable(path);
    fs::remove_dir_all(path)
}

/// Best effort: the removal that follows reports what stays.
fn make_writable(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode() | 0o700;
    let _ = fs::set_permissions(path, Permissions::from_mode(mode));
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        make_writable(&entry.path());
    }
}

/// Waits for SIGINT or SIGTERM.
pub async fn shutdown_signal() {
    let terminate = async {
        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_copies_and_checks_the_access_of_files() {
        let dir = std::env::temp_dir().join(format!("inband-unix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create_private_dir(&dir.join("data")).unwrap();
        assert!(is_private(&dir.join("data")));
        let mode_of = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

        let secret = dir.join("secret");
        create_private_file(&secret).unwrap();
        assert_eq!(mode_of(&secret), 0o600);
        set_access(&secret, Access::Readable).unwrap();
        assert_eq!(mode_of(&secret), 0o644);
        assert!(!is_private(&secret));

        let copy = dir.join("copy");
        fs::write(&copy, "x").unwrap();
        set_access(&copy, Access::Private).unwrap();
        copy_access(&secret, &copy).unwrap();
        assert_eq!(mode_of(&copy), 0o644);
        copy_access(&dir.join("absent"), &copy).unwrap();
        assert_eq!(mode_of(&copy), 0o644);
        assert!(!is_private(&dir.join("absent")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_only_files_that_can_run() {
        let dir = std::env::temp_dir().join(format!("inband-find-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("tool");
        fs::write(&program, "x").unwrap();
        let search = dir.display().to_string();
        assert_eq!(find_executable(&search, "tool"), None);
        set_access(&program, Access::Executable).unwrap();
        assert_eq!(find_executable(&search, "tool"), Some(program));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn removes_a_tree_with_a_read_only_directory_but_not_the_target_of_a_link() {
        let dir = std::env::temp_dir().join(format!("inband-remove-{}", std::process::id()));
        let _ = remove_tree(&dir);
        let tree = dir.join("tree");
        let outside = dir.join("outside");
        fs::create_dir_all(tree.join("locked/inner")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("kept"), "x").unwrap();
        fs::write(tree.join("locked/inner/file"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("locked/link")).unwrap();
        for path in ["locked/inner", "locked"] {
            fs::set_permissions(tree.join(path), Permissions::from_mode(0o500)).unwrap();
        }
        remove_tree(&tree).unwrap();
        assert!(!tree.exists());
        assert!(outside.join("kept").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_quote_in_a_path_stays_in_the_shell_word() {
        assert_eq!(shell_quote(Path::new("/h/it's/app")), r"'/h/it'\''s/app'");
    }
}
