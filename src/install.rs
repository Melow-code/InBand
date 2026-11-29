//! The `inband install` command: installs the daemon and connects each agent client of this
//! machine.
//!
//! The installer is safe to run again, and migrates a v1 install: it removes the v1 hooks, MCP
//! entries and commands, keeps a copy (`.bak`) of each configuration file before it changes it, and
//! leaves the files and hooks of the user as they are.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agents::{
    Agent, AgentReport, EventSink, Setup, claude_config, is_claude_server, toml_text,
};
use crate::assets::{
    ClientDirs, TEAM_COMMANDS, is_v1_lead, is_v1_team_command, is_written_by_inband,
};
use crate::config::{EnvMap, load_bridge_config};
use crate::platform::{self, Access};
use crate::record;
use crate::service::{Manager, Service};
use crate::tokens::{apply_legacy_env, read_token_lines};

const CONFIG_EXAMPLE: &str = include_str!("../assets/config.example.json");
/// The marker of the Codex skills of an earlier version, which the installer now sets aside.
const CODEX_SKILL_MARKER: &str = "InBand team command";
const TOKEN_VARS: [&str; 4] = [
    "INBAND_ADMIN_TOKEN",
    "INBAND_CLAUDE_TOKEN",
    "INBAND_CODEX_TOKEN",
    "INBAND_OPENCODE_TOKEN",
];
/// A text that the service files of InBand contain. A file without it belongs to the user.
pub(crate) const OURS_MARKER: &str = "InBand";
/// A text of the v1 command files: the name of the v1 tool `claim_lead`.
const V1_MARKER: &str = "claim_lead";
/// The files of v1 in the hook directory of Claude Code.
const V1_HOOK_FILES: [&str; 5] = [
    "inband-name.sh",
    "inband-disconnect.sh",
    "inband-mailcheck.sh",
    "inband-compute-name.sh",
    "inband-env.sh",
];
/// The hook scripts of v1, after and before the rename.
const V1_CLAUDE_SCRIPTS: [&str; 6] = [
    "inband-name.sh",
    "inband-disconnect.sh",
    "inband-mailcheck.sh",
    "agent-bridge-name.sh",
    "agent-bridge-disconnect.sh",
    "agent-bridge-mailcheck.sh",
];
/// The messages of the Codex hooks of v1, after and before the rename.
const V1_CODEX_MESSAGES: [&str; 4] = [
    "Registering the inband mailbox",
    "Checking the inband mailbox",
    "Registering the agent-bridge mailbox",
    "Checking the agent-bridge mailbox",
];
const CODEX_TABLE: &str = "[mcp_servers.inband]";
const CODEX_APPROVE: &str = "default_tools_approval_mode = \"approve\"";
/// The longest wait of a hook for mail, in seconds. The wait ends earlier, with its session.
const WAIT_TIMEOUT: u64 = 86_400;
/// The port of the daemon when `config.json` names none.
pub(crate) const DEFAULT_PORT: u16 = 7447;

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("no home directory: set HOME")]
    NoHome,
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} is not valid JSON: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{0}")]
    Invalid(String),
}

pub(crate) fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> InstallError + '_ {
    move |source| InstallError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Finds and runs the programs of the clients: `claude`, `codex`, `systemctl`. The tests replace
/// it.
pub trait Runner {
    /// Returns the path of a program on `PATH`.
    fn find(&self, program: &str) -> Option<PathBuf>;
    /// Runs a program, and returns whether it succeeded, with its output.
    fn run(&self, program: &Path, args: &[&str]) -> (bool, String);
    /// Starts a program that outlives this command, with no input and no output. Returns whether
    /// it started.
    fn spawn(&self, program: &Path, args: &[&str]) -> bool;
    /// Returns `true` when a program accepts connections on this port of the loopback address.
    fn port_in_use(&self, port: u16) -> bool;
    /// The command line and the environment of a process of this user.
    fn process(&self, id: u32) -> Option<platform::ProcessInfo>;
    /// Returns `true` when a process of this agent runs.
    fn is_running(&self, agent: Agent) -> bool {
        let _ = agent;
        false
    }
}

/// The real programs of this machine.
pub struct SystemRunner {
    pub path: Option<String>,
    /// Where the installers of the clients put their programs. A client can be there without being
    /// on the `PATH` of a program that the desktop started.
    pub program_dirs: Vec<PathBuf>,
}

impl SystemRunner {
    /// The programs that this environment finds.
    #[must_use]
    pub fn from_env(env: &EnvMap) -> Self {
        let home = env.get("HOME").filter(|home| !home.is_empty());
        let mut program_dirs: Vec<PathBuf> = home
            .map(|home| Path::new(home).join(".local").join("bin"))
            .into_iter()
            .collect();
        if cfg!(windows) {
            let npm = env
                .iter()
                .find(|(name, value)| name.eq_ignore_ascii_case("APPDATA") && !value.is_empty());
            program_dirs.extend(npm.map(|(_, dir)| Path::new(dir).join("npm")));
        }
        Self {
            path: env.get("PATH").cloned(),
            program_dirs,
        }
    }
}

impl Runner for SystemRunner {
    fn find(&self, program: &str) -> Option<PathBuf> {
        let on_path = self
            .path
            .as_deref()
            .and_then(|path| platform::find_executable(path, program));
        on_path.or_else(|| {
            let dirs = std::env::join_paths(&self.program_dirs).ok()?;
            platform::find_executable(dirs.to_str()?, program)
        })
    }

    /// Runs the program without a shell, with an empty input.
    fn run(&self, program: &Path, args: &[&str]) -> (bool, String) {
        match std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(output) => {
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stderr));
                (output.status.success(), text)
            }
            Err(error) => (false, error.to_string()),
        }
    }

    fn spawn(&self, program: &Path, args: &[&str]) -> bool {
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        platform::detach(&mut command);
        command.spawn().is_ok()
    }

    fn port_in_use(&self, port: u16) -> bool {
        crate::service::port_in_use(port)
    }

    fn process(&self, id: u32) -> Option<platform::ProcessInfo> {
        platform::process_info(id)
    }

    fn is_running(&self, agent: Agent) -> bool {
        platform::command_lines()
            .iter()
            .any(|args| agent.is_process(args))
    }
}

pub struct InstallOptions {
    pub home: PathBuf,
    /// The binary to install, usually the running one.
    pub source_binary: PathBuf,
    /// This machine runs agents only: the daemon runs on another machine.
    pub client_only: bool,
    pub service: bool,
    pub env: EnvMap,
    /// The service manager: [`crate::service::MANAGER`], except in tests.
    pub manager: Manager,
    /// A binary that a package manager installed: it stays where it is, and the hooks and the
    /// service run it from there. `None` copies the binary to the bin directory, unless it is a
    /// Homebrew binary (see [`package_binary`]).
    pub binary: Option<PathBuf>,
}

