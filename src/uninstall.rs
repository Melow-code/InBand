//! The `inband uninstall` command: removes what `inband install` added, and nothing else.
//!
//! It stops the daemon and removes its service, the hooks and the MCP servers of InBand in the
//! clients, the commands and the plugin, the `Path` entry on Windows, and the binary when the
//! installer copied it. The data (tokens, configuration, mail) stays, unless `purge` is set. A v1
//! install, the hooks, files and settings of the user stay. Safe to run again: a second run finds
//! nothing to remove, and a run after a failure does the rest.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agents::claude_config;
use crate::assets::{ClientDirs, is_published, is_written_by_inband};
use crate::codex_config::{self, CodexConfigError};
use crate::config::EnvMap;
use crate::install::{
    InstallError, Report, Runner, codex_error, data_dir, has_v1_hook, io_error, is_our_hook,
    json_text, package_binary, read_json, read_optional, remove_hooks, replace_if_same, write_file,
};
use crate::json_edit;
use crate::record;
use crate::service::{
    DAEMON_LOG, Manager, START_LOCK, STATE_FILE, Service, read_state, write_state,
};

/// The files of the daemon and of the installer in the data directory. `tokens.env` is the last:
/// it marks a directory of InBand, so a run after a failure still finds it.
const DATA_FILES: [&str; 8] = [
    START_LOCK,
    DAEMON_LOG,
    "bridge.db-wal",
    "bridge.db-shm",
    "bridge.db",
    "config.json",
    STATE_FILE,
    "tokens.env",
];
/// The tries, 200 ms apart, to remove a file on Windows: a process that just ended can hold it.
const REMOVE_TRIES: u32 = 10;

pub struct UninstallOptions {
    pub home: PathBuf,
    pub env: EnvMap,
    /// Also remove the data: tokens, configuration, mail, logs.
    pub purge: bool,
    /// The binary that runs this command. Windows cannot remove it while it runs.
    pub current_exe: Option<PathBuf>,
    /// [`crate::service::MANAGER`], except in tests.
    pub manager: Manager,
}

/// Removes InBand for the user of `options.home`. A step that fails is in [`Report::failures`]; the
/// other steps still run.
pub fn uninstall(options: &UninstallOptions, runner: &dyn Runner) -> Report {
    let mut report = Report::default();
    let home = &options.home;
    let data = data_dir(home, &options.env);
    let dirs = ClientDirs::new(home, &options.env);
    let state = read_state(&data).unwrap_or_default();
    // The installer can keep a binary of a package manager where it is.
    let binary = state["binary"]
        .as_str()
        .map_or_else(|| dirs.binary.clone(), PathBuf::from);
    report.binary.clone_from(&binary);
    let service = Service {
        manager: options.manager,
        home,
        binary: &binary,
        data: &data,
        config_home: &dirs.config_home,
        env: &options.env,
        runner,
    };

    report.step("Daemon service");
    let result = service.uninstall(&mut report);
    check(result, &mut report);

    report.step("Claude Code");
    let settings = dirs.claude.join("settings.json");
    let result = remove_client_hooks(&service, &settings, "claude", &mut report);
    check(result, &mut report);
    remove_files(&data, &dirs, &dirs.claude, &mut report);
    let result = remove_claude_server(
        &data,
        &claude_config(home, &options.env),
        runner,
        &mut report,
    );
    check(result, &mut report);

    report.step("Codex");
    let hooks = dirs.codex.join("hooks.json");
    let result = remove_client_hooks(&service, &hooks, "codex", &mut report);
    check(result, &mut report);
    let result = remove_codex_server(&data, &dirs.codex.join("config.toml"), runner, &mut report);
    check(result, &mut report);

    report.step("OpenCode");
    remove_files(&data, &dirs, &dirs.opencode(), &mut report);
    for name in ["opencode.json", "opencode.jsonc"] {
        let result = keep_v1_backup(&data, &dirs.opencode().join(name), &mut report);
        check(result, &mut report);
    }

    report.step("Binary");
    let result = service.remove_from_path(&mut report);
    check(result, &mut report);
    let copied = state[record::COPIED].as_str();
    remove_binary(&service, options, &dirs.binary, copied, &mut report);
    if binary != dirs.binary {
        let hint = if package_binary(&binary).is_some() {
            "brew uninstall inband"
        } else {
            "the package manager that installed it"
        };
        report.say(format!("kept {}: remove it with {hint}", binary.display()));
    }
    if report.failures.is_empty() {
        let result = forget_binary(&data)
            .and_then(|()| record::remove_dirs(&data))
            .and_then(|()| record::forget_version(&data));
        check(result, &mut report);
    }

    report.step("Data");
    remove_data(&data, options, &mut report);
    report
}

