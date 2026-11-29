//! The work behind the window: the installer of Inno Setup, or the installed InBand.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::Value;

use crate::model::EXIT_BUSY;
use crate::texts::Language;
use crate::workdir::{Program, WorkDir};

/// The installer, or nothing in the window of an installed InBand.
const EMBEDDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/engine.bin"));
const EVENTS_POLL: Duration = Duration::from_millis(60);
/// No console and no window for a program that this one starts.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The switches that make Inno Setup work without any window.
const SILENT: [&str; 4] = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"];

/// What the worker tells the window.
#[derive(Debug)]
pub enum Message {
    Event(Value),
    /// The program ended, with its exit code.
    Ended(Option<i32>),
}

#[must_use]
pub fn is_embedded() -> bool {
    !EMBEDDED.is_empty()
}

/// The installer, in a directory of this run.
fn engine(dir: &WorkDir) -> std::io::Result<Program> {
    dir.program("InBand-Engine.exe", EMBEDDED)
}

/// Returns a command that opens no console.
#[must_use]
pub fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

/// Runs the installer with the switches of the caller, such as `/VERYSILENT`, and gives its exit
/// code. Without a switch, it shows its own pages: the way when the window cannot open.
///
/// # Errors
///
/// Returns an error when the installer cannot start.
pub fn pass_through(args: &[String]) -> std::io::Result<i32> {
    let dir = WorkDir::new()?;
    let engine = engine(&dir)?;
    let status = command(&engine.path).args(args).status()?;
    Ok(status.code().unwrap_or(1))
}

/// The files of a run, for the "Details" of the window.
#[derive(Debug, Clone)]
pub struct Logs {
    pub log: PathBuf,
}

impl Logs {
    #[must_use]
    pub fn new() -> Self {
        Self {
            log: std::env::temp_dir().join("InBand Setup.txt"),
        }
    }
}

/// Starts the install in a thread. `installed` is the directory of InBand, in the window of an
/// installed InBand.
#[must_use]
pub fn install(language: Language, installed: Option<PathBuf>, logs: &Logs) -> Receiver<Message> {
    let (sender, receiver) = channel();
    let log = logs.log.clone();
    std::thread::spawn(move || {
        let code = run_install(language, installed.as_deref(), &log, &sender);
        // The window can be closed.
        let _ = sender.send(Message::Ended(code));
    });
    receiver
}

fn run_install(
    language: Language,
    installed: Option<&Path>,
    log: &Path,
    sender: &Sender<Message>,
) -> Option<i32> {
    let dir = WorkDir::new().ok()?;
    let events = dir.path().join("events.jsonl");
    std::fs::write(&events, "").ok()?;
    // Held until the installer ends.
    let engine = match installed {
        Some(_) => None,
        None => Some(engine(&dir).ok()?),
    };
    let mut command = if let (Some(installed), None) = (installed, &engine) {
        let binary = installed.join("inband.exe");
        let mut command = command(&binary);
        command.args(["install", "--binary"]).arg(&binary);
        command.arg("--events").arg(&events);
        if let Ok(file) = std::fs::File::create(log)
            && let Ok(copy) = file.try_clone()
        {
            command.stdout(file).stderr(copy);
        }
        command
    } else {
        let mut command = command(&engine.as_ref()?.path);
        command.args(SILENT);
        command.arg(format!("/LANG={}", language.inno()));
        command.arg(format!("/LOG={}", log.display()));
        command.arg(format!("/EVENTS={}", events.display()));
        command
    };
    let child = command.spawn().ok()?;
    follow(child, &events, sender)
}

/// Sends the lines of the events file as they come, until the program ends.
fn follow(mut child: Child, events: &Path, sender: &Sender<Message>) -> Option<i32> {
    let mut reader = Lines::default();
    loop {
        let ended = child.try_wait().ok()?;
        for event in reader.read(events) {
            let _ = sender.send(Message::Event(event));
        }
        if let Some(status) = ended {
            return status.code();
        }
        std::thread::sleep(EVENTS_POLL);
    }
}

/// Reads the complete lines that a file got since the last read.
#[derive(Default)]
struct Lines {
    offset: u64,
}