/// What the installer did, step by step, and what the user must still do.
#[derive(Default)]
pub struct Report {
    /// What happened to each agent, in the order of [`Agent::ALL`].
    pub agents: Vec<AgentReport>,
    /// Receives each event of the install as it happens, see [`crate::agents`].
    pub events: Option<EventSink>,
    pub lines: Vec<String>,
    /// What the user still has to do.
    pub todo: Vec<String>,
    /// The steps that failed. The command exits with an error when there is one.
    pub failures: Vec<String>,
    /// The installed binary.
    pub binary: PathBuf,
    /// The daemon port, when this machine runs the daemon.
    pub port: Option<u64>,
    /// Another program holds the port of the daemon: an answer there is not an answer of the new
    /// daemon.
    pub port_taken: bool,
    /// This machine has no service manager: the user starts the daemon.
    pub no_manager: bool,
}

impl Report {
    pub(crate) fn step(&mut self, title: &str) {
        self.lines.push(format!("\n== {title}"));
    }

    pub(crate) fn say(&mut self, line: impl Into<String>) {
        self.lines.push(format!("  {}", line.into()));
    }

    pub(crate) fn event(&self, event: &Value) {
        if let Some(sink) = &self.events {
            sink(event);
        }
    }

    /// Reports a failed step. The other steps still run.
    pub(crate) fn fail(&mut self, line: impl Into<String>) {
        let line = line.into();
        self.lines.push(format!("  FAILED: {line}"));
        self.failures.push(line);
    }
}

/// Installs InBand for the user of `options.home`.
///
/// The steps are: the binary (see [`crate::assets::installed_binary`]); `tokens.env` and
/// `config.json` (or, on a machine without a daemon, a check of the tokens); Claude Code, Codex and
/// `OpenCode` when they are on this machine; the service of the daemon (see [`crate::service`]).
///
/// # Errors
///
/// Returns an error when a file cannot be read or written, or when the configuration is not valid.
pub fn install(options: &InstallOptions, runner: &dyn Runner) -> Result<Report, InstallError> {
    let mut report = Report::default();
    install_into(options, runner, &mut report)?;
    Ok(report)
}

/// Installs, as [`install`] does, and writes in a report that the caller made.
///
/// # Errors
///
/// As [`install`].
pub fn install_into(
    options: &InstallOptions,
    runner: &dyn Runner,
    report: &mut Report,
) -> Result<(), InstallError> {
    let home = &options.home;
    let data = data_dir(home, &options.env);
    create_private_dir(&data)?;
    let mut dirs = ClientDirs::new(home, &options.env);

    report.step("Installing the binary");
    let kept = match &options.binary {
        Some(binary) => Some(given_binary(binary)?),
        None => package_binary(&options.source_binary),
    };
    let unrecorded = record::is_unrecorded_install(&data)?;
    let mut state = crate::service::read_state(&data)?;
    // The hooks of the previous install name its binary.
    let previous = state["binary"].as_str().map(PathBuf::from);
    if let Some(binary) = &kept {
        dirs.binary.clone_from(binary);
        report.say(format!(
            "{} (installed by a package manager: kept where it is)",
            binary.display()
        ));
        state["binary"] = json!(binary.display().to_string());
    } else {
        if install_binary(&options.source_binary, &dirs.binary)? {
            state[record::COPIED] = json!(record::file_digest(&dirs.binary)?);
        }
        report.say(format!("{}", dirs.binary.display()));
        if let Some(object) = state.as_object_mut() {
            object.shift_remove("binary");
        }
    }
    crate::service::write_state(&data, &state)?;
    let binary = dirs.binary.clone();
    report.binary.clone_from(&binary);
    let binaries: Vec<PathBuf> = std::iter::once(binary.clone()).chain(previous).collect();
    let service = Service {
        manager: options.manager,
        home,
        binary: &binary,
        data: &data,
        config_home: &dirs.config_home,
        env: &options.env,
        runner,
    };
    if kept.is_none() {
        service.add_to_path(report);
    }

    if options.client_only {
        report.step("Checking tokens.env");
        check_client_tokens(&data)?;
        report.say("tokens.env found, no token generated");
    } else {
        report.step("Writing tokens.env");
        write_tokens(&data, report)?;
        report.step("Writing config.json");
        report.port = Some(write_config(&data, runner, &options.env, report)?);
    }

    let updated = record::is_other_version(&state);
    let setup = Setup {
        home,
        env: &options.env,
        dirs: &dirs,
        data: &data,
        binaries: &binaries,
        runner,
        unrecorded,
    };
    for agent in Agent::ALL {
        let done = setup.agent(agent, updated, report);
        report.event(&done.event());
        report.agents.push(done);
    }
    record::set_recorded(&data)?;

    if options.service && !options.client_only {
        report.step("Daemon service");
        report.event(&json!({ "event": "daemon-start" }));
        service.install(report)?;
    } else if !options.client_only {
        service.say_not_restarted(report);
    }
    if options.client_only {
        report.todo.push(format!(
            "The agents here expect the daemon on 127.0.0.1:{DEFAULT_PORT}. Forward it from the daemon host, for example: ssh -N -R 127.0.0.1:{DEFAULT_PORT}:127.0.0.1:{DEFAULT_PORT} <this machine>"
        ));
    }
    record::set_version(&data)
}

/// The data directory: `$INBAND_HOME`, else the default of this system.
#[must_use]
pub fn data_dir(home: &Path, env: &EnvMap) -> PathBuf {
    crate::daemon::default_directory(env)
        .unwrap_or_else(|| platform::data_dir(platform::SYSTEM, home, env))
}

/// Checks the binary of `inband install --binary`: an absolute path to a file.
fn given_binary(binary: &Path) -> Result<PathBuf, InstallError> {
    if !binary.is_absolute() {
        return Err(InstallError::Invalid(format!(
            "--binary needs an absolute path, not {}",
            binary.display()
        )));
    }
    if !binary.is_file() {
        return Err(InstallError::Invalid(format!(
            "--binary {}: no such file",
            binary.display()
        )));
    }
    Ok(binary.to_owned())
}

/// Returns the stable path of a binary that Homebrew installed, when `source` is one.
///
/// Homebrew keeps each version in `<prefix>/Cellar/inband/<version>/bin/inband`, and links it from
/// `<prefix>/bin/inband`. `brew upgrade` removes the old version: the hooks and the service must
/// name the link, never the versioned path, and a copy would stay old.
#[must_use]
pub fn package_binary(source: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(source).ok()?;
    let components: Vec<_> = real.components().collect();
    let cellar = components
        .iter()
        .rposition(|part| part.as_os_str() == "Cellar")?;
    let prefix: PathBuf = components[..cellar].iter().collect();
    let link = prefix.join("bin").join(real.file_name()?);
    (std::fs::canonicalize(&link).ok()? == real).then_some(link)
}