fn check(result: Result<(), InstallError>, report: &mut Report) {
    if let Err(error) = result {
        report.fail(error.to_string());
    }
}

/// Forgets the binary that the installer kept in place. Until the end, a new run needs it.
fn forget_binary(data: &Path) -> Result<(), InstallError> {
    let mut state = read_state(data)?;
    let removed = state
        .as_object_mut()
        .and_then(|object| object.shift_remove("binary"));
    if removed.is_some() {
        write_state(data, &state)?;
    }
    Ok(())
}

/// Removes the hooks of InBand from a hook file. The file comes back as it was before the install
/// when nothing else changed in it.
fn remove_client_hooks(
    service: &Service<'_>,
    path: &Path,
    client: &str,
    report: &mut Report,
) -> Result<(), InstallError> {
    let data = service.data;
    let (before, mut settings) = read_json(path)?;
    let binaries = [service.binary.to_owned()];
    let is_ours = |command: &str| is_our_hook(command, client, &binaries);
    let removed = remove_hooks(&mut settings, is_ours);
    if removed == 0 {
        report.say(format!("no hook of InBand in {}", path.display()));
    } else if settings.as_object().is_some_and(serde_json::Map::is_empty)
        && record::is_created(data, path)?
    {
        remove_file(path).map_err(io_error(path))?;
        report.say(format!(
            "{removed} hook(s) removed, and {} that InBand made",
            path.display()
        ));
    } else {
        let original = record::backup(data, path)?.filter(|text| {
            original_settings(text, is_ours).is_some_and(|value| same_settings(&value, &settings))
        });
        let text = original.unwrap_or_else(|| {
            let mut text = json_text(before.as_deref(), &settings);
            if before.as_deref().is_some_and(|text| !text.ends_with('\n')) {
                text.truncate(text.trim_end().len());
            }
            text
        });
        write_file(path, &text, None)?;
        report.say(format!("{removed} hook(s) removed from {}", path.display()));
    }
    remove_backup(data, path, report)
}

/// Returns the JSON of a file before the install, unless it has a hook of InBand.
fn original_settings(text: &str, is_ours: impl Fn(&str) -> bool) -> Option<Value> {
    if text.trim().is_empty() {
        return Some(Value::Object(serde_json::Map::new()));
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let ours = remove_hooks(&mut value.clone(), is_ours);
    (ours == 0).then_some(value)
}

/// Returns `true` when two hook files say the same, with the keys in the same order. Empty groups,
/// events and `hooks` objects do not count: the installer fills or removes them.
fn same_settings(left: &Value, right: &Value) -> bool {
    let text = |value: &Value| without_empty_hooks(value).to_string();
    text(left) == text(right)
}

fn without_empty_hooks(value: &Value) -> Value {
    let mut value = value.clone();
    let Some(hooks) = value.get_mut("hooks").and_then(Value::as_object_mut) else {
        return value;
    };
    for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
        groups.retain(|group| {
            group["hooks"]
                .as_array()
                .is_none_or(|list| !list.is_empty())
        });
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|list| !list.is_empty()));
    if hooks.is_empty()
        && let Some(object) = value.as_object_mut()
    {
        object.shift_remove("hooks");
    }
    value
}

/// Removes the copy that the installer wrote, then the record of the file. A copy that
/// changed is the user's. A copy of a v1 install stays: it is the way back to v1.
fn remove_backup(data: &Path, path: &Path, report: &mut Report) -> Result<(), InstallError> {
    let copy = record::backup_path(data, path)?;
    if let Some(text) = record::backup(data, path)? {
        let v1 = has_v1_hook(&text) || codex_config::has_any_server(&text);
        if v1 {
            report.say(format!(
                "kept {}: the configuration of InBand v1",
                copy.display()
            ));
        } else {
            remove_file(&copy).map_err(io_error(&copy))?;
            report.say(format!("{} removed", copy.display()));
        }
    } else if copy.exists() {
        report.say(format!(
            "kept {}: not known as a copy that InBand wrote",
            copy.display()
        ));
    }
    record::forget(data, Some(path))
}

