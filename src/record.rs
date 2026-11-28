//! What `inband install` did to the files of the user, so that `inband uninstall` gives them back.
//!
//! The record is in the install state of the data directory (see [`crate::service::read_state`]).
//! It holds no text of a file: only digests, so a copy or a binary that changed after the install
//! is the user's and stays.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::install::{InstallError, io_error, read_optional, write_file};
use crate::service::{read_state, write_state};

/// The digest of the binary that the installer copied.
pub(crate) const COPIED: &str = "copied";
const FILES: &str = "files";
/// The digest of the `.bak` copy that the installer wrote.
const BACKUP: &str = "backup";
/// The installer made the file.
const CREATED: &str = "created";
/// The digest of the file after the install.
const INSTALLED: &str = "installed";

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn file_digest(path: &Path) -> Result<String, InstallError> {
    Ok(digest(&std::fs::read(path).map_err(io_error(path))?))
}

pub(crate) fn backup_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", path.display()))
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

/// Records that the installer makes this file.
pub(crate) fn created(data: &Path, path: &Path) -> Result<(), InstallError> {
    set(data, path, CREATED, Some(json!(true)))
}

/// Returns `true` when the installer made this file.
pub(crate) fn is_created(data: &Path, path: &Path) -> Result<bool, InstallError> {
    Ok(get(data, path, CREATED)?.is_some())
}

/// Writes the `.bak` copy of a file, and records it.
pub(crate) fn write_backup(data: &Path, path: &Path, text: &str) -> Result<(), InstallError> {
    let copy = backup_path(path);
    if !copy.exists() {
        // The copy of a private file is private too.
        std::fs::write(&copy, "").map_err(io_error(&copy))?;
        crate::platform::copy_access(path, &copy).map_err(io_error(&copy))?;
    }
    write_file(&copy, text, None)?;
    set(data, path, BACKUP, Some(json!(digest(text.as_bytes()))))
}

/// Returns the `.bak` copy that the installer wrote, when it is as the installer wrote it.
pub(crate) fn backup(data: &Path, path: &Path) -> Result<Option<String>, InstallError> {
    let Some(recorded) = get(data, path, BACKUP)? else {
        return Ok(None);
    };
    Ok(read_optional(&backup_path(path))?.filter(|text| recorded == digest(text.as_bytes())))
}

/// Returns `true` when a `.bak` copy would overwrite no file of the user.
pub(crate) fn backup_is_free(data: &Path, path: &Path) -> Result<bool, InstallError> {
    Ok(!backup_path(path).exists() || backup(data, path)?.is_some())
}

/// Records the file as it is at the end of the install.
pub(crate) fn installed(data: &Path, path: &Path) -> Result<(), InstallError> {
    set(data, path, INSTALLED, Some(json!(file_digest(path)?)))
}

/// Returns `true` when `text` is the text of the file at the end of the last install.
pub(crate) fn is_as_installed(data: &Path, path: &Path, text: &str) -> Result<bool, InstallError> {
    Ok(get(data, path, INSTALLED)?.is_some_and(|recorded| recorded == digest(text.as_bytes())))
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