/// Returns `true` when the configuration directory or the program of a client exists. Some clients
/// create their directory only at their first start.
pub(crate) fn client_present(dir: &Path, program: &str, runner: &dyn Runner) -> bool {
    dir.is_dir() || runner.find(program).is_some()
}

fn create_private_dir(dir: &Path) -> Result<(), InstallError> {
    platform::create_private_dir(dir).map_err(io_error(dir))
}

fn create_dir(dir: &Path) -> Result<(), InstallError> {
    std::fs::create_dir_all(dir).map_err(io_error(dir))
}

/// The links that [`link_target`] follows: more is a loop.
const MAX_LINKS: u32 = 40;

/// Returns the file that a link names, through more links, also when it does not exist yet. A path
/// that is not a link stays as it is.
fn link_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut path = path.to_owned();
    for _ in 0..MAX_LINKS {
        if !path.is_symlink() {
            return Ok(path);
        }
        // `join` replaces the directory when the target is absolute.
        let target = std::fs::read_link(&path)?;
        path = path.parent().unwrap_or(Path::new("")).join(target);
    }
    Err(std::io::Error::other("too many symbolic links"))
}

/// Writes a file through a temporary file, so a crash never leaves half a file. The file keeps its
/// permissions, unless `access` gives others. A link stays a link: the file that it names changes.
pub(crate) fn write_file(
    path: &Path,
    text: &str,
    access: Option<Access>,
) -> Result<(), InstallError> {
    let link = path;
    let path = &link_target(link).map_err(io_error(link))?;
    // The errors name the file that does not change, not the temporary one, and not the way of a
    // link to it (`~/.claude/../dotfiles/x`).
    let real = if link.is_symlink() {
        std::fs::canonicalize(path).ok()
    } else {
        None
    };
    let shown = real.as_deref().unwrap_or(path);
    let temporary = path.with_extension("inband-tmp");
    // A temporary file of a run that stopped can have other permissions.
    match std::fs::remove_file(&temporary) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(io_error(shown)(error));
        }
        _ => {}
    }
    // Private from the start: the text can be a secret, and the mode comes after the text.
    let private = path.exists() || access == Some(Access::Private);
    let written = platform::create_new(&temporary, private)
        .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()))
        .and_then(|()| match access {
            Some(access) => platform::set_access(&temporary, access),
            None => platform::copy_access(path, &temporary),
        })
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(io_error(shown));
    if written.is_err() {
        // The first error is the useful one.
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Reads a file, or returns `None` when it does not exist.
pub(crate) fn read_optional(path: &Path) -> Result<Option<String>, InstallError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(InstallError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Reads a file that contains a JSON object, and returns its text with the object. A missing file
/// gives no text and an empty object.
pub(crate) fn read_json(path: &Path) -> Result<(Option<String>, Value), InstallError> {
    let Some(text) = read_optional(path)? else {
        return Ok((None, json!({})));
    };
    let value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&text).map_err(|source| InstallError::Json {
            path: path.to_owned(),
            source,
        })?
    };
    if !value.is_object() {
        return Err(InstallError::Invalid(format!(
            "{} must hold a JSON object",
            path.display()
        )));
    }
    Ok((Some(text), value))
}

/// Writes a JSON object when it changed, after a copy of the previous file (see
/// [`record::write_backup`]). Returns `true` when the file changed. The file keeps its key order,
/// its indent and its line ends.
fn write_json(
    data: &Path,
    path: &Path,
    before: Option<&str>,
    value: &Value,
) -> Result<bool, InstallError> {
    let text = json_text(before, value);
    if before == Some(text.as_str()) {
        return Ok(false);
    }
    if let Some(before) = before {
        record::write_backup(data, path, before)?;
    }
    if let Some(parent) = path.parent() {
        record::create_dir(data, parent)?;
    }
    write_file(path, &text, None)?;
    Ok(true)
}

/// Writes the hooks of a client, as [`write_json`] does, and records what the uninstall needs to
/// give the previous file back: that InBand made the file, or which copy InBand wrote.
fn write_hooks(
    data: &Path,
    path: &Path,
    before: Option<&str>,
    value: &Value,
    is_ours: impl Fn(&str) -> bool,
) -> Result<bool, InstallError> {
    let text = json_text(before, value);
    if before == Some(text.as_str()) {
        return Ok(false);
    }
    match before {
        None => record::created(data, path)?,
        // A reinstall keeps the copy of the file before InBand.
        Some(before) if has_hooks(before, is_ours) && record::backup(data, path)?.is_some() => {}
        Some(before) => record::write_backup(data, path, before)?,
    }
    if let Some(parent) = path.parent() {
        record::create_dir(data, parent)?;
    }
    write_file(path, &text, None)?;
    Ok(true)
}

/// Returns `true` when a hook file has a hook of InBand v2.
fn has_hooks(text: &str, is_ours: impl Fn(&str) -> bool) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|mut value| remove_hooks(&mut value, is_ours) > 0)
}

/// Returns `true` for a hook command that InBand v2 writes: `<path of inband> hook <client>`.
///
/// Another program can have the same arguments, so the name of the program counts too: `inband`, in
/// any directory, because an earlier install can have another path. A binary of `binaries`, that a
/// package manager installed, can have another name.
pub(crate) fn is_our_hook(command: &str, client: &str, binaries: &[PathBuf]) -> bool {
    if binaries
        .iter()
        .any(|binary| command == hook_command(binary, client))
    {
        return true;
    }
    let Some(program) = command
        .trim()
        .strip_suffix(client)
        .and_then(|rest| rest.strip_suffix(" hook "))
    else {
        return false;
    };
    // One word: a line of the user that runs InBand through another program stays.
    let Some(program) = one_word(program) else {
        return false;
    };
    let slashes = |text: &str| text.replace('\\', "/");
    if binaries
        .iter()
        .any(|binary| slashes(&binary.display().to_string()) == slashes(&program))
    {
        return true;
    }
    let name = program.rsplit(['/', '\\']).next().unwrap_or(&program);
    name == "inband" || name.eq_ignore_ascii_case("inband.exe")
}

/// Returns the command of a hook as one text. The exec form has its arguments apart.
fn hook_text(hook: &Value) -> Option<String> {
    let command = hook["command"].as_str()?;
    let Some(args) = hook.get("args").and_then(Value::as_array) else {
        return Some(command.to_owned());
    };
    let args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
    let program = platform::shell_quote(Path::new(command));
    Some(format!("{program} {}", args.join(" ")))
}

