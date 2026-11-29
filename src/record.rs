//! What `inband install` did to the files of the user, so that `inband uninstall` gives them back.
//!
//! The record is in the install state of the data directory (see [`crate::service::read_state`]).
//! It holds no text of a file: only digests, so a copy or a binary that changed after the install
//! is the user's and stays.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::install::{InstallError, io_error, write_file};
use crate::service::{read_state, write_state};

/// The digest of the binary that the installer copied.
pub(crate) const COPIED: &str = "copied";
const FILES: &str = "files";
/// The digest of the copy that the installer wrote.
const BACKUP: &str = "backup";
/// What the name of the copy adds to the name of the file, when it is not [`BACKUP_SUFFIX`].
const SUFFIX: &str = "backupSuffix";
const BACKUP_SUFFIX: &str = ".bak";
/// The installer made the file.
const CREATED: &str = "created";
/// The directories that the installer made.
const DIRS: &str = "dirs";
/// The installer recorded which command and plugin files it made. An install of 2.1.0 did not.
const MANAGED: &str = "managed";
/// The version that installed.
const VERSION: &str = "version";
/// The digest of the file after the install.
const INSTALLED: &str = "installed";

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn file_digest(path: &Path) -> Result<String, InstallError> {
    Ok(digest(&std::fs::read(path).map_err(io_error(path))?))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// The path of the copy that the installer wrote, or would write first.
pub(crate) fn backup_path(data: &Path, path: &Path) -> Result<PathBuf, InstallError> {
    let suffix = get(data, path, SUFFIX)?;
    let suffix = suffix.as_ref().and_then(Value::as_str);
    Ok(with_suffix(path, suffix.unwrap_or(BACKUP_SUFFIX)))
}

/// The suffix of the next copy: the copy that the installer wrote before, else the first name that
/// no file has.
fn free_suffix(data: &Path, path: &Path) -> Result<String, InstallError> {
    if backup(data, path)?.is_some() {
        let suffix = get(data, path, SUFFIX)?;
        let suffix = suffix.as_ref().and_then(Value::as_str);
        return Ok(suffix.unwrap_or(BACKUP_SUFFIX).to_owned());
    }
    Ok(new_suffix(path))
}

/// The path of a new copy of a file: the first name that no file has.
pub(crate) fn free_copy(path: &Path) -> PathBuf {
    with_suffix(path, &new_suffix(path))
}

fn new_suffix(path: &Path) -> String {
    let mut suffix = BACKUP_SUFFIX.to_owned();
    let mut number = 1_u32;
    // Not `exists`: a link to nothing is a file of the user too.
    while with_suffix(path, &suffix).symlink_metadata().is_ok() {
        suffix = if number == 1 {
            ".inband.bak".to_owned()
        } else {
            format!(".inband-{number}.bak")
        };
        number += 1;
    }
    suffix
}

fn get(data: &Path, path: &Path, field: &str) -> Result<Option<Value>, InstallError> {
    let state = read_state(data)?;
    Ok(state[FILES][path.display().to_string()].get(field).cloned())
}

fn set(data: &Path, path: &Path, field: &str, value: Option<Value>) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    let name = path.display().to_string();
    if !state[FILES][&name].is_object() {
        if !state[FILES].is_object() {
            state[FILES] = json!({});
        }
        state[FILES][&name] = json!({});
    }
    let file = &mut state[FILES][&name];
    match value {
        Some(value) => file[field] = value,
        None => {
            if let Some(file) = file.as_object_mut() {
                file.shift_remove(field);
            }
        }
    }
    write_state(data, &state)
}

/// Records that the installer makes this file. A link to nothing is the user's: the uninstall must
/// not remove it.
pub(crate) fn created(data: &Path, path: &Path) -> Result<(), InstallError> {
    if path.is_symlink() {
        return Ok(());
    }
    set(data, path, CREATED, Some(json!(true)))
}

/// Returns `true` when the installer made this file.
pub(crate) fn is_created(data: &Path, path: &Path) -> Result<bool, InstallError> {
    Ok(get(data, path, CREATED)?.is_some())
}

/// Writes the copy of a file, and records it. The name is `<file>.bak`, unless a file that InBand
/// did not write has it.
pub(crate) fn write_backup(data: &Path, path: &Path, text: &str) -> Result<(), InstallError> {
    let suffix = free_suffix(data, path)?;
    let copy = with_suffix(path, &suffix);
    if !copy.exists() {
        std::fs::File::create_new(&copy).map_err(io_error(&copy))?;
        // The copy of a private file is private too.
        crate::platform::copy_access(path, &copy).map_err(io_error(&copy))?;
    }
    write_file(&copy, text, None)?;
    let renamed = (suffix != BACKUP_SUFFIX).then(|| json!(suffix));
    set(data, path, SUFFIX, renamed)?;
    set(data, path, BACKUP, Some(json!(digest(text.as_bytes()))))
}

