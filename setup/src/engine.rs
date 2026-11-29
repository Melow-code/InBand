//! The work behind the window: the installer of Inno Setup, or the installed InBand.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::Value;

use crate::texts::Language;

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

/// A temporary directory of this process, removed at the end.
pub struct WorkDir(PathBuf);

impl WorkDir {
    /// # Errors
    ///
    /// Returns an error when the directory cannot be made.
    pub fn new() -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("InBand-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn engine(&self) -> std::io::Result<PathBuf> {
        let path = self.0.join("InBand-Engine.exe");
        if !path.exists() {
            std::fs::write(&path, EMBEDDED)?;
        }
        Ok(path)
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        // A file that a scanner still holds stays in the temporary directory of the user.
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    let status = command(&dir.engine()?).args(args).status()?;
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
    let events = dir.0.join("events.jsonl");
    std::fs::write(&events, "").ok()?;
    let mut command = if let Some(installed) = installed {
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
        let mut command = command(&dir.engine().ok()?);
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
            code => code,
        };
        let _ = sender.send(Message::Ended(code));
    });
    receiver
}

/// The agents of this PC.
#[must_use]
pub fn found() -> Value {
    let env = inband::platform::process_env();
    let home = env.get("HOME").cloned().unwrap_or_default();
    let runner = inband::install::SystemRunner::from_env(&env);
    inband::agents::found(Path::new(&home), &env, &runner)
}

/// Opens the details in the text editor of Windows.
pub fn open_details(logs: &Logs) {
    if !logs.log.exists() {
        let _ = std::fs::write(&logs.log, "");
    }
    // A missing editor changes nothing for the install.
    let _ = Command::new("notepad.exe").arg(&logs.log).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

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