/// Adds the program of a Claude Code hook to `hook`.
///
/// On Windows, Claude Code runs a hook in Git Bash, or in PowerShell when Git is not installed. In
/// PowerShell, a quoted path is a text and not a command. A path without quotes is a command in
/// both. A path that needs quotes goes in the exec form, which has no shell and which Claude Code
/// has since 2.1.139.
fn set_claude_command(hook: &mut Value, binary: &Path, system: platform::System) {
    if system == platform::System::Unix {
        hook["command"] = json!(hook_command(binary, "claude"));
        return;
    }
    let path = binary.display().to_string().replace('\\', "/");
    if path
        .chars()
        .all(|c| c.is_alphanumeric() || ":/._-~".contains(c))
    {
        hook["command"] = json!(format!("{path} hook claude"));
    } else {
        hook["command"] = json!(path);
        hook["args"] = json!(["hook", "claude"]);
    }
}

/// The hook command that the installer writes.
fn hook_command(binary: &Path, client: &str) -> String {
    format!("{} hook {client}", platform::shell_quote(binary))
}

/// Returns the text of a shell word without its quotes, or `None` for more than one word.
fn one_word(text: &str) -> Option<String> {
    for quote in ['\'', '"'] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            // A quote in the path, as `platform::shell_quote` writes it.
            let inner = if quote == '\'' {
                inner.replace(r"'\''", "")
            } else {
                inner.to_owned()
            };
            return (!inner.contains(quote)).then_some(inner);
        }
    }
    (!text.contains(|c: char| c.is_whitespace() || "'\"`;&|()<>".contains(c)))
        .then(|| text.to_owned())
}

/// Removes the hooks that `is_ours` accepts, then the groups, the events and the `hooks` object
/// that held nothing else. Returns the number of removed hooks.
pub(crate) fn remove_hooks(settings: &mut Value, is_ours: impl Fn(&str) -> bool) -> usize {
    let mut removed = 0;
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return 0;
    };
    let mut emptied = Vec::new();
    for (event, groups) in hooks.iter_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        let groups_before = groups.len();
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = list.len();
            list.retain(|hook| !hook_text(hook).as_deref().is_some_and(&is_ours));
            removed += before - list.len();
            !(list.is_empty() && before > 0)
        });
        if groups.is_empty() && groups_before > 0 {
            emptied.push(event.clone());
        }
    }
    for event in &emptied {
        hooks.shift_remove(event);
    }
    if hooks.is_empty()
        && !emptied.is_empty()
        && let Some(object) = settings.as_object_mut()
    {
        object.shift_remove("hooks");
    }
    removed
}

/// Returns the text of `value` for a file whose previous text is `before`: pretty JSON with the
/// indent and the line ends of `before`, and a final line end. The keys keep their order, because
/// `serde_json` has the `preserve_order` feature.
pub(crate) fn json_text(before: Option<&str>, value: &Value) -> String {
    let indent = before.and_then(json_indent).unwrap_or("  ");
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut bytes = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, formatter);
    // A `Value` always serializes, and the serializer writes UTF-8.
    let _ = serde::Serialize::serialize(value, &mut serializer);
    let mut text = String::from_utf8(bytes).unwrap_or_default();
    text.push('\n');
    keep_line_ends(before, text)
}

/// Returns the indent of the first indented line of a JSON text, when it is only spaces or only
/// tabs. A file on one line has none.
fn json_indent(text: &str) -> Option<&str> {
    let line = text.lines().skip(1).find(|line| !line.trim().is_empty())?;
    let indent = &line[..line.len() - line.trim_start().len()];
    let one_kind = indent.bytes().all(|b| b == b' ') || indent.bytes().all(|b| b == b'\t');
    (!indent.is_empty() && one_kind).then_some(indent)
}

/// Gives `text`, written with `\n`, the `\r\n` line ends of `before` when it has them.
pub(crate) fn keep_line_ends(before: Option<&str>, text: String) -> String {
    if before.is_some_and(|before| before.contains("\r\n")) {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text
    }
}

/// What [`remove_owned`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removal {
    Removed,
    Absent,
    /// The file is not a file of InBand: it stays.
    Kept,
}

/// Removes a file of InBand. A file without the mark of InBand belongs to the user and stays.
pub(crate) fn remove_owned(path: &Path, report: &mut Report) -> Result<Removal, InstallError> {
    let Some(text) = read_optional(path)? else {
        return Ok(Removal::Absent);
    };
    if !text.contains(OURS_MARKER) {
        report.say(format!("{} is yours, left untouched", path.display()));
        return Ok(Removal::Kept);
    }
    std::fs::remove_file(path).map_err(io_error(path))?;
    report.say(format!("{} removed", path.display()));
    Ok(Removal::Removed)
}

/// Copies the binary to `target` (see [`crate::assets::installed_binary`]) through a temporary
/// file, so the running daemons and shims keep the old file. Returns `false` when the source is
/// already there: there is nothing to copy.
fn install_binary(source: &Path, target: &Path) -> Result<bool, InstallError> {
    let target = target.to_owned();
    let directory = target.parent().unwrap_or(Path::new("."));
    create_dir(directory)?;
    let same = std::fs::canonicalize(source).ok() == std::fs::canonicalize(&target).ok();
    if !same {
        let temporary = directory.join(".inband.new");
        std::fs::copy(source, &temporary).map_err(io_error(&temporary))?;
        platform::set_access(&temporary, Access::Executable).map_err(io_error(&temporary))?;
        platform::replace_executable(&temporary, &target).map_err(io_error(&target))?;
    }
    Ok(!same)
}

/// Reads the tokens of a `tokens.env` text, the pre-rename names included.
fn token_env(text: &str) -> EnvMap {
    let mut env = EnvMap::new();
    read_token_lines(text, &mut env);
    apply_legacy_env(&mut env);
    env
}

fn random_token() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

