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

/// Waits until the session must read its mail, and returns the text for it. Returns `None` when the
/// session ends (`is_alive`), is in no team, has a newer wait, or when the daemon refuses it.
/// A `resumed` wait replaces no other: it waits until the session has none.
pub async fn wait(
    client: &Client,
    mailbox: &str,
    session: &str,
    settle_seconds: u64,
    resumed: bool,
    is_alive: impl Fn() -> bool,
) -> Option<String> {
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
                    let body = json!({ "mailbox": mailbox, "last": reply["last"] });
                    // Without it, the next wait wakes the session for the same mail.
                    let _ = client
                        .request(
                            Method::POST,
                            "/wake",
                            Some(&body),
                            Some(session),
                            HOOK_TIMEOUT,
                        )
                        .await;
                    let unread = reply["unread"].as_u64().unwrap_or(1);
                    return Some(unread_text(
                        mailbox,
                        usize::try_from(unread).unwrap_or(usize::MAX),
                    ));
                }
                Some("timeout") => {}
                // It stays in reserve: the other client can close first.
                Some("busy" | "replaced") if resumed => tokio::time::sleep(RETRY).await,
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
        text = poll => text.filter(|_| is_alive()),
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
        let config = env
            .get("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| env.get("HOME").map(|home| Path::new(home).join(".claude")))?;
        std::fs::read_dir(config.join("sessions"))
            .ok()?
            .flatten()
            .filter_map(|entry| Self::read(&entry.path()))
            .find(|process| process.session == session && process.is_alive())
    }

    /// Finds the process as [`ClaudeProcess::find`], also when Claude Code starts now and writes its
    /// file a moment later.
    pub async fn find_soon(env: &EnvMap, session: &str) -> Option<Self> {
        for _ in 0..FIND_TRIES {
            if let Some(process) = Self::find(env, session) {
                return Some(process);
            }
            tokio::time::sleep(FIND_PAUSE).await;
        }
        None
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