/// Forgets the copy of an `OpenCode` configuration. The installer writes one only when it removes a
/// v1 server, so the copy stays: it is the way back to v1.
fn keep_v1_backup(data: &Path, path: &Path, report: &mut Report) -> Result<(), InstallError> {
    if record::backup(data, path)?.is_some() {
        let copy = record::backup_path(data, path)?;
        report.say(format!(
            "kept {}: the configuration of InBand v1",
            copy.display()
        ));
    }
    record::forget(data, Some(path))
}

/// Removes the commands and the plugin that the install made in `directory`. A file of InBand that
/// was there before the install comes back as it was.
fn remove_files(data: &Path, dirs: &ClientDirs, directory: &Path, report: &mut Report) {
    let mut removed = 0;
    for file in dirs.managed_files() {
        if file.path.starts_with(directory) {
            let result = remove_managed(data, &file.path, &mut removed, report);
            check(result, report);
        }
    }
    report.say(if removed == 0 {
        "no command or plugin to remove".to_owned()
    } else {
        format!("{removed} file(s) of InBand removed (commands, plugin)")
    });
}

fn remove_managed(
    data: &Path,
    path: &Path,
    removed: &mut usize,
    report: &mut Report,
) -> Result<(), InstallError> {
    let before = record::backup(data, path)?;
    // A plugin names the binary, which goes: OpenCode must not load it any more.
    let is_plugin = path.extension().is_some_and(|extension| extension == "js");
    if let Some(text) = read_optional(path)? {
        if !is_written_by_inband(&text) {
            report.say(format!("{} is yours, left untouched", path.display()));
        } else if is_published(&text) {
            remove_file(path).map_err(io_error(path))?;
            *removed += 1;
        } else if is_plugin {
            let copy = record::free_copy(path);
            std::fs::rename(path, &copy).map_err(io_error(path))?;
            report.say(format!(
                "the plugin that you changed is now {}",
                copy.display()
            ));
        } else {
            report.say(format!(
                "{} has changes of you, left untouched",
                path.display()
            ));
        }
    }
    if let Some(before) = before {
        let copy = record::backup_path(data, path)?;
        if is_plugin {
            report.say(format!(
                "kept {}: the plugin that you changed",
                copy.display()
            ));
        } else if path.exists() {
            report.say(format!("kept {}: another change of you", copy.display()));
        } else {
            write_file(path, &before, None)?;
            remove_file(&copy).map_err(io_error(&copy))?;
            report.say(format!("{} is your changed one again", path.display()));
        }
    }
    record::forget(data, Some(path))
}

/// Removes a directory that the installer can have made, when it is empty. A directory with files
/// of the user fails here, and stays.
fn remove_empty_dir(dir: &Path) {
    let _ = std::fs::remove_dir(dir);
}

/// Removes the MCP server `inband` of Claude Code when it runs the shim. v1 had a server with the
/// same name, at an URL.
fn remove_claude_server(
    data: &Path,
    path: &Path,
    runner: &dyn Runner,
    report: &mut Report,
) -> Result<(), InstallError> {
    let (_, config) = read_json(path)?;
    let Some(server) = config["mcpServers"].get("inband") else {
        report.say("no MCP server inband");
        return remove_backup(data, path, report);
    };
    if server["args"][0] != "shim" {
        report.say("the MCP server inband does not run the shim, left untouched");
        return remove_backup(data, path, report);
    }
    if let Some(claude) = runner.find("claude") {
        // It can write the file while a session runs.
        let args = ["mcp", "remove", "--scope", "user", "inband"];
        let (ok, output) = runner.run(&claude, &args);
        if !ok {
            report.fail(format!("claude mcp remove failed: {}", output.trim()));
            return Ok(());
        }
    }
    remove_claude_member(data, path)?;
    report.say("MCP server inband removed");
    remove_backup(data, path, report)
}

