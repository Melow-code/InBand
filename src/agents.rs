//! The agents that `inband install` connects, and their real state after it.
//!
//! The state comes from the files that the agent reads, after the install wrote them, never from
//! what the install tried. The Windows setup and other programs receive it as JSON, one event on
//! each line:
//!
//! - `{"event":"agent-start","agent":"codex"}`: the work on an agent starts;
//! - `{"event":"agent","agent":"codex","state":"confirm",...}`: it ended, see [`AgentReport`];
//! - `{"event":"daemon-start"}`: the daemon starts;
//! - `{"event":"result","ok":true,...}`: the end, with all the agents and the daemon.

use std::path::Path;
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::assets::ClientDirs;
use crate::claude_hooks::{self, Form};
use crate::codex_config;
use crate::config::EnvMap;
use crate::install::{
    InstallError, Report, Runner, client_present, codex_error, codex_events, data_dir,
    install_claude, install_codex, install_opencode, read_json, read_optional,
};
use crate::platform;

/// Receives the events of an install.
pub type EventSink = Box<dyn Fn(&Value)>;

/// An agent client that InBand connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Opencode,
}

impl Agent {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Opencode];

    /// The name of its program, and its id in the JSON.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Opencode => "OpenCode",
        }
    }

    /// The package of the client on npm: its program is then `node`.
    fn package(self) -> &'static str {
        match self {
            Self::Claude => "@anthropic-ai/claude-code",
            Self::Codex => "@openai/codex",
            Self::Opencode => "opencode-ai",
        }
    }

    fn directory(self, dirs: &ClientDirs) -> std::path::PathBuf {
        match self {
            Self::Claude => dirs.claude.clone(),
            Self::Codex => dirs.codex.clone(),
            Self::Opencode => dirs.opencode(),
        }
    }

    /// Returns `true` when this machine has the agent.
    #[must_use]
    pub fn is_present(self, dirs: &ClientDirs, runner: &dyn Runner) -> bool {
        client_present(&self.directory(dirs), self.id(), runner)
    }

    /// Returns `true` for the command line of a process of this agent. The Claude desktop
    /// application, which is not Claude Code, also has the name `claude`.
    #[must_use]
    pub fn is_process(self, args: &[String]) -> bool {
        let Some(program) = args.first() else {
            return false;
        };
        let program = program.replace('\\', "/").to_lowercase();
        let name = program.rsplit('/').next().unwrap_or(&program);
        let desktop = ["anthropicclaude", "windowsapps", "claude.app"]
            .iter()
            .any(|part| program.contains(part));
        (name.trim_end_matches(".exe") == self.id() && !(self == Self::Claude && desktop))
            || args
                .iter()
                .skip(1)
                .any(|arg| arg.replace('\\', "/").contains(self.package()))
    }
}

/// The state of an agent after an install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    /// This machine does not have it.
    Absent,
    /// Connected.
    Ready,
    /// Connected, and the user must accept the hooks of InBand in the agent.
    Confirm,
    /// Connected, and the user turned InBand off in the settings of the agent.
    Off,
    /// Not connected.
    Failed,
}

impl AgentState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Ready => "ready",
            Self::Confirm => "confirm",
            Self::Off => "off",
            Self::Failed => "failed",
        }
    }
}

/// What an install did with one agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentReport {
    pub agent: Agent,
    pub state: AgentState,
    /// It runs with the settings of before: the user must close it and open it again.
    pub reopen: bool,
    /// Why it failed.
    pub detail: Option<String>,
}

impl AgentReport {
    /// The JSON of the agent.
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "agent": self.agent.id(),
            "name": self.agent.name(),
            "state": self.state.as_str(),
            "reopen": self.reopen,
            "detail": self.detail,
        })
    }

    pub(crate) fn event(&self) -> Value {
        let mut event = json!({ "event": "agent" });
        if let (Some(event), Value::Object(fields)) = (event.as_object_mut(), self.json()) {
            event.extend(fields);
        }
        event
    }
}

