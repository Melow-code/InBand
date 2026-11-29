//! The MCP server of InBand in the Codex configuration, `config.toml`.
//!
//! A TOML parser reads the file before and after each change: a text is written only when it says
//! the same as before, plus or minus the server of InBand. The rest of the file keeps its bytes.

use std::path::Path;

use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, value};

const SERVERS: &str = "mcp_servers";
const NAME: &str = "inband";
const APPROVAL: &str = "default_tools_approval_mode";
const HEADER: &str = "[mcp_servers.inband]";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum CodexConfigError {
    #[error("is not valid TOML, so it was not changed: correct it, then try again")]
    NotToml,
    #[error("sets the MCP servers in a form that InBand does not change")]
    Form,
}

/// The configuration as a value, to compare and to check.
fn parse(text: &str) -> Result<Value, CodexConfigError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    toml_edit::de::from_str(text).map_err(|_| CodexConfigError::NotToml)
}

/// The server of InBand in a parsed configuration.
fn server(config: &Value) -> Option<&Value> {
    config.get(SERVERS)?.get(NAME)
}

fn runs_shim(server: &Value) -> bool {
    server["args"]
        .as_array()
        .is_some_and(|args| args.iter().any(|arg| arg == "shim"))
}

fn runs(server: &Value, binary: &Path) -> bool {
    server["command"] == json!(binary.display().to_string())
        && server["args"] == json!(["shim", "--codex"])
}

/// The server of InBand in a configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Server {
    /// Codex does not have the shim of this binary.
    Missing,
    Runs,
    /// The user turned it off (`enabled = false`).
    Off,
}

/// Returns what Codex does with the shim of `binary`.
///
/// # Errors
///
/// Returns an error when the text is not TOML.
pub(crate) fn state(text: &str, binary: &Path) -> Result<Server, CodexConfigError> {
    let config = parse(text)?;
    Ok(
        match server(&config).filter(|server| runs(server, binary)) {
            None => Server::Missing,
            Some(server) if server.get("enabled") == Some(&json!(false)) => Server::Off,
            Some(_) => Server::Runs,
        },
    )
}

/// Returns `true` when a configuration has a server with the name of InBand: ours, or the one of v1.
pub(crate) fn has_any_server(text: &str) -> bool {
    parse(text).is_ok_and(|config| server(&config).is_some())
}

/// Returns `true` when a configuration has the server of InBand v2.
pub(crate) fn has_our_server(text: &str) -> bool {
    parse(text).is_ok_and(|config| server(&config).is_some_and(runs_shim))
}

/// The configuration without the server of InBand, and without the table of servers when nothing
/// else is in it.
fn rest(config: &Value) -> Value {
    let mut rest = config.clone();
    if let Some(servers) = rest.get_mut(SERVERS).and_then(Value::as_object_mut) {
        servers.remove(NAME);
        if servers.is_empty()
            && let Some(object) = rest.as_object_mut()
        {
            object.remove(SERVERS);
        }
    }
    rest
}

/// Returns the configuration with the server of InBand. What the user chose in the server stays.
///
/// # Errors
///
/// Returns an error, and nothing to write, when the text is not TOML or when no change of it is safe.
pub(crate) fn with_server(text: &str, binary: &Path) -> Result<String, CodexConfigError> {
    let before = parse(text)?;
    let old = server(&before).filter(|old| runs_shim(old));
    if old.is_some_and(|old| runs(old, binary) && old.get(APPROVAL).is_some()) {
        return Ok(text.to_owned());
    }
    let is_right = |text: &String| {
        let Ok(after) = parse(text) else {
            return false;
        };
        let Some(new) = server(&after) else {
            return false;
        };
        let choices = old.and_then(Value::as_object).into_iter().flatten();
        runs(new, binary)
            && new.get(APPROVAL).is_some()
            && choices
                .filter(|(key, _)| !["command", "args"].contains(&key.as_str()))
                .all(|(key, value)| new.get(key) == Some(value))
            && rest(&after) == rest(&before)
    };
    let added = server(&before).is_none().then(|| append(text, binary));
    added
        .into_iter()
        .chain(edit(text, |document| set_server(document, binary)))
        .find(is_right)
        .ok_or(CodexConfigError::Form)
}

/// Returns the configuration without the server of InBand v2, or `None` when it has none.
///
/// # Errors
///
/// As [`with_server`].
pub(crate) fn without_server(text: &str) -> Result<Option<String>, CodexConfigError> {
    let before = parse(text)?;
    if !server(&before).is_some_and(runs_shim) {
        return Ok(None);
    }
    let is_right = |text: &String| {
        parse(text).is_ok_and(|after| server(&after).is_none() && rest(&after) == rest(&before))
    };
    [remove_lines(text)]
        .into_iter()
        .chain(edit(text, remove_server))
        .find(is_right)
        .map(Some)
        .ok_or(CodexConfigError::Form)
}

/// Adds the table behind the text.
fn append(text: &str, binary: &Path) -> String {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut result = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        result.push_str(end);
    }
    let last = text.lines().next_back().unwrap_or_default();
    if !last.trim().is_empty() {
        result.push_str(end);
    }
    let command = format!("command = {}", Value::String(binary.display().to_string()));
    for line in [
        HEADER,
        "default_tools_approval_mode = \"approve\"",
        &command,
        "args = [\"shim\", \"--codex\"]",
    ] {
        result.push_str(line);
        result.push_str(end);
    }
    result
}