/// Adds the missing tokens to `tokens.env`, with mode 600. The other lines stay.
fn write_tokens(data: &Path, report: &mut Report) -> Result<(), InstallError> {
    let path = data.join("tokens.env");
    let mut text = read_optional(&path)?.unwrap_or_default();
    let present = token_env(&text);
    let mut added = 0;
    for name in TOKEN_VARS {
        if present.get(name).is_some_and(|value| !value.is_empty()) {
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let _ = writeln!(text, "{name}={}", random_token());
        added += 1;
    }
    write_file(&path, &text, Some(Access::Private))?;
    report.say(if added == 0 {
        "every token exists, left untouched".to_owned()
    } else {
        format!("added {added} token(s) to {}", path.display())
    });
    Ok(())
}

/// Makes sure that a machine without a daemon has at least one client token. The tokens must come
/// from the daemon host: new tokens would not match.
fn check_client_tokens(data: &Path) -> Result<(), InstallError> {
    let path = data.join("tokens.env");
    let text = read_optional(&path)?.unwrap_or_default();
    let env = token_env(&text);
    if !TOKEN_VARS[1..]
        .iter()
        .any(|name| env.get(*name).is_some_and(|value| !value.is_empty()))
    {
        return Err(InstallError::Invalid(format!(
            "{} has no client token. Copy from the tokens.env of the daemon host only the lines of \
             the clients that run here (for example INBAND_CLAUDE_TOKEN), never the admin token, \
             then run this again",
            path.display()
        )));
    }
    platform::set_access(&path, Access::Private).map_err(io_error(&path))
}

/// Updates a v1 configuration, and returns one line for each change:
///
/// - `routing` goes away: the teams replace the mesh mode;
/// - the missing clients come from the example;
/// - the `OpenCode` token also covers `opencode-<session>`, because each session now has a mailbox;
/// - the v1 `OpenCode` wake prompt, which names the fixed `opencode` mailbox, becomes the v2
///   prompt.
fn migrate_config(config: &mut Value) -> Vec<String> {
    let example: Value = serde_json::from_str(CONFIG_EXAMPLE).unwrap_or_default();
    let mut changes = Vec::new();
    let Some(fields) = config.as_object_mut() else {
        return changes;
    };
    if fields.shift_remove("routing").is_some() {
        changes.push("removed routing: teams replace the mesh mode".to_owned());
    }
    let auth = fields
        .entry("auth")
        .or_insert_with(|| example["auth"].clone());
    if auth["required"] == false {
        changes.push(
            "WARNING: auth.required is false: every local process can use the daemon".to_owned(),
        );
        return changes;
    }
    let Some(auth) = auth.as_object_mut() else {
        return changes;
    };
    let clients = auth.entry("clients").or_insert_with(|| json!({}));
    let Some(clients) = clients.as_object_mut() else {
        return changes;
    };
    for (name, client) in example["auth"]["clients"].as_object().into_iter().flatten() {
        if !clients.contains_key(name) {
            clients.insert(name.clone(), client.clone());
            changes.push(format!("added the auth client {name}"));
        }
    }
    if let Some(agents) = clients
        .get_mut("opencode")
        .and_then(|client| client.get_mut("agents"))
        .and_then(Value::as_array_mut)
        && !agents.iter().any(|agent| agent == "opencode-*")
    {
        agents.push(json!("opencode-*"));
        changes.push("the OpenCode token now covers opencode-<session> mailboxes".to_owned());
    }
    if let Some(prompt) = fields
        .get_mut("wake")
        .and_then(|wake| wake.get_mut("opencode"))
        .and_then(|target| target.get_mut("prompt"))
        && prompt
            .as_str()
            .is_some_and(|text| text.contains("for=\"opencode\""))
    {
        *prompt = example["wake"]["opencode"]["prompt"].clone();
        changes.push("the OpenCode wake prompt now names the mailbox of the session".to_owned());
    }
    changes
}

/// Writes or updates `config.json`, and returns the port of the daemon. The installer checks the
/// result with the loader of the daemon, so it never writes a configuration that is not valid.
fn write_config(
    data: &Path,
    runner: &dyn Runner,
    env: &EnvMap,
    report: &mut Report,
) -> Result<u64, InstallError> {
    let path = data.join("config.json");
    let (before, mut config) = read_json(&path)?;
    if before.is_none() {
        config = serde_json::from_str(CONFIG_EXAMPLE).unwrap_or_default();
        if let Some(codex) = runner.find("codex") {
            config["wake"]["codex"]["command"] = json!(codex.display().to_string());
        }
        report.say("created from the example");
    }
    for change in migrate_config(&mut config) {
        report.say(change);
    }
    let text = serde_json::to_string(&config).unwrap_or_default();
    let mut check_env = env.clone();
    if let Some(tokens) = read_optional(&data.join("tokens.env"))? {
        read_token_lines(&tokens, &mut check_env);
        apply_legacy_env(&mut check_env);
    }
    let parsed = load_bridge_config(&text, &check_env)
        .map_err(|error| InstallError::Invalid(format!("{}: {error}", path.display())))?;
    if write_json(data, &path, before.as_deref(), &config)? && before.is_some() {
        let copy = record::backup_path(data, &path)?;
        report.say(format!("updated, backup kept at {}", copy.display()));
    } else if before.is_some() {
        report.say("up to date");
    }
    platform::set_access(&path, Access::Private).map_err(io_error(&path))?;
    Ok(u64::from(parsed.port))
}

/// Replaces the hooks of InBand in the hook settings of a client, and keeps all other hooks.
///
/// The function removes the hooks that `is_ours` accepts (v1 included), then adds one group for
/// each event. Returns the number of removed hooks.
fn set_hooks(
    settings: &mut Value,
    events: &[(&str, Value)],
    is_ours: impl Fn(&Value) -> bool,
) -> usize {
    let mut removed = 0;
    let Some(object) = settings.as_object_mut() else {
        return 0;
    };
    let hooks = object.entry("hooks").or_insert_with(|| json!({}));
    if !hooks.is_object() {
        *hooks = json!({});
    }
    let Some(hooks) = hooks.as_object_mut() else {
        return 0;
    };
    let mut emptied = Vec::new();
    for (event, groups) in hooks.iter_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        let had_groups = !groups.is_empty();
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = list.len();
            list.retain(|hook| !is_ours(hook));
            removed += before - list.len();
            !list.is_empty()
        });
        if had_groups && groups.is_empty() {
            emptied.push(event.clone());
        }
    }
    for (event, hook) in events {
        let groups = hooks.entry(*event).or_insert_with(|| json!([]));
        if let Some(groups) = groups.as_array_mut() {
            groups.push(json!({ "hooks": [hook] }));
        }
    }
    // Only the events that held nothing but old hooks of InBand go; an empty event of the user
    // stays.
    for event in &emptied {
        if hooks[event].as_array().is_some_and(Vec::is_empty) {
            hooks.shift_remove(event);
        }
    }
    removed
}

/// What [`write_owned`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Changed,
    Same,
    /// The file of the user stays.
    Kept,
}

