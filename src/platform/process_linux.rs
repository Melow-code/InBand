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

/// The command lines of the processes that this user can read.
pub(super) fn command_lines() -> Vec<Vec<String>> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(|id: u32| {
            let bytes = std::fs::read(format!("/proc/{id}/cmdline")).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let text = text.strip_suffix('\0').unwrap_or(&text);
            Some(text.split('\0').map(str::to_owned).collect())
        })
        .collect()
}

pub(super) fn exists(id: u32) -> bool {
    std::path::Path::new(&format!("/proc/{id}")).exists()
}