impl Lines {
    fn read(&mut self, path: &Path) -> Vec<Value> {
        let mut text = Vec::new();
        let read = std::fs::File::open(path).and_then(|mut file| {
            file.seek(SeekFrom::Start(self.offset))?;
            file.read_to_end(&mut text)
        });
        let Some(end) = read
            .ok()
            .and_then(|_| text.iter().rposition(|byte| *byte == b'\n'))
        else {
            return Vec::new();
        };
        self.offset += u64::try_from(end + 1).unwrap_or(0);
        String::from_utf8_lossy(&text[..end])
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

/// Starts the uninstaller of `installed` in a thread.
#[must_use]
pub fn uninstall(installed: &Path, purge: bool, logs: &Logs) -> Receiver<Message> {
    let (sender, receiver) = channel();
    let program = installed.join("unins000.exe");
    let log = logs.log.clone();
    std::thread::spawn(move || {
        let mut command = command(&program);
        command.args(&SILENT[..3]);
        command.arg(format!("/LOG={}", log.display()));
        if purge {
            command.arg("/PURGE=1");
        }
        let code = command.status().ok().and_then(|status| status.code());
        // It ends before the copy of itself that works: its program goes last.
        let code = match code {
            Some(0) => {
                for _ in 0..240 {
                    if !program.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                Some(i32::from(program.exists()))
            }
            _ if is_in_use(&log) => Some(EXIT_BUSY[0]),
            code => code,
        };
        let _ = sender.send(Message::Ended(code));
    });
    receiver
}

/// Returns `true` when the log of an uninstall says that a program holds a file of InBand. Any other
/// cause is in the log only: to close the agents would not help.
fn is_in_use(log: &Path) -> bool {
    std::fs::read(log).is_ok_and(|bytes| {
        let text = String::from_utf8_lossy(&bytes);
        text.contains("InBand is in use") || text.contains("is in use by process")
    })
}

/// The agents of this PC.
#[must_use]
pub fn found() -> Value {
    let env = inband::platform::process_env();
    let home = env.get("HOME").cloned().unwrap_or_default();
    let runner = inband::install::SystemRunner::from_env(&env);
    inband::agents::found(Path::new(&home), &env, &runner)
}

/// The path of a program of Windows: without it, a program with this name beside ours would run.
#[must_use]
pub fn system_program(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").filter(|root| !root.is_empty());
    root.map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("System32")
        .join(name)
}

/// Opens the details in the text editor of Windows.
pub fn open_details(logs: &Logs) {
    if !logs.log.exists() {
        let _ = std::fs::write(&logs.log, "");
    }
    // A missing editor changes nothing for the install.
    let _ = Command::new(system_program("notepad.exe"))
        .arg(&logs.log)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn the_programs_of_windows_have_their_full_path() {
        let path = system_program("notepad.exe");
        assert!(path.components().count() > 2 && path.ends_with("System32/notepad.exe"));
    }

    #[test]
    fn only_a_file_in_use_asks_to_close_the_agents() {
        let path = std::env::temp_dir().join(format!("inband-in-use-{}", std::process::id()));
        for (text, in_use) in [
            (
                "inband uninstall\r\n  FAILED: C:\\x\\inband.exe is in use by process 7: close",
                true,
            ),
            ("\u{feff}2026 InBand is in use", true),
            ("  FAILED: C:\\x\\settings.json is not valid JSON", false),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(is_in_use(&path), in_use, "{text}");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(!is_in_use(&path));
    }

    #[test]
    fn only_complete_lines_are_events() {
        let path = std::env::temp_dir().join(format!("inband-lines-{}", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        let mut lines = Lines::default();
        write!(file, "{{\"event\":\"a\"}}\n{{\"eve").unwrap();
        assert_eq!(lines.read(&path).len(), 1);
        assert_eq!(lines.read(&path), [] as [Value; 0]);
        write!(file, "nt\":\"b\"}}\r\nnot json\n").unwrap();
        let events = lines.read(&path);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "b");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(lines.read(&path), [] as [Value; 0]);
    }
}