/// What the install of one agent needs.
pub(crate) struct Setup<'a> {
    pub home: &'a Path,
    pub env: &'a EnvMap,
    pub dirs: &'a ClientDirs,
    pub data: &'a Path,
    /// The installed binary first, then the one of the previous install.
    pub binaries: &'a [std::path::PathBuf],
    pub runner: &'a dyn Runner,
    /// See [`Setup::claude_form`].
    pub form: std::cell::OnceCell<Result<Form, String>>,
}

impl Setup<'_> {
    /// The form of the hooks that the Claude Code of this machine runs.
    ///
    /// # Errors
    ///
    /// Returns an error when it runs none.
    pub(crate) fn claude_form(&self) -> Result<Form, InstallError> {
        let form = self.form.get_or_init(|| {
            let version = self
                .runner
                .find(Agent::Claude.id())
                .map(|program| self.runner.run(&program, &["--version"]))
                .filter(|(ok, _)| *ok)
                .map(|(_, text)| text);
            let client = claude_hooks::Client {
                system: platform::SYSTEM,
                version: version.as_deref(),
                git_bash: self.has_git_bash(),
            };
            Form::choose(&self.dirs.binary, &client)
        });
        form.clone().map_err(InstallError::Invalid)
    }

    /// Claude Code finds Git Bash by `git`, by a variable, or in its usual place.
    fn has_git_bash(&self) -> bool {
        let variable = |name: &str| self.env.get(name).filter(|value| !value.is_empty());
        self.runner.find("git").is_some()
            || variable("CLAUDE_CODE_GIT_BASH_PATH").is_some()
            || variable("ProgramFiles")
                .is_some_and(|dir| Path::new(dir).join(r"Git\bin\bash.exe").is_file())
    }

    /// Connects one agent, and checks the result. `updated`: another version of InBand was
    /// installed, so a session that runs has the old one.
    pub(crate) fn agent(&self, agent: Agent, updated: bool, report: &mut Report) -> AgentReport {
        let mut done = AgentReport {
            agent,
            state: AgentState::Absent,
            reopen: false,
            detail: None,
        };
        report.step(agent.name());
        if !agent.is_present(self.dirs, self.runner) {
            report.say("not found, skipped");
            return done;
        }
        report.event(&json!({ "event": "agent-start", "agent": agent.id() }));
        let result = match agent {
            Agent::Claude => install_claude(self, report),
            Agent::Codex => install_codex(self, report),
            Agent::Opencode => install_opencode(self, report),
        };
        let checked = result.and_then(|changed| match agent {
            Agent::Claude => self.check_claude().map(|()| (changed, AgentState::Ready)),
            Agent::Codex => Ok((changed, self.check_codex(changed)?)),
            Agent::Opencode => self.check_opencode().map(|()| (changed, AgentState::Ready)),
        });
        match checked {
            Ok((changed, state)) => {
                if state == AgentState::Off {
                    report.todo.push(format!(
                        "You turned InBand off in {}: it stays off until you turn it on there",
                        agent.name()
                    ));
                }
                done.state = state;
                // OpenCode 2 loads a changed plugin itself.
                done.reopen = (changed || updated)
                    && self.runner.is_running(agent)
                    && !(agent == Agent::Opencode && self.is_opencode_2());
            }
            Err(error) => {
                done.state = AgentState::Failed;
                done.detail = Some(error.to_string());
                report.fail(error.to_string());
            }
        }
        done
    }

    /// Returns `true` for `OpenCode` 2 or later.
    pub(crate) fn is_opencode_2(&self) -> bool {
        self.runner
            .find(Agent::Opencode.id())
            .map(|program| self.runner.run(&program, &["--version"]))
            .is_some_and(|(ok, text)| ok && opencode_major(&text).is_some_and(|major| major >= 2))
    }

    fn check_claude(&self) -> Result<(), InstallError> {
        let path = self.dirs.claude.join("settings.json");
        let (_, settings) = read_json(&path)?;
        let events = self.claude_form()?.events(&self.dirs.binary);
        check_hooks(&path, &settings, events)?;
        let path = claude_config(self.home, self.env);
        let (_, config) = read_json(&path)?;
        if is_claude_server(&config["mcpServers"]["inband"], &self.dirs.binary) {
            Ok(())
        } else {
            Err(not_there("MCP server inband", &path))
        }
    }

    /// Codex runs a new or changed hook only after the user accepts it. A session that a hook of
    /// Codex registered after the last change proves that the user did.
    fn check_codex(&self, changed: bool) -> Result<AgentState, InstallError> {
        let path = self.dirs.codex.join("hooks.json");
        let (_, hooks) = read_json(&path)?;
        check_hooks(&path, &hooks, codex_events(&self.dirs.binary))?;
        let config = self.dirs.codex.join("config.toml");
        let text = read_optional(&config)?.unwrap_or_default();
        match codex_config::state(&text, &self.dirs.binary)
            .map_err(|error| codex_error(&config, &error))?
        {
            codex_config::Server::Missing => return Err(not_there("MCP server inband", &config)),
            codex_config::Server::Off => return Ok(AgentState::Off),
            codex_config::Server::Runs => {}
        }
        let written = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok();
        let accepted =
            !changed && written.is_some_and(|written| codex_hook_ran_after(self.data, written));
        Ok(if accepted {
            AgentState::Ready
        } else {
            AgentState::Confirm
        })
    }

    fn check_opencode(&self) -> Result<(), InstallError> {
        let dir = self.dirs.opencode();
        for file in self.dirs.managed_files() {
            if file.path.starts_with(&dir)
                && read_optional(&file.path)?.as_deref() != Some(file.text.as_str())
            {
                return Err(not_there("file of InBand", &file.path));
            }
        }
        Ok(())
    }
}

