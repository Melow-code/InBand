//! The temporary directory of a run: a new one, with a name that nobody knows before.

use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const PREFIX: &str = "InBand-";
const NAME_CHARS: usize = 32;
/// A directory of a run that did not end, for example at a power cut, goes after this time.
const STALE: Duration = Duration::from_hours(24);

/// A temporary directory, removed at the end.
pub struct WorkDir {
    path: PathBuf,
    keep: bool,
}

/// A program in a [`WorkDir`]. While it is there, Windows lets no process change the file.
pub struct Program {
    pub path: PathBuf,
    _hold: File,
}

/// Where the directories go. A program with the rights of an administrator does not use the
/// temporary directory of the user: each program of the user can write there.
#[must_use]
pub fn base(elevated: bool) -> PathBuf {
    let protected = std::env::var_os("ProgramFiles").filter(|dir| elevated && !dir.is_empty());
    protected.map_or_else(std::env::temp_dir, PathBuf::from)
}

impl WorkDir {
    /// Makes a new directory in `base`, and removes the ones that earlier runs left there.
    ///
    /// # Errors
    ///
    /// Returns an error when the directory cannot be made, or exists.
    pub fn new(base: &Path) -> std::io::Result<Self> {
        remove_stale(base, SystemTime::now());
        let name: String = rand::random::<[u8; NAME_CHARS / 2]>()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let path = base.join(format!("{PREFIX}{name}"));
        std::fs::create_dir(&path)?;
        Ok(Self { path, keep: false })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Leaves the directory there: another process uses it and removes it.
    pub fn keep(mut self) {
        self.keep = true;
    }

    /// Writes a program, then opens it again so that nobody can change it, and checks its bytes
    /// through that handle.
    ///
    /// # Errors
    ///
    /// Returns an error when the file exists, or does not have these bytes.
    pub fn program(&self, name: &str, bytes: &[u8]) -> std::io::Result<Program> {
        let path = self.path.join(name);
        let mut file = File::create_new(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let mut hold = open_held(&path)?;
        let mut written = Vec::with_capacity(bytes.len());
        hold.read_to_end(&mut written)?;
        if written != bytes {
            return Err(std::io::Error::other(
                "the program is not the one that was written",
            ));
        }
        Ok(Program { path, _hold: hold })
    }
}

/// Opens a file to read it. On Windows, the others can only read it while it is open: not write it,
/// not replace it, not rename its directory.
fn open_held(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if !self.keep {
            // A file that a scanner still holds goes with a later run.
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Returns `true` for the name of a directory of [`WorkDir`].
#[must_use]
pub fn is_name(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|rest| {
        rest.len() == NAME_CHARS
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Removes the directories that earlier runs left. A link is not followed.
fn remove_stale(base: &Path, now: SystemTime) {
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_str().is_some_and(is_name);
        let old = entry.metadata().is_ok_and(|meta| {
            meta.is_dir()
                && meta
                    .modified()
                    .is_ok_and(|time| now.duration_since(time).is_ok_and(|age| age > STALE))
        });
        if ours && old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inband-work-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_directory_is_new_and_goes_at_the_end() {
        let base = base("new");
        let (one, other) = (WorkDir::new(&base).unwrap(), WorkDir::new(&base).unwrap());
        assert_ne!(one.path(), other.path());
        for dir in [&one, &other] {
            let name = dir.path().file_name().unwrap().to_str().unwrap();
            assert!(is_name(name), "{name}");
            assert!(std::fs::create_dir(dir.path()).is_err());
        }
        let kept = other.path().to_owned();
        other.keep();
        drop(one);
        let left: Vec<_> = std::fs::read_dir(&base).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].path(), kept);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A file that is already there is never the program: 2.2.0 before its release ran it.
    #[test]
    fn a_planted_program_is_not_used() {
        let base = base("planted");
        let dir = WorkDir::new(&base).unwrap();
        std::fs::write(dir.path().join("x.exe"), "planted").unwrap();
        assert!(dir.program("x.exe", b"ours").is_err());
        let program = dir.program("y.exe", b"ours").unwrap();
        assert_eq!(std::fs::read(&program.path).unwrap(), b"ours");
        // Windows refuses it: the handle is open.
        if cfg!(windows) {
            assert!(std::fs::write(&program.path, "evil").is_err());
            assert!(std::fs::remove_file(&program.path).is_err());
            assert!(std::fs::rename(dir.path(), base.join("away")).is_err());
        }
        drop((program, dir));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn only_the_old_directories_of_a_run_go() {
        let base = base("stale");
        let dir = WorkDir::new(&base).unwrap();
        let path = dir.path().to_owned();
        dir.keep();
        std::fs::create_dir(base.join("InBand-mine")).unwrap();
        remove_stale(&base, SystemTime::now());
        assert!(path.exists());
        remove_stale(&base, SystemTime::now() + 2 * STALE);
        assert!(!path.exists() && base.join("InBand-mine").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn only_an_elevated_run_leaves_the_directory_of_the_user() {
        assert_eq!(super::base(false), std::env::temp_dir());
    }
}
