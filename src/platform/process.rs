//! The processes of Windows and macOS.

use std::ffi::OsString;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// The command line and the environment of a process.
pub(super) fn read(id: u32) -> Option<(Vec<String>, Vec<String>)> {
    let id = Pid::from_u32(id);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_environ(UpdateKind::Always),
    );
    let process = system.process(id)?;
    let text = |list: &[OsString]| {
        list.iter()
            .map(|item| item.to_string_lossy().into_owned())
            .collect()
    };
    Some((text(process.cmd()), text(process.environ())))
}
