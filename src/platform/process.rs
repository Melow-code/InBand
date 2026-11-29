//! The processes of Windows and macOS.

use std::ffi::OsString;
use std::path::PathBuf;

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

/// The process that started a process.
pub(super) fn parent(id: u32) -> Option<u32> {
    let id = Pid::from_u32(id);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system.process(id)?.parent().map(Pid::as_u32)
}

/// The command lines of the processes of this user. A process that hides its command
/// line gives its program only.
pub(super) fn command_lines() -> Vec<Vec<String>> {
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_user(UpdateKind::Always),
    );
    let own = sysinfo::get_current_pid()
        .ok()
        .and_then(|id| system.process(id)?.user_id().cloned());
    system
        .processes()
        .values()
        .filter(|process| own.is_some() && process.user_id() == own.as_ref())
        .map(|process| {
            let mut args: Vec<String> = process
                .cmd()
                .iter()
                .map(|item| item.to_string_lossy().into_owned())
                .collect();
            let exe = process.exe().map(|exe| exe.display().to_string());
            match (args.first_mut(), exe) {
                // On Windows the command line can have only the name of the program.
                (Some(program), Some(exe)) if cfg!(windows) => *program = exe,
                (None, Some(exe)) => args.push(exe),
                _ => {}
            }
            args
        })
        .collect()
}

/// The programs that this user runs, as the system names them, with their command lines.
pub(super) fn programs() -> Vec<(PathBuf, Vec<String>)> {
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_user(UpdateKind::Always),
    );
    let own = sysinfo::get_current_pid()
        .ok()
        .and_then(|id| system.process(id)?.user_id().cloned());
    system
        .processes()
        .values()
        .filter(|process| own.is_some() && process.user_id() == own.as_ref())
        .filter_map(|process| {
            let args = process.cmd().iter();
            let args = args.map(|item| item.to_string_lossy().into_owned());
            Some((process.exe()?.to_owned(), args.collect()))
        })
        .collect()
}

pub(super) fn exists(id: u32) -> bool {
    let id = Pid::from_u32(id);
    System::new().is_ok_and(|mut system| {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[id]),
            true,
            ProcessRefreshKind::nothing(),
        );
        system.process(id).is_some()
    })
}
