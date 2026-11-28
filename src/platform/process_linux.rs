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