fn check_hooks(
    path: &Path,
    text: &Value,
    events: Vec<(&'static str, Value)>,
) -> Result<(), InstallError> {
    for (event, hook) in events {
        let found = text["hooks"][event]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|group| group["hooks"].as_array())
            .flatten()
            .any(|other| *other == hook);
        if !found {
            return Err(not_there(&format!("hook {event}"), path));
        }
    }
    Ok(())
}

fn not_there(what: &str, path: &Path) -> InstallError {
    InstallError::Invalid(format!(
        "{} has no {what} after the install",
        path.display()
    ))
}

/// Returns the first number of a version text, for example 2 for `opencode v2.4.2`.
fn opencode_major(text: &str) -> Option<u32> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    text[start..].split('.').next()?.trim().parse().ok()
}

/// Returns `true` when a Codex session started after `time`: its `SessionStart` hook registered it. A
/// later call of an older session proves nothing.
fn codex_hook_ran_after(data: &Path, time: SystemTime) -> bool {
    let path = data.join("bridge.db");
    if !path.is_file() {
        return false;
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    rusqlite::Connection::open_with_flags(path, flags)
        .and_then(|db| {
            db.query_row("SELECT MAX(registered_at) FROM codex_sessions", [], |row| {
                row.get::<_, Option<String>>(0)
            })
        })
        .is_ok_and(|start| start.is_some_and(|start| start > crate::db::iso(time)))
}

/// The file where Claude Code keeps the MCP servers of the user.
pub(crate) fn claude_config(home: &Path, env: &EnvMap) -> std::path::PathBuf {
    env.get("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| home.to_owned(), std::path::PathBuf::from)
        .join(".claude.json")
}

/// Returns `true` for the MCP server that runs the shim of `binary`.
pub(crate) fn is_claude_server(server: &Value, binary: &Path) -> bool {
    server["command"] == json!(binary.display().to_string()) && server["args"] == json!(["shim"])
}

/// The agents that this machine has, for the first screen of a setup, and whether InBand is
/// installed.
#[must_use]
pub fn found(home: &Path, env: &EnvMap, runner: &dyn Runner) -> Value {
    let dirs = ClientDirs::new(home, env);
    let agents: Vec<Value> = Agent::ALL
        .iter()
        .map(|agent| {
            json!({
                "agent": agent.id(),
                "name": agent.name(),
                "found": agent.is_present(&dirs, runner),
            })
        })
        .collect();
    let data = data_dir(home, env);
    json!({ "agents": agents, "installed": data.join("tokens.env").is_file() && dirs.binary.is_file() })
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