/// Removes the server from the file of Claude Code, and what the install added around it. The other
/// bytes stay. It starts again when Claude Code wrote the file in between.
fn remove_claude_member(data: &Path, path: &Path) -> Result<(), InstallError> {
    for _ in 0..REMOVE_TRIES {
        let Some(before) = read_optional(path)? else {
            return Ok(());
        };
        let Some(mut after) = json_edit::remove(&before, &["mcpServers"], "inband") else {
            return Ok(());
        };
        let config: Value = serde_json::from_str(&after).unwrap_or_default();
        if config["mcpServers"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
            && (record::has_added_servers(data, path)? || record::is_created(data, path)?)
        {
            after = json_edit::remove(&after, &[], "mcpServers").unwrap_or(after);
        }
        let empty = after.trim() == "{}" && record::is_created(data, path)?;
        if replace_if_same(path, Some(&before), &after)? {
            if empty {
                remove_file(path).map_err(io_error(path))?;
            }
            return Ok(());
        }
    }
    Err(InstallError::Invalid(format!(
        "{} changes all the time: close Claude Code, then try again",
        path.display()
    )))
}

/// Removes the MCP server `inband` of Codex when it runs the shim, with its approval setting. The
/// program of Codex would lose comments of the user, so this changes the text itself.
fn remove_codex_server(
    data: &Path,
    path: &Path,
    runner: &dyn Runner,
    report: &mut Report,
) -> Result<(), InstallError> {
    let Some(text) = read_optional(path)? else {
        report.say("no MCP server inband");
        return remove_backup(data, path, report);
    };
    let original = if record::is_as_installed(data, path, &text)? {
        record::backup(data, path)?.filter(|text| !codex_config::has_any_server(text))
    } else {
        None
    };
    if let Some(original) = original {
        write_file(path, &original, None)?;
        report.say(format!(
            "MCP server inband removed, {} is as before the install",
            path.display()
        ));
        return remove_backup(data, path, report);
    }
    match codex_config::without_server(&text) {
        Ok(Some(kept)) if kept.trim().is_empty() && record::is_created(data, path)? => {
            remove_file(path).map_err(io_error(path))?;
            report.say("MCP server inband removed");
        }
        Ok(Some(kept)) => {
            write_file(path, &kept, None)?;
            report.say(format!("MCP server inband removed from {}", path.display()));
        }
        // A file that does not name InBand needs no change, whatever is wrong in it.
        Err(CodexConfigError::NotToml) if !text.contains("inband") => {
            report.say("no MCP server inband");
        }
        Ok(None) => report.say(if codex_config::has_any_server(&text) {
            "the MCP server inband does not run the shim, left untouched"
        } else {
            "no MCP server inband"
        }),
        // The program of Codex can change a form that this command does not.
        Err(error) => {
            let Some(codex) = runner
                .find("codex")
                .filter(|_| error == CodexConfigError::Form)
            else {
                return Err(codex_error(path, &error));
            };
            let (ok, output) = runner.run(&codex, &["mcp", "remove", "inband"]);
            if !ok {
                report.fail(format!("codex mcp remove inband failed: {}", output.trim()));
                return Ok(());
            }
            report.say("MCP server inband removed");
        }
    }
    remove_backup(data, path, report)
}

/// Removes a file. A missing file is not an error. Windows can hold a file for a moment after its
/// process ended.
fn remove_file(path: &Path) -> std::io::Result<()> {
    let mut tries = if cfg!(windows) { REMOVE_TRIES } else { 1 };
    loop {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if tries <= 1 => return Err(error),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Ok(()) => return Ok(()),
        }
        tries -= 1;
    }
}

/// Removes the binary at `binary` when it is the one that the installer copied, and on Windows the
/// previous binary and the directory. `copied` is the digest that the installer recorded.
fn remove_binary(
    service: &Service<'_>,
    options: &UninstallOptions,
    binary: &Path,
    copied: Option<&str>,
    report: &mut Report,
) {
    let Some(copied) = copied else {
        if binary.exists() {
            report.say(format!(
                "kept {}: inband install did not copy it",
                binary.display()
            ));
        } else {
            report.say("no binary to remove");
        }
        return;
    };
    let dir = binary.parent().unwrap_or(binary);
    let mut paths = vec![dir.join(".inband.new")];
    if cfg!(windows) || options.manager == Manager::RunKey {
        paths.push(binary.with_extension("old"));
    }
    let present = binary.exists();
    let ours =
        !binary.is_symlink() && record::file_digest(binary).is_ok_and(|digest| digest == copied);
    if present && !ours {
        report.say(format!(
            "kept {}: it changed after inband install",
            binary.display()
        ));
    } else {
        paths.push(binary.to_owned());
    }
    let mut leftovers = Vec::new();
    let mut failure = None;
    for path in paths {
        if let Err(error) = remove_file(&path) {
            leftovers.push(path);
            failure = Some(error);
        }
    }
    if let Some(error) = failure {
        if !remove_later(service, options, binary, dir, &leftovers, &error, report) {
            return;
        }
    } else {
        if options.manager == Manager::RunKey {
            remove_empty_dir(dir);
        }
        if ours {
            report.say(format!("{} removed", binary.display()));
        }
    }
    let result = record::forget(service.data, None);
    check(result, report);
}

