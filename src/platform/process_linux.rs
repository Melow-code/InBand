//! The processes of Linux.

/// The command line and the environment of a process.
pub(super) fn read(id: u32) -> Option<(Vec<String>, Vec<String>)> {
    let list = |file: &str| {
        let bytes = std::fs::read(format!("/proc/{id}/{file}")).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_suffix('\0').unwrap_or(&text);
        Some(text.split('\0').map(str::to_owned).collect())
    };
    Some((list("cmdline")?, list("environ")?))
}

/// The process that started a process.
pub(super) fn parent(id: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
    // The name of the program is between parentheses, and can have some.
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The command lines of the processes of this user.
pub(super) fn command_lines() -> Vec<Vec<String>> {
    use std::os::unix::fs::MetadataExt as _;
    let owner = |path: &str| std::fs::metadata(path).map(|meta| meta.uid()).ok();
    let own = owner("/proc/self");
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|id: &u32| own.is_some() && owner(&format!("/proc/{id}")) == own)
        .filter_map(|id| {
            let bytes = std::fs::read(format!("/proc/{id}/cmdline")).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let text = text.strip_suffix('\0').unwrap_or(&text);
            Some(text.split('\0').map(str::to_owned).collect())
        })
        .collect()
}

/// Codex has no desktop application on Linux.
pub(super) fn programs() -> Vec<(std::path::PathBuf, Vec<String>)> {
    Vec::new()
}

pub(super) fn exists(id: u32) -> bool {
    std::path::Path::new(&format!("/proc/{id}")).exists()
}
