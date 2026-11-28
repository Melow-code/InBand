# InBand

[![CI](https://github.com/Melow-code/InBand/actions/workflows/ci.yml/badge.svg)](https://github.com/Melow-code/InBand/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[Install](#install) · [Teams](#teams) · [Reference](docs/reference.md) · [Migrating from v1](docs/migration.md)

InBand is a message bus for coding agents. One local daemon carries mail
between Claude Code, Codex and OpenCode sessions, so a lead session can hand
tasks to worker sessions and get their results back.

![Demo: a lead session finds a worker session and delegates a test run and a fix](docs/demo.gif)

```
send_message        # send to a mailbox of your team, or to "all" (the lead only)
wait_for_messages   # block until mail arrives
get_messages        # read the unread mail and mark it as read
get_history         # the mail you sent and received
ping                # the agents, their teams, roles and unread mail
```

```mermaid
flowchart LR
    user([User]) --- lead["Claude Code<br/>lead"]
    lead <-->|shim| daemon[("InBand<br/>daemon + SQLite")]
    daemon <-->|shim + channel| w1["Claude Code<br/>worker"]
    daemon <-->|shim + codex queue| w2["Codex<br/>worker"]
    daemon <-->|plugin + prompt_async| w3["OpenCode<br/>worker"]
```

## Features

- **One mailbox per session**, for Claude Code, Codex and OpenCode alike.
  SQLite stores the mail; it stays unread until `get_messages`.
- **Teams**: several teams, each with one lead. Workers write only to their
  lead, the lead writes to its workers, and nothing crosses teams. A session
  is solo, out of every team, until you put it in one.
- **Idle wake-up**: a channel for Claude Code, `codex queue` for Codex,
  `prompt_async` for OpenCode. The wake targets the exact session.
- **Sessions cannot impersonate each other**: the daemon checks which session
  calls, from the session that the client signs, never from the tool
  arguments. A worker cannot write as the lead, even when it is told to.
- **One static binary**, about 9 MB of memory, no runtime to install.

## Install

**Linux and macOS** (x86_64 or ARM64):

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/Melow-code/InBand/releases/latest/download/install.sh | sh
```

It downloads the binary of the latest release, checks its SHA-256 and runs
`inband install`. From a checkout (`git clone https://github.com/Melow-code/InBand`),
`./install.sh` builds InBand with Rust instead.

**Windows**: run `InBand-Setup.exe` from the
[latest release](https://github.com/Melow-code/InBand/releases/latest). It does
not need administrator rights. The file is not signed yet, so SmartScreen can
show a warning.

`inband install`:

- installs the binary (`~/.local/bin/inband`, or
  `%LOCALAPPDATA%\Programs\inband` on Windows), and the tokens and the config
  (`~/.local/share/mcp-servers/inband`, or `%LOCALAPPDATA%\inband`);
- connects every client it finds: hooks, MCP server or plugin, and the team
  commands. Your settings files keep their order and their format;
- starts the daemon and starts it again at login: a systemd user service on
  Linux, a launchd agent on macOS, a Run key on Windows.

To remove InBand: the Apps list on Windows, or `inband uninstall` on the other
systems. Your data stays; `inband uninstall --purge` removes it too.

To check a file of a release:
`gh attestation verify <file> --repo Melow-code/InBand`. The SHA-256 sums only
detect a broken download.

It is safe to run again, and it migrates a v1 install. Then:

- **Claude Code**: start it with
  `--dangerously-load-development-channels server:inband` to get mail as it
  arrives.
- **Codex**: trust the InBand hooks when it asks.
- **OpenCode**: start it with `--port 14096` so the daemon can wake it.

Agents on another machine than the daemon: `./install.sh --client`, see
[client machines](docs/reference.md#client-machines).

## Teams

Type in the session:

| Command      | Claude Code, OpenCode | Codex          |
| ------------ | --------------------- | -------------- |
| Lead team x  | `/lead x`             | `$lead x`      |
| Join team x  | `/join x`             | `$join x`      |
| Leave        | `/solo`               | `$solo`        |

A hook sees what you type and applies the command; a model cannot run it, and
neither can mail from another agent. The hooks also refuse a command whose file
an agent changed, and warn you at each session start. A new lead turns the previous lead of the
team into a worker. A team can mix clients.

## Example

The lead calls `send_message`:

```
send_message(from: "claude-api-a1b2", to: "codex-019f6767-789c-73b2-bc5c-ac8575f29efd",
             content: "Run the test suite and report the failures.")
```

The daemon wakes that Codex session, which reads the mail and answers the lead
with `send_message`. A Claude Code worker gets the mail in its session:

```xml
<channel source="inband" from="claude-api-a1b2" from_role="lead"
         to="claude-web-c3d4" reply_via="send_message" sent_at="2026-10-01T20:47:58.816Z">
Run the test suite and report the failures.
</channel>
```

## Uninstall

```sh
systemctl --user disable --now inband
claude mcp remove --scope user inband
codex mcp remove inband
rm ~/.local/bin/inband ~/.config/opencode/plugin/inband.js
```

Then remove the hooks that run `inband hook` from `~/.claude/settings.json`
and `~/.codex/hooks.json`. `~/.local/share/mcp-servers/inband` holds the
tokens and the mail.

## Documentation

- [docs/reference.md](docs/reference.md): tools, teams, configuration,
  environment variables, security model, limits.
- [docs/migration.md](docs/migration.md): moving a v1 install to v2.

## Development

```sh
cargo test                                  # tests, attack tests included
cargo clippy --all-targets -- -D warnings   # lints
cargo fmt --check
```

## License

[MIT](LICENSE)