/// Handles the binaries that cannot be removed now. On Windows, when only this command uses them,
/// they go after its end. Returns `true` in that case; else the report has a failure.
fn remove_later(
    service: &Service<'_>,
    options: &UninstallOptions,
    binary: &Path,
    dir: &Path,
    leftovers: &[PathBuf],
    error: &std::io::Error,
    report: &mut Report,
) -> bool {
    let list = leftovers
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let again = format!("\"{}\" uninstall", binary.display());
    if options.manager == Manager::RunKey {
        match service.windows_users(leftovers) {
            Ok(users) if !users.is_empty() => {
                report.fail(format!(
                    "{list} is in use by process {users}: close your agents (Claude Code, Codex, \
                     OpenCode), then run again: {again}"
                ));
                return false;
            }
            Ok(_) | Err(_) => {}
        }
        let running = options
            .current_exe
            .as_ref()
            .and_then(|exe| std::fs::canonicalize(exe).ok())
            .is_some_and(|exe| {
                leftovers
                    .iter()
                    .any(|path| std::fs::canonicalize(path).is_ok_and(|path| path == exe))
            });
        if running && service.remove_later(leftovers, dir) {
            report.say(format!("{list} goes when this command ends"));
            return true;
        }
    }
    report.fail(format!(
        "cannot remove {list}: {error}. Close the programs that use it, then run again: {again}"
    ));
    false
}

/// Removes the files of InBand in the data directory with `purge`, and the directory when nothing
/// else is in it.
fn remove_data(data: &Path, options: &UninstallOptions, report: &mut Report) {
    if !options.purge {
        report.say(if data.exists() {
            format!(
                "kept {} (tokens, configuration, mail). Delete this directory to remove them",
                data.display()
            )
        } else {
            "no data to remove".to_owned()
        });
        return;
    }
    if !report.failures.is_empty() {
        report.say(format!("kept {}: a step failed", data.display()));
        return;
    }
    remove_reminders(&options.env);
    if !data.exists() {
        report.say("no data to remove");
        return;
    }
    let ours = ["tokens.env", "bridge.db", STATE_FILE]
        .iter()
        .any(|name| data.join(name).exists());
    if !ours {
        report.say(format!(
            "{} has no file of InBand, left untouched",
            data.display()
        ));
        return;
    }
    // A copy of the configuration that InBand did not write is the user's.
    let config = data.join("config.json");
    let copy = record::backup(data, &config).and_then(|text| match text {
        Some(_) => record::backup_path(data, &config).map(Some),
        None => Ok(None),
    });
    let copy = match copy {
        Ok(copy) => copy,
        Err(error) => {
            report.fail(error.to_string());
            return;
        }
    };
    for path in copy
        .into_iter()
        .chain(DATA_FILES.map(|name| data.join(name)))
    {
        if let Err(error) = remove_file(&path) {
            report.fail(format!("cannot remove {}: {error}", path.display()));
            return;
        }
    }
    remove_empty_dir(data);
    report.say(if data.exists() {
        // For example the checkout of v1, which had its data in the same directory.
        format!(
            "tokens, configuration, mail and logs removed. {} has other files, left untouched",
            data.display()
        )
    } else {
        format!("{} removed", data.display())
    });
}

/// Removes the reminder times of the hooks (see [`crate::hooks::MailcheckState`]). Best effort:
/// they hold nothing but a time.
fn remove_reminders(env: &EnvMap) {
    let Some(dir) = crate::hooks::MailcheckState::from_env(env).into_directory() else {
        return;
    };
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("mailcheck-")
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    remove_empty_dir(&dir);
}

#[cfg(test)]
#[path = "uninstall_tests.rs"]
mod tests;
