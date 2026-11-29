//! The wait of a session for its wake.
//!
//! Claude Code runs its `Stop` hook, and one at the start of a session, in the background (hooks with
//! `asyncRewake`), and
//! the `OpenCode` plugin runs `inband opencode wait`. Both wait on the daemon, which decides when the
//! session wakes, and give a text without any content of the mail: the session reads its mail with
//! its usual tool.

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};

use crate::client::{Client, ClientError};
use crate::config::EnvMap;
use crate::hooks::HOOK_TIMEOUT;
use crate::platform;
use crate::protocol::unread_text;

const POLL_SECONDS: u64 = 290;
const RETRY: Duration = Duration::from_secs(20);
const ALIVE_CHECK: Duration = Duration::from_secs(5);
/// Claude Code stops the hook after 24 hours: it ends itself before.
const LONGEST: Duration = Duration::from_hours(23);

const FIND_TRIES: u32 = 20;
const FIND_PAUSE: Duration = Duration::from_millis(500);

/// The time that a session has to read its mail itself, before a wake.
pub const SETTLE_SECONDS: u64 = 3;
/// The same with the channel of Claude Code: the mail is in the session already. The wake is for a
/// channel that is asked for and not available.
pub const CHANNEL_SETTLE_SECONDS: u64 = 60;

/// What a wait does with another wait of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It replaces the other one.
    Used,
    /// The client only started: it waits until the other one ends. A newer wait ends it.
    Resumed,
    /// The same, and it stays after a newer wait: the client of that one can close first.
    Reserve,
}

/// The wake of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wake {
    /// What the session reads.
    pub text: String,
    last: Value,
}

impl Wake {
    /// Tells the daemon that the session has the text. Without it, the next wait wakes the session
    /// for the same mail. A process that ends before loses no wake.
    pub async fn delivered(&self, client: &Client, mailbox: &str, session: &str) {
        let body = json!({ "mailbox": mailbox, "last": self.last });
        let _ = client
            .request(
                Method::POST,
                "/wake",
                Some(&body),
                Some(session),
                HOOK_TIMEOUT,
            )
            .await;
    }
}

/// Waits until the session must read its mail. The caller gives the text to the session, then calls
/// [`Wake::delivered`]. Returns `None` when the session ends (`is_alive`), is in no team, has a newer
/// wait, or when the daemon refuses it.
pub async fn wait(
    client: &Client,
    mailbox: &str,
    session: &str,
    settle_seconds: u64,
    kind: Kind,
    is_alive: impl Fn() -> bool,
) -> Option<Wake> {
    let resumed = kind != Kind::Used;
    let path = format!(
        "/wake?mailbox={mailbox}&timeout={POLL_SECONDS}&settle={settle_seconds}&resumed={resumed}"
    );
    let poll = async {
        loop {
            let reply = client
                .request(
                    Method::GET,
                    &path,
                    None,
                    Some(session),
                    Duration::from_secs(POLL_SECONDS + settle_seconds + 15),
                )
                .await;
            let reply = match reply {
                Ok(reply) => reply,
                // Another session has the mailbox, or the daemon is older: the answer stays.
                Err(ClientError::Refused { status, .. })
                    if status.is_client_error() && status.as_u16() != 429 =>
                {
                    return None;
                }
                // The daemon can restart during the wait.
                Err(_) => {
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            };
            match reply["state"].as_str() {
                Some("wake") => {
                    let unread = reply["unread"].as_u64().unwrap_or(1);
                    return Some(Wake {
                        text: unread_text(mailbox, usize::try_from(unread).unwrap_or(usize::MAX)),
                        last: reply["last"].clone(),
                    });
                }
                Some("timeout") => {}
                Some("busy") => tokio::time::sleep(RETRY).await,
                Some("replaced") if kind == Kind::Reserve => tokio::time::sleep(RETRY).await,
                _ => return None,
            }
        }
    };
    let end = async {
        while is_alive() {
            tokio::time::sleep(ALIVE_CHECK).await;
        }
    };
    tokio::select! {
        wake = poll => wake.filter(|_| is_alive()),
        () = end => None,
        () = tokio::time::sleep(LONGEST) => None,
    }
}

/// The Claude Code process of a session: its file in the session registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeProcess {
    file: PathBuf,
    id: u32,
    session: String,
}

impl ClaudeProcess {
    /// Finds the process of a session in `<config>/sessions`. `claude -p` has none: it ends after
    /// its turn, and nothing can wake it.
    #[must_use]
    pub fn find(env: &EnvMap, session: &str) -> Option<Self> {
        Self::all(env, session).next()
    }

    fn all<'a>(env: &EnvMap, session: &'a str) -> impl Iterator<Item = Self> + use<'a> {
        let config = env
            .get("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| env.get("HOME").map(|home| Path::new(home).join(".claude")));
        config
            .and_then(|config| std::fs::read_dir(config.join("sessions")).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Self::read(&entry.path()))
            .filter(move |process| process.session == session && process.is_alive())
    }

    /// Finds the process that started this hook, also when Claude Code starts now and writes its file
    /// a moment later. Two processes can have the same session.
    ///
    /// When the system does not say who started the hook, for example behind Git Bash, it is the
    /// first one with the session.
    pub async fn find_soon(env: &EnvMap, session: &str) -> Option<Self> {
        let ancestors = platform::ancestors();
        for _ in 0..FIND_TRIES {
            let own = Self::all(env, session).find(|process| ancestors.contains(&process.id));
            if own.is_some() {
                return own;
            }
            tokio::time::sleep(FIND_PAUSE).await;
        }
        Self::find(env, session)
    }

    fn read(file: &Path) -> Option<Self> {
        let id: u32 = file
            .file_name()?
            .to_str()?
            .strip_suffix(".json")?
            .parse()
            .ok()?;
        let row: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        Some(Self {
            file: file.to_owned(),
            id,
            session: row["sessionId"].as_str()?.to_owned(),
        })
    }

    /// Returns `true` while the process runs and still has this session: `/clear` gives it another.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        platform::is_process(self.id)
            && Self::read(&self.file).is_some_and(|now| now.session == self.session)
    }

    /// Returns `true` when the process was started with the InBand channel: it gets its mail there,
    /// unless the channel is not available.
    #[must_use]
    pub fn has_channel(&self) -> bool {
        platform::process_info(self.id).is_some_and(|info| is_channel(&info.args))
    }
}

fn is_channel(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg == "server:inband" || arg.ends_with("=server:inband"))
}

#[cfg(test)]
#[path = "waiter_tests.rs"]
mod tests;