/// Returns the copy that the installer wrote, when it is as the installer wrote it.
pub(crate) fn backup(data: &Path, path: &Path) -> Result<Option<String>, InstallError> {
    let Some(recorded) = get(data, path, BACKUP)? else {
        return Ok(None);
    };
    let copy = backup_path(data, path)?;
    if !copy.is_file() {
        return Ok(None);
    }
    // As bytes: the user can put any file there.
    let bytes = std::fs::read(&copy).map_err(io_error(&copy))?;
    if recorded != digest(&bytes) {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

/// Records the file as it is at the end of the install.
pub(crate) fn installed(data: &Path, path: &Path) -> Result<(), InstallError> {
    set(data, path, INSTALLED, Some(json!(file_digest(path)?)))
}

/// Returns `true` when `text` is the text of the file at the end of the last install.
pub(crate) fn is_as_installed(data: &Path, path: &Path, text: &str) -> Result<bool, InstallError> {
    Ok(get(data, path, INSTALLED)?.is_some_and(|recorded| recorded == digest(text.as_bytes())))
}

/// Makes a directory and its missing parents, and records the ones that did not exist: the
/// uninstall removes only those.
pub(crate) fn create_dir(data: &Path, dir: &Path) -> Result<(), InstallError> {
    let missing: Vec<String> = dir
        .ancestors()
        .take_while(|parent| !parent.as_os_str().is_empty() && parent.symlink_metadata().is_err())
        .map(|parent| parent.display().to_string())
        .collect();
    std::fs::create_dir_all(dir).map_err(io_error(dir))?;
    if missing.is_empty() {
        return Ok(());
    }
    let mut state = read_state(data)?;
    let mut dirs = dir_names(&state);
    dirs.extend(missing);
    dirs.sort();
    dirs.dedup();
    state[DIRS] = json!(dirs);
    write_state(data, &state)
}

fn dir_names(state: &Value) -> Vec<String> {
    state[DIRS]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect()
}

/// Removes the directories that the installer made and that are empty, the deepest first. The ones
/// that stay are the user's now.
pub(crate) fn remove_dirs(data: &Path) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    let mut dirs = dir_names(&state);
    if dirs.is_empty() {
        return Ok(());
    }
    dirs.sort_by_key(|name| std::cmp::Reverse(name.len()));
    for dir in dirs {
        // It fails on a directory with a file of the user, which must stay.
        let _ = std::fs::remove_dir(dir);
    }
    if let Some(object) = state.as_object_mut() {
        object.shift_remove(DIRS);
    }
    write_state(data, &state)
}

/// Returns `true` after an install of 2.1.0: it left a state, but did not record the command and
/// plugin files that it made.
pub(crate) fn is_unrecorded_install(data: &Path) -> Result<bool, InstallError> {
    let state = read_state(data)?;
    let empty = state.as_object().is_none_or(serde_json::Map::is_empty);
    Ok(!empty && state.get(MANAGED).is_none())
}

pub(crate) fn set_recorded(data: &Path) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    state[MANAGED] = json!(true);
    write_state(data, &state)
}

/// Records the version that installed.
pub(crate) fn set_version(data: &Path) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    state[VERSION] = json!(env!("CARGO_PKG_VERSION"));
    write_state(data, &state)
}

/// Returns `true` when the last install was of another version.
pub(crate) fn is_other_version(state: &Value) -> bool {
    state[VERSION]
        .as_str()
        .is_some_and(|version| version != env!("CARGO_PKG_VERSION"))
}

/// Forgets the version, and that the install recorded its files when nothing else is recorded.
pub(crate) fn forget_install(data: &Path) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    let Some(object) = state.as_object_mut() else {
        return Ok(());
    };
    let before = object.len();
    object.shift_remove(VERSION);
    if object.len() == 1 {
        object.shift_remove(MANAGED);
    }
    if object.len() != before {
        write_state(data, &state)?;
    }
    Ok(())
}

/// Returns `true` when the state names this file.
pub(crate) fn is_known(data: &Path, path: &Path) -> Result<bool, InstallError> {
    Ok(read_state(data)?[FILES]
        .get(path.display().to_string())
        .is_some())
}

pub(crate) fn forget_installed(data: &Path, path: &Path) -> Result<(), InstallError> {
    if get(data, path, INSTALLED)?.is_some() {
        set(data, path, INSTALLED, None)?;
    }
    Ok(())
}

/// Forgets a file, or with `None` the copied binary.
pub(crate) fn forget(data: &Path, path: Option<&Path>) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    let Some(object) = state.as_object_mut() else {
        return Ok(());
    };
    let before = object.clone();
    if let Some(path) = path {
        if let Some(files) = object.get_mut(FILES).and_then(Value::as_object_mut) {
            files.shift_remove(&path.display().to_string());
            if files.is_empty() {
                object.shift_remove(FILES);
            }
        }
    } else {
        object.shift_remove(COPIED);
    }
    if *object == before {
        return Ok(());
    }
    write_state(data, &state)
}