/// Writes a file of InBand. A file that InBand did not write stays. Records what was there before,
/// for the uninstall.
fn write_owned(
    setup: &Setup<'_>,
    path: &Path,
    text: &str,
    report: &mut Report,
) -> Result<Written, InstallError> {
    let data = setup.data;
    let existing = read_optional(path)?;
    if let Some(existing) = &existing {
        let v1 = is_v1_lead(existing) && path.file_name().is_some_and(|name| name == "lead.md");
        if existing != text && !v1 && !is_written_by_inband(existing) {
            report.say(format!(
                "{} is yours, left untouched: the file of InBand is NOT installed there",
                path.display()
            ));
            report.todo.push(format!(
                "To use InBand there, move your file {}, then run inband install again",
                path.display()
            ));
            return Ok(Written::Kept);
        }
        if v1 {
            set_aside(path, report)?;
            record::created(data, path)?;
        } else if !record::is_known(data, path)? {
            if setup.unrecorded {
                record::created(data, path)?;
            } else if existing != text {
                // A file of an older InBand, from before this install.
                record::write_backup(data, path, existing)?;
            }
        }
    } else {
        record::created(data, path)?;
    }
    if existing.as_deref() == Some(text) {
        return Ok(Written::Same);
    }
    if let Some(parent) = path.parent() {
        record::create_dir(data, parent)?;
    }
    write_file(path, text, None)?;
    Ok(Written::Changed)
}

/// Writes the files of InBand that are in `directory`, and reports them. Returns `true` when one
/// changed.
fn write_managed(
    setup: &Setup<'_>,
    directory: &Path,
    report: &mut Report,
) -> Result<bool, InstallError> {
    let mut installed = Vec::new();
    let mut changed = false;
    for file in setup.dirs.managed_files() {
        if !file.path.starts_with(directory) {
            continue;
        }
        let written = write_owned(setup, &file.path, &file.text, report)?;
        changed |= written == Written::Changed;
        if written != Written::Kept {
            let stem = file.path.file_stem().unwrap_or_default().to_string_lossy();
            installed.push(if stem == "inband" || stem == "index" {
                "the plugin".to_owned()
            } else {
                format!("/{stem}")
            });
        }
    }
    if !installed.is_empty() {
        report.say(format!("installed: {}", installed.join(", ")));
    }
    Ok(changed)
}

/// Renames a v1 file of InBand, so its client does not read it any more. The user can have changed
/// it, so it is never removed.
fn set_aside(path: &Path, report: &mut Report) -> Result<(), InstallError> {
    let copy = record::free_copy(path);
    std::fs::rename(path, &copy).map_err(io_error(path))?;
    report.say(format!(
        "the v1 file {} is now {}",
        path.display(),
        copy.display()
    ));
    Ok(())
}

/// Sets a v1 command file of InBand aside. Another file that names the v1 tool is the user's.
fn set_v1_command_aside(path: &Path, report: &mut Report) -> Result<(), InstallError> {
    let Some(text) = read_optional(path)? else {
        return Ok(());
    };
    if is_v1_team_command(&text) {
        return set_aside(path, report);
    }
    if text.contains(V1_MARKER) {
        report.say(format!("{} is yours, left untouched", path.display()));
        report.todo.push(format!(
            "{} names the v1 tool {V1_MARKER}, which is gone: change it",
            path.display()
        ));
    }
    Ok(())
}

/// Returns `true` for a hook command of Claude Code that InBand v1 wrote: it runs one of its
/// scripts.
fn is_v1_claude_hook(command: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || "/\\'\"".contains(c))
        .any(|part| V1_CLAUDE_SCRIPTS.contains(&part))
}

/// Tells where the copy of a changed hook file is.
fn say_backup(data: &Path, path: &Path, report: &mut Report) -> Result<(), InstallError> {
    if record::backup(data, path)?.is_some() {
        let copy = record::backup_path(data, path)?;
        report.say(format!("backup kept at {}", copy.display()));
    }
    Ok(())
}

/// The hooks of an agent: the events, and the hook that the installer writes for each.
pub(crate) fn hook_events(agent: Agent, binary: &Path) -> Vec<(&'static str, Value)> {
    let usual = |timeout: u64| {
        let mut hook = json!({ "type": "command", "command": "" });
        set_claude_command(&mut hook, binary, platform::SYSTEM);
        hook["timeout"] = json!(timeout);
        hook
    };
    // It runs in the background, waits for mail, and wakes the idle session, see `waiter`. A Claude
    // Code that does not know `asyncRewake` still knows `async`. Without an own argument: an older
    // InBand would end with code 2 on it, which wakes the session again and again.
    let wait = || {
        let mut hook = usual(WAIT_TIMEOUT);
        hook["async"] = json!(true);
        hook["asyncRewake"] = json!(true);
        hook
    };
    let codex = |message: &str| {
        json!({
            "type": "command",
            "command": hook_command(binary, "codex"),
            "statusMessage": message,
            "timeout": 5,
        })
    };
    match agent {
        Agent::Claude => vec![
            ("SessionStart", usual(10)),
            ("UserPromptSubmit", usual(10)),
            ("PostToolUse", usual(5)),
            ("Stop", wait()),
            ("SessionEnd", usual(5)),
        ],
        Agent::Codex => vec![
            ("SessionStart", codex("Registering the inband mailbox")),
            (
                "UserPromptSubmit",
                codex("Checking for an inband team command"),
            ),
            ("Stop", codex("Checking the inband mailbox")),
        ],
        Agent::Opencode => Vec::new(),
    }
}

/// Writes the Claude Code hooks and commands, and replaces the v1 MCP servers with the shim. v1
/// used an HTTP server and a separate channel server; the shim does the work of both. Returns
/// `true` when something changed.
pub(crate) fn install_claude(setup: &Setup<'_>, report: &mut Report) -> Result<bool, InstallError> {
    let (dir, binary, data) = (&setup.dirs.claude, &setup.dirs.binary, setup.data);
    let settings_path = dir.join("settings.json");
    let (before, mut settings) = read_json(&settings_path)?;
    let events = hook_events(Agent::Claude, binary);
    let is_ours = |command: &str| is_our_hook(command, "claude", setup.binaries);
    let removed = set_hooks(&mut settings, &events, |hook| {
        hook_text(hook).is_some_and(|command| is_ours(&command) || is_v1_claude_hook(&command))
    });
    let hooks_changed = write_hooks(data, &settings_path, before.as_deref(), &settings, is_ours)?;
    report.say(format!(
        "hooks set in {} ({removed} old hook(s) replaced)",
        settings_path.display()
    ));
    if hooks_changed {
        say_backup(data, &settings_path, report)?;
    }
    let hooks_dir = dir.join("hooks");
    for name in V1_HOOK_FILES {
        let path = hooks_dir.join(name);
        if path.symlink_metadata().is_ok() {
            set_aside(&path, report)?;
        }
    }
    let files_changed = write_managed(setup, &dir.join("commands"), report)?;
    let server_changed = add_claude_server(setup, report)?;
    Ok(hooks_changed || files_changed || server_changed)
}

