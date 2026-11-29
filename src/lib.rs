//! InBand: a local message bus for Claude Code, Codex and `OpenCode` sessions.
//!
//! One daemon carries mail between the sessions of one user, so that a lead session can give tasks
//! to worker sessions and receive their results.

pub mod agents;
pub mod assets;
pub mod auth;
pub mod bridge;
mod claude_hooks;
pub mod client;
mod codex_config;
pub mod codex_session;
pub mod config;
pub mod daemon;
pub mod db;
pub mod dispatch;
pub mod hooks;
pub mod http;
pub mod install;
mod json_edit;
pub mod mcp;
pub mod opencode_cli;
pub mod opencode_session;
pub mod platform;
pub mod protocol;
mod record;
pub mod sanitize;
pub mod service;
pub mod shim;
#[cfg(test)]
pub mod test_support;
pub mod tokens;
pub mod uninstall;
pub mod waiter;
pub mod wake;
