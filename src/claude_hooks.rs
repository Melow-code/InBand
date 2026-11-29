//! The hooks of InBand for Claude Code, in the form that the installed Claude Code runs.

use std::path::Path;

use serde_json::{Value, json};

use crate::platform::{self, System};

/// The first version with the exec form of a hook (`args`), without a shell.
const EXEC_FORM: Version = (2, 1, 139);
/// The first version that the waiting hook is for. Before, a hook with `asyncRewake` whose program is
/// gone woke the session again and again (2.1.287 and 2.1.290 of its change log).
const WAITING_HOOK: Version = (2, 1, 290);
/// The longest wait of a hook for mail, in seconds. The wait ends earlier, with its session.
const WAIT_TIMEOUT: u64 = 86_400;

type Version = (u32, u32, u32);

/// How a hook names its program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    /// In quotes, for a Unix shell and for Git Bash.
    Quoted,
    /// Without quotes: a command in Git Bash and in PowerShell. In PowerShell, a path in quotes is a
    /// text and not a command.
    Plain,
    /// The exec form.
    Exec,
}

/// The form of the hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Form {
    command: Command,
    /// With the hook that waits for mail and wakes the idle session.
    pub(crate) waits: bool,
}

/// What the form depends on.
pub(crate) struct Client<'a> {
    pub system: System,
    /// The answer of `claude --version`, when its program is on this machine.
    pub version: Option<&'a str>,
    /// Git Bash is on this machine.
    pub git_bash: bool,
}

impl Form {
    /// Returns the form that this Claude Code runs. Without a known version, it is a current one:
    /// Claude Code updates itself.
    ///
    /// # Errors
    ///
    /// Returns the reason when no form runs.
    pub(crate) fn choose(binary: &Path, client: &Client<'_>) -> Result<Self, String> {
        let version = client.version.and_then(parse_version);
        let has = |first: Version| version.is_none_or(|version| version >= first);
        let plain = slashes(binary)
            .chars()
            .all(|c| c.is_alphanumeric() || ":/._-~".contains(c));
        let command = if client.system == System::Unix {
            Command::Quoted
        } else if plain {
            Command::Plain
        } else if has(EXEC_FORM) {
            Command::Exec
        } else if client.git_bash {
            Command::Quoted
        } else {
            return Err(format!(
                "Claude Code {} is too old for this PC: update it, then try again",
                client.version.unwrap_or_default().trim()
            ));
        };
        Ok(Self {
            command,
            waits: has(WAITING_HOOK),
        })
    }

    /// The events, and the hook that the installer writes for each.
    pub(crate) fn events(self, binary: &Path) -> Vec<(&'static str, Value)> {
        let mut events = vec![
            ("SessionStart", self.hook(binary, "claude", 10)),
            ("UserPromptSubmit", self.hook(binary, "claude", 10)),
            ("PostToolUse", self.hook(binary, "claude", 5)),
        ];
        if self.waits {
            // They run in the background, see `waiter`. The one of `Stop` has no argument of its own:
            // an older InBand would end with code 2 on it, which wakes the session again and again.
            let wait = |client: &str| {
                let mut wait = self.hook(binary, client, WAIT_TIMEOUT);
                wait["async"] = json!(true);
                wait["asyncRewake"] = json!(true);
                wait
            };
            events.push(("Stop", wait("claude")));
            // A resumed session waits before its first turn. Claude Code runs it once.
            events.push(("SessionStart", wait("claude-wait")));
        }
        events.push(("SessionEnd", self.hook(binary, "claude", 5)));
        events
    }

    fn hook(self, binary: &Path, client: &str, timeout: u64) -> Value {
        let mut hook = json!({ "type": "command" });
        match self.command {
            Command::Quoted => {
                hook["command"] = json!(format!("{} hook {client}", platform::shell_quote(binary)));
            }
            Command::Plain => hook["command"] = json!(format!("{} hook {client}", slashes(binary))),
            Command::Exec => {
                hook["command"] = json!(slashes(binary));
                hook["args"] = json!(["hook", client]);
            }
        }
        hook["timeout"] = json!(timeout);
        hook
    }
}

fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// Reads `2.1.332 (Claude Code)`.
fn parse_version(text: &str) -> Option<Version> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let mut numbers = text[start..]
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?
        .split('.')
        .map(|number| number.parse().ok());
    Some((numbers.next()??, numbers.next()??, numbers.next()??))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(path: &str, version: Option<&str>, git_bash: bool) -> Result<Form, String> {
        let client = Client {
            system: System::Windows,
            version,
            git_bash,
        };
        Form::choose(Path::new(path), &client)
    }

    #[test]
    fn versions_are_read() {
        assert_eq!(parse_version("2.1.332 (Claude Code)\n"), Some((2, 1, 332)));
        assert_eq!(parse_version("v2.1.9-beta"), Some((2, 1, 9)));
        assert_eq!(parse_version("2.1"), None);
        assert_eq!(parse_version("no"), None);
        assert!((2, 1, 139) > (2, 1, 99) && (3, 0, 0) > (2, 1, 290));
    }

    /// The hook runs in Git Bash and in PowerShell: a path without quotes is a command in both, and
    /// the exec form needs no shell.
    #[test]
    fn a_hook_on_windows_needs_no_shell_quotes() {
        let path = r"C:\Users\Zoé\inband.exe";
        for version in [None, Some("2.1.0"), Some("2.1.332")] {
            let hook = form(path, version, false)
                .unwrap()
                .hook(Path::new(path), "claude", 1);
            assert_eq!(hook["command"], "C:/Users/Zoé/inband.exe hook claude");
            assert!(hook.get("args").is_none());
        }
        let path = r"C:\Users\A B\inband.exe";
        for version in [None, Some("2.1.139"), Some("2.1.332")] {
            let hook = form(path, version, false)
                .unwrap()
                .hook(Path::new(path), "claude", 1);
            assert_eq!(hook["command"], "C:/Users/A B/inband.exe");
            assert_eq!(hook["args"], json!(["hook", "claude"]));
        }
    }

    /// Before the exec form, a path with a space runs in Git Bash only.
    #[test]
    fn an_old_claude_code_gets_the_form_that_it_runs_or_a_reason() {
        let path = r"C:\Users\A B\inband.exe";
        assert_eq!(
            form(path, Some("2.1.138"), true).unwrap().command,
            Command::Quoted
        );
        let reason = form(path, Some("2.1.138 (Claude Code)\n"), false).unwrap_err();
        assert!(
            reason.contains("2.1.138") && reason.contains("update it"),
            "{reason}"
        );
    }

    #[test]
    fn the_waiting_hook_is_for_the_versions_that_are_safe_with_it() {
        let path = Path::new("/b/inband");
        for (version, waits) in [
            (None, true),
            (Some("2.1.289"), false),
            (Some("2.1.290"), true),
            (Some("2.1.332 (Claude Code)"), true),
        ] {
            let client = Client {
                system: System::Unix,
                version,
                git_bash: false,
            };
            let form = Form::choose(path, &client).unwrap();
            let stop = form.events(path).iter().any(|(event, _)| *event == "Stop");
            assert_eq!((form.waits, stop), (waits, waits), "{version:?}");
            let start = form.events(path);
            let start = start.iter().filter(|(event, hook)| {
                *event == "SessionStart" && hook["asyncRewake"] == json!(true)
            });
            assert_eq!(start.count(), usize::from(waits), "{version:?}");
        }
    }
}