/// Changes the text through its document. `None` when the parser would not write the rest of the
/// text back byte for byte. The lines that do not change keep their line ends, a byte order mark
/// stays, and so does a missing line end at the end.
fn edit(text: &str, change: impl FnOnce(&mut DocumentMut) -> bool) -> Option<String> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mark = &text[..text.len() - body.len()];
    let mut lines = body.replace("\r\n", "\n");
    // The parser always writes the last line end.
    let without_end = !lines.is_empty() && !lines.ends_with('\n');
    if without_end {
        lines.push('\n');
    }
    let mut document: DocumentMut = lines.parse().ok()?;
    if document.to_string() != lines || !change(&mut document) {
        return None;
    }
    let mut result = document.to_string();
    if without_end && result.ends_with('\n') {
        result.pop();
    }
    Some(format!("{mark}{}", with_line_ends(body, &result)))
}

/// Gives each line of `new` the line end that it has in `old`, where it is the same line at the start
/// or at the end. The lines between get the line end of the first line.
fn with_line_ends(old: &str, new: &str) -> String {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let same = |(old, new): &(&&str, &&str)| old.replace("\r\n", "\n") == **new;
    let start = old.iter().zip(&new).take_while(same).count();
    let rest = old.len().min(new.len()) - start;
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(rest)
        .take_while(same)
        .count();
    let crlf = old.first().is_some_and(|line| line.ends_with("\r\n"));
    let between = new[start..new.len() - end].iter().map(|line| {
        if crlf {
            line.replace('\n', "\r\n")
        } else {
            (*line).to_owned()
        }
    });
    let kept = |lines: &[&str]| lines.concat();
    format!(
        "{}{}{}",
        kept(&old[..start]),
        between.collect::<String>(),
        kept(&old[old.len() - end..])
    )
}

/// Sets a value. The comment and the spaces around the old one stay.
fn set(table: &mut dyn TableLike, key: &str, new: Item) {
    if let (Some(Item::Value(old)), Item::Value(new)) = (table.get_mut(key), &new) {
        let decor = old.decor().clone();
        *old = new.clone();
        *old.decor_mut() = decor;
    } else {
        table.insert(key, new);
    }
}

fn set_server(document: &mut DocumentMut, binary: &Path) -> bool {
    if !document.contains_key(SERVERS) {
        let mut servers = Table::new();
        servers.set_implicit(true);
        document.insert(SERVERS, Item::Table(servers));
    }
    let Some(servers) = document.get_mut(SERVERS) else {
        return false;
    };
    let inline = servers.is_inline_table();
    let Some(servers) = servers.as_table_like_mut() else {
        return false;
    };
    if servers.get(NAME).is_none() {
        let empty = if inline {
            value(InlineTable::new())
        } else {
            Item::Table(Table::new())
        };
        servers.insert(NAME, empty);
    }
    let Some(server) = servers.get_mut(NAME).and_then(Item::as_table_like_mut) else {
        return false;
    };
    let ours = server
        .get("args")
        .and_then(Item::as_array)
        .is_some_and(|args| args.iter().any(|arg| arg.as_str() == Some("shim")));
    if !ours {
        // The server of v1, at an URL.
        let keys: Vec<String> = server.iter().map(|(key, _)| key.to_owned()).collect();
        for key in keys {
            server.remove(&key);
        }
    }
    if server.get(APPROVAL).is_none() {
        set(server, APPROVAL, value("approve"));
    }
    set(server, "command", value(binary.display().to_string()));
    set(server, "args", value(Array::from_iter(["shim", "--codex"])));
    true
}

fn remove_server(document: &mut DocumentMut) -> bool {
    let removed = document
        .get_mut(SERVERS)
        .and_then(Item::as_table_like_mut)
        .and_then(|servers| servers.remove(NAME));
    // The comments above the table are not of InBand.
    if let Some(Item::Table(table)) = &removed
        && let Some(prefix) = table.decor().prefix().and_then(|prefix| prefix.as_str())
        && prefix.contains('#')
    {
        let trailing = document.trailing().as_str().unwrap_or_default().to_owned();
        document.set_trailing(format!("{prefix}{trailing}"));
    }
    removed.is_some()
}

/// Removes the tables that start with a header line of InBand, each with one blank line before it.
/// The caller checks the result: such a line can also be inside a text.
fn remove_lines(text: &str) -> String {
    let is_ours = |line: &str| {
        let line = line.trim();
        line == HEADER || line.starts_with("[mcp_servers.inband.")
    };
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut kept: Vec<&str> = vec![&text[..text.len() - body.len()]];
    let mut lines = body.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        if !is_ours(line) {
            kept.push(line);
            continue;
        }
        // The blank lines and the comments before the next table belong to that table.
        let mut table = Vec::new();
        while let Some(line) = lines.next_if(|line| !line.trim_start().starts_with('[')) {
            table.push(line);
        }
        let is_setting = |line: &&str| !line.trim().is_empty() && !line.trim().starts_with('#');
        let end = table
            .iter()
            .rposition(is_setting)
            .map_or(0, |last| last + 1);
        let after = &table[end..];
        let is_blank = |line: Option<&&str>| line.is_none_or(|line| line.trim().is_empty());
        if is_blank(after.first())
            && kept.len() > 1
            && kept.last().is_some_and(|line| line.trim().is_empty())
        {
            kept.pop();
        }
        kept.extend(after);
    }
    kept.concat()
}

#[cfg(test)]
#[path = "codex_config_tests.rs"]
mod tests;
