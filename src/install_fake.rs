//! A [`Runner`] for the tests: it finds only the programs that the test gives, keeps each command,
//! and gives the replies that the test sets.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::Runner;
use crate::platform::ProcessInfo;

pub(crate) struct FakeRunner {
    programs: BTreeSet<&'static str>,
    calls: RefCell<Vec<String>>,
    /// The first reply whose text is in the command line answers it. Without one: success, no
    /// output.
    replies: RefCell<Vec<(String, bool, String)>>,
    /// Replies that answer one command only, before the others.
    once: RefCell<Vec<(String, String)>>,
    /// The checks of a port that find it free, before the busy ones.
    free_port: std::cell::Cell<u32>,
    /// The checks of a port that find a program on it.
    busy_port: std::cell::Cell<u32>,
    processes: RefCell<Vec<(u32, ProcessInfo)>>,
}

impl FakeRunner {
    pub(crate) fn new(programs: &[&'static str]) -> Self {
        Self {
            programs: programs.iter().copied().collect(),
            calls: RefCell::new(Vec::new()),
            replies: RefCell::new(Vec::new()),
            once: RefCell::new(Vec::new()),
            free_port: std::cell::Cell::new(0),
            busy_port: std::cell::Cell::new(0),
            processes: RefCell::new(Vec::new()),
        }
    }

    /// Answers the commands that contain `part`.
    pub(crate) fn reply(&self, part: &str, ok: bool, output: &str) {
        self.replies
            .borrow_mut()
            .push((part.to_owned(), ok, output.to_owned()));
    }

    /// Answers one command that contains `part`, with success.
    pub(crate) fn reply_once(&self, part: &str, output: &str) {
        self.once
            .borrow_mut()
            .push((part.to_owned(), output.to_owned()));
    }

    /// The next `checks` of a port find a program on it.
    pub(crate) fn busy_port(&self, checks: u32) {
        self.busy_port.set(checks);
    }

    /// The next `free` checks of a port find nothing, then `checks` find a program on it.
    pub(crate) fn busy_port_after(&self, free: u32, checks: u32) {
        self.free_port.set(free);
        self.busy_port.set(checks);
    }

    /// A process with this command line and these variables.
    pub(crate) fn process(&self, id: u32, args: &[&str], env: &[(&str, &str)]) {
        let owned = |text: &&str| (*text).to_owned();
        let info = ProcessInfo {
            args: args.iter().map(owned).collect(),
            env: env
                .iter()
                .map(|(name, value)| (owned(name), owned(value)))
                .collect(),
        };
        self.processes.borrow_mut().push((id, info));
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl Runner for FakeRunner {
    fn find(&self, program: &str) -> Option<PathBuf> {
        self.programs
            .contains(program)
            .then(|| PathBuf::from(format!("/usr/bin/{program}")))
    }

    fn run(&self, program: &Path, args: &[&str]) -> (bool, String) {
        let line = command_line(program, args);
        self.calls.borrow_mut().push(line.clone());
        {
            let mut once = self.once.borrow_mut();
            if let Some(index) = once
                .iter()
                .position(|(part, _)| line.contains(part.as_str()))
            {
                return (true, once.remove(index).1);
            }
        }
        self.replies
            .borrow()
            .iter()
            .find(|(part, _, _)| line.contains(part.as_str()))
            .map_or((true, String::new()), |(_, ok, output)| {
                (*ok, output.clone())
            })
    }

    fn spawn(&self, program: &Path, args: &[&str]) -> bool {
        let line = command_line(program, args);
        self.calls.borrow_mut().push(format!("spawn {line}"));
        true
    }

    fn port_in_use(&self, _port: u16) -> bool {
        let free = self.free_port.get();
        if free > 0 {
            self.free_port.set(free - 1);
            return false;
        }
        let left = self.busy_port.get();
        self.busy_port.set(left.saturating_sub(1));
        left > 0
    }

    fn process(&self, id: u32) -> Option<ProcessInfo> {
        let processes = self.processes.borrow();
        let found = processes.iter().find(|(process, _)| *process == id);
        found.map(|(_, info)| info.clone())
    }
}

/// The command line, with the script of `-EncodedCommand` decoded, so a test can read it.
fn command_line(program: &Path, args: &[&str]) -> String {
    let mut words = vec![program.display().to_string()];
    let mut encoded = false;
    for arg in args {
        if encoded {
            words.push(decode_command(arg));
        } else {
            words.push((*arg).to_owned());
        }
        encoded = *arg == "-EncodedCommand";
    }
    words.join(" ")
}

/// Decodes base64, then UTF-16LE.
pub(crate) fn decode_command(text: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut count = 0;
    let mut bytes = Vec::new();
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        let value = ALPHABET.iter().position(|c| *c == byte).unwrap();
        bits = (bits << 6) | u32::try_from(value).unwrap();
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push(u8::try_from((bits >> count) & 0xff).unwrap());
        }
    }
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}