/// Adds the shim to the MCP servers of Claude Code. The program of Claude Code does it when it is
/// on this machine: it can write the file while a session runs. Returns `true` when the server
/// changed.
fn add_claude_server(setup: &Setup<'_>, report: &mut Report) -> Result<bool, InstallError> {
    let (binary, data, runner) = (&setup.dirs.binary, setup.data, setup.runner);
    let path = claude_config(setup.home, setup.env);
    let (_, config) = read_json(&path)?;
    let servers = &config["mcpServers"];
    if is_claude_server(&servers["inband"], binary) && servers.get("inband-channel").is_none() {
        report.say("MCP server inband is there");
        return Ok(false);
    }
    if config.as_object().is_some_and(serde_json::Map::is_empty) {
        record::created(data, &path)?;
    }
    let shim = binary.display().to_string();
    if let Some(claude) = runner.find("claude") {
        for old in ["inband-channel", "inband"] {
            runner.run(&claude, &["mcp", "remove", "--scope", "user", old]);
        }
        let (ok, output) = runner.run(
            &claude,
            &[
                "mcp", "add", "--scope", "user", "inband", "--", &shim, "shim",
            ],
        );
        if !ok {
            report.say(format!("claude mcp add failed: {}", output.trim()));
        }
    }
    let (before, mut config) = read_json(&path)?;
    if !is_claude_server(&config["mcpServers"]["inband"], binary) {
        if !config["mcpServers"].is_object() {
            config["mcpServers"] = json!({});
        }
        config["mcpServers"]["inband"] =
            json!({ "type": "stdio", "command": shim, "args": ["shim"], "env": {} });
        if let Some(servers) = config["mcpServers"].as_object_mut() {
            servers.shift_remove("inband-channel");
        }
        write_file(&path, &json_text(before.as_deref(), &config), None)?;
    }
    report.say("MCP server inband added: the shim of each session");
    Ok(true)
}

/// Returns `true` for a Codex hook that InBand v1 wrote: it runs `scripts/codex-hook.ts` of the v1
/// checkout. Another tool can have a script with this name, so the name of the checkout, or the
/// message of the hook, counts too.
fn is_v1_codex_hook(hook: &Value) -> bool {
    let Some(command) = hook["command"].as_str() else {
        return false;
    };
    let command = command.trim().replace('\\', "/");
    let Some(checkout) = command
        .trim_end_matches(['\'', '"'])
        .strip_suffix("/scripts/codex-hook.ts")
    else {
        return false;
    };
    let name = checkout.rsplit('/').next().unwrap_or(checkout);
    ["inband", "agent-bridge"]
        .iter()
        .any(|own| name.eq_ignore_ascii_case(own))
        || hook["statusMessage"]
            .as_str()
            .is_some_and(|message| V1_CODEX_MESSAGES.contains(&message))
}

/// Returns `true` when a hook file has a hook of InBand v1.
pub(crate) fn has_v1_hook(text: &str) -> bool {
    let Ok(settings) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let groups = settings["hooks"].as_object().into_iter().flatten();
    groups
        .filter_map(|(_, groups)| groups.as_array())
        .flatten()
        .filter_map(|group| group["hooks"].as_array())
        .flatten()
        .any(|hook| {
            is_v1_codex_hook(hook) || hook["command"].as_str().is_some_and(is_v1_claude_hook)
        })
}

/// Writes the Codex hooks and skills, and adds the shim as a stdio MCP server. Returns `true` when
/// the hooks changed: Codex then asks the user to accept them.
///
/// The command line, the desktop application and the extensions of Codex read the same
/// `config.toml`, so the installer writes it itself and needs no program of Codex.
pub(crate) fn install_codex(setup: &Setup<'_>, report: &mut Report) -> Result<bool, InstallError> {
    let (dir, binary, data) = (&setup.dirs.codex, &setup.dirs.binary, setup.data);
    let hooks_path = dir.join("hooks.json");
    let (before, mut hooks) = read_json(&hooks_path)?;
    let events = hook_events(Agent::Codex, binary);
    let is_ours = |command: &str| is_our_hook(command, "codex", setup.binaries);
    let removed = set_hooks(&mut hooks, &events, |hook| {
        hook_text(hook).as_deref().is_some_and(is_ours) || is_v1_codex_hook(hook)
    });
    let changed = write_hooks(data, &hooks_path, before.as_deref(), &hooks, is_ours)?;
    report.say(format!(
        "hooks set in {} ({removed} old hook(s) replaced)",
        hooks_path.display()
    ));
    if changed {
        say_backup(data, &hooks_path, report)?;
        report.todo.push(
            "Codex asks you to review the hooks of InBand when it opens: accept them".to_owned(),
        );
    }
    set_v1_command_aside(&dir.join("prompts/lead.md"), report)?;
    set_codex_skills_aside(dir, report)?;

    let config = dir.join("config.toml");
    let pristine = record_codex_config(data, &config)?;
    let text = read_optional(&config)?;
    match with_codex_server(text.as_deref().unwrap_or_default(), binary) {
        Some(updated) => {
            if text.as_deref() != Some(updated.as_str()) {
                record::create_dir(data, dir)?;
                write_file(&config, &updated, None)?;
            }
            report.say("MCP server inband added: the shim, without approval prompts");
        }
        None => add_codex_server_with_program(setup, &config, report)?,
    }
    if pristine && config.exists() {
        record::installed(data, &config)?;
    }
    Ok(changed)
}

/// Returns a Codex configuration with the server of InBand, or `None` when the file sets its
/// servers in a form that a table cannot extend, such as an inline table. The other lines keep each
/// byte.
fn with_codex_server(text: &str, binary: &Path) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let command = format!("command = {}", toml_text(&binary.display().to_string()));
    let args = "args = [\"shim\", \"--codex\"]";
    let header = lines.iter().position(|line| is_codex_table(line));
    if header.is_none() && lines.iter().any(|line| is_codex_key(line)) {
        return None;
    }
    let table = [CODEX_TABLE, CODEX_APPROVE, &command, args];
    let mut updated: Vec<&str>;
    if let Some(start) = header {
        let end = codex_table_end(&lines, start);
        if lines[start..end]
            .iter()
            .any(|line| line.contains("\"shim\""))
        {
            // Our table: the other settings in it are the choice of the user.
            let is = |line: &str, key: &str| {
                line.trim_start()
                    .strip_prefix(key)
                    .is_some_and(|rest| rest.trim_start().starts_with('='))
            };
            let mut inside: Vec<&str> = lines[start + 1..end]
                .iter()
                .copied()
                .filter(|line| !is(line, "command") && !is(line, "args"))
                .collect();
            if !inside
                .iter()
                .any(|line| is(line, "default_tools_approval_mode"))
            {
                inside.insert(0, CODEX_APPROVE);
            }
            updated = lines[..=start].to_vec();
            updated.extend(inside);
            updated.extend([command.as_str(), args]);
        } else {
            // The server of v1, at an URL.
            updated = lines[..start].to_vec();
            updated.extend(table);
        }
        updated.extend(&lines[end..]);
    } else {
        updated = lines.clone();
        if updated.last().is_some_and(|line| !line.trim().is_empty()) {
            updated.push("");
        }
        updated.extend(table);
    }
    let mut result = updated.join("\n");
    if header.is_none() || text.ends_with('\n') {
        result.push('\n');
    }
    Some(keep_line_ends(Some(text), result))
}

/// Adds the server with `codex mcp add`: it can change a file that this installer cannot.
fn add_codex_server_with_program(
    setup: &Setup<'_>,
    config: &Path,
    report: &mut Report,
) -> Result<(), InstallError> {
    let Some(codex) = setup.runner.find("codex") else {
        return Err(InstallError::Invalid(format!(
            "{} sets the MCP servers in a form that the installer does not change",
            config.display()
        )));
    };
    let shim = setup.dirs.binary.display().to_string();
    setup.runner.run(&codex, &["mcp", "remove", "inband"]);
    let add = ["mcp", "add", "inband", "--", &shim, "shim", "--codex"];
    let (ok, output) = setup.runner.run(&codex, &add);
    if !ok {
        return Err(InstallError::Invalid(format!(
            "codex mcp add failed: {}",
            output.trim()
        )));
    }
    report.say("MCP server inband added: the shim");
    approve_codex_tools(config, report)
}

/// Records the Codex configuration before `codex mcp add` changes it: Codex writes the file again
/// and can lose comments, so the uninstall gives the recorded file back when nothing else changed.
/// Returns `true` when the file is as the user, or the previous install, left it.
fn record_codex_config(data: &Path, path: &Path) -> Result<bool, InstallError> {
    let Some(text) = read_optional(path)? else {
        record::created(data, path)?;
        return Ok(true);
    };
    if record::is_as_installed(data, path, &text)? {
        return Ok(true);
    }
    record::forget_installed(data, path)?;
    let ours = text.lines().any(is_codex_table) && text.contains("shim");
    if ours {
        return Ok(false);
    }
    record::write_backup(data, path, &text)?;
    Ok(true)
}

/// The header of the table of InBand in the Codex configuration.
pub(crate) fn is_codex_table(line: &str) -> bool {
    let line = line.trim();
    line == CODEX_TABLE || line == "[mcp_servers.\"inband\"]"
}

/// Returns `true` for a line that sets the server `inband` without a table header.
pub(crate) fn is_codex_key(line: &str) -> bool {
    let line: String = line
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
        .collect();
    [
        "inband={",
        "inband.",
        "mcp_servers.inband=",
        "mcp_servers.inband.",
        "mcp_servers={inband=",
    ]
    .iter()
    .any(|start| line.starts_with(start))
        || (line.starts_with("mcp_servers={") && line.contains(",inband="))
}

/// The line after the last setting of the table that starts at `start`. The blank lines and the
/// comments before the next table belong to that table.
pub(crate) fn codex_table_end(lines: &[&str], start: usize) -> usize {
    let next = lines[start + 1..]
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .map_or(lines.len(), |offset| start + 1 + offset);
    lines[start..next]
        .iter()
        .rposition(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .map_or(start + 1, |offset| start + offset + 1)
}

/// Lets Codex call the InBand tools without a confirmation prompt.
///
/// A wake can start a Codex session in the background, where nobody can confirm a call: the session
/// would never read its mail. The daemon checks the session of each call, whatever the approval.
fn approve_codex_tools(path: &Path, report: &mut Report) -> Result<(), InstallError> {
    let Some(text) = read_optional(path)? else {
        return Ok(());
    };
    let mut lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|line| line.trim() == CODEX_TABLE) else {
        return Ok(());
    };
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .map_or(lines.len(), |offset| start + 1 + offset);
    if lines[start + 1..end]
        .iter()
        .any(|line| line.trim_start().starts_with("default_tools_approval_mode"))
    {
        return Ok(());
    }
    lines.insert(start + 1, CODEX_APPROVE);
    let mut updated = lines.join("\n");
    if text.ends_with('\n') {
        updated.push('\n');
    }
    write_file(path, &keep_line_ends(Some(&text), updated), None)?;
    report.say("the InBand tools run without approval prompts");
    Ok(())
}

/// Writes the `OpenCode` plugin, with the path of the binary in it, and the commands. Then removes
/// the v1 `inband` MCP server, because the plugin gives the same tools.
///
/// `opencode mcp add` writes `opencode.jsonc`. A rewrite would lose the comments of such a file, so
/// the user removes the entry there.
pub(crate) fn install_opencode(
    setup: &Setup<'_>,
    report: &mut Report,
) -> Result<bool, InstallError> {
    let (dir, data) = (&setup.dirs.opencode(), setup.data);
    let mut changed = write_managed(setup, dir, report)?;
    set_v1_command_aside(&dir.join("commands/lead.md"), report)?;

    for name in ["opencode.json", "opencode.jsonc"] {
        let path = dir.join(name);
        let Some(text) = read_optional(&path)? else {
            continue;
        };
        if !text.contains("\"inband\"") {
            continue;
        }
        let Ok(mut config) = serde_json::from_str::<Value>(&text) else {
            report.todo.push(format!(
                "Remove the v1 \"inband\" MCP server from {}: the plugin replaces it",
                path.display()
            ));
            continue;
        };
        let removed = config
            .get_mut("mcp")
            .and_then(Value::as_object_mut)
            .and_then(|servers| servers.shift_remove("inband"))
            .is_some();
        if removed {
            changed = true;
            write_json(data, &path, Some(&text), &config)?;
            let copy = record::backup_path(data, &path)?;
            report.say(format!(
                "removed the v1 MCP entry from {}, backup kept at {}",
                path.display(),
                copy.display()
            ));
        }
    }
    if setup.runner.find("opencode").is_some() && !setup.is_opencode_2() {
        report.todo.push(
            "OpenCode 1 wakes need its server on the port of wake.opencode.baseUrl (default: opencode --port 14096). OpenCode 2 needs nothing"
                .to_owned(),
        );
    }
    Ok(changed)
}

/// Sets the `$lead`, `$join` and `$solo` skills of an earlier version aside: Codex reads a `SKILL.md`
/// only.
///
/// Codex gives the hooks `$lead x` without a skill, and Codex puts the description of each skill in
/// the context of every session: a skill would only add text that an agent could change.
fn set_codex_skills_aside(dir: &Path, report: &mut Report) -> Result<(), InstallError> {
    for name in TEAM_COMMANDS {
        let file = dir.join(format!("skills/{name}/SKILL.md"));
        if read_optional(&file)?.is_some_and(|text| text.contains(CODEX_SKILL_MARKER)) {
            set_aside(&file, report)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "install_fake.rs"]
pub(crate) mod fake;

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
