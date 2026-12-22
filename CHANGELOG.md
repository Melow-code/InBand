# Changelog

## 2.2.3

Fixed

- A Codex session slept on mail that arrived less than 30 s after its last wake, or over
  the limit of an hour. It now wakes when the limits allow it.
- After a restart of the daemon, a Codex session woke again for mail that it left unread.
- The Windows setup says to quit the agents near the clock too: the Claude and Codex
  applications stay there when their window closes.

Security

- serde_json 1.0.157 closes RUSTSEC-2026-0649, 0650 and 0659, in the parser of JSON.

## 2.2.2

Fixed

- A resumed Claude Code session and, after a restart of OpenCode 2, a session of a team
  wake for their mail before their first use.
- Mail that `wait_for_messages` gave to a session woke it once more.
- The wake of Codex is one line. It filled the window of Codex.

## 2.2.1 (2026-11-29)

Fixed

- The hooks of Codex did not run on Windows: Codex runs them in PowerShell, where a
  path in quotes is a text. Codex asks you to accept the new hooks.
- A first install on Windows failed when `codex` was on the `PATH`.
- A wake of Codex without `codex` on the `PATH` uses the program of the desktop
  application of Codex, from the Microsoft Store or `/Applications`, while it runs.
- The setup says under the name of Codex that one click is left, next to its empty dot.

## 2.2.0 (2026-11-29)

Added

- A new Windows setup: one window, in French or in English, that connects the
  agents and needs no command. It shows the real state of each agent, and a
  second run updates or repairs. The Start menu and the Apps list open it. The
  silent switches of Inno Setup stay.
- The setup refuses a start "as administrator", also with a silent switch: it does
  nothing, and its exit code is 11. 2.1.0 accepted it. An administrator over SSH, or
  a task with the highest privileges, can get 11 too: use an account without these
  rights. An account that always has them (UAC off, the built-in administrator) can
  use `InBand-Setup.exe`, but not winget: winget refuses every elevated shell. The
  silent uninstall (`unins000.exe /VERYSILENT`) does not refuse.
- The state `off` of an agent: you turned InBand off in Codex with `enabled = false`.
  It stays off, also when the path of InBand changes.
- Claude Code wakes an idle session for its mail without
  `--dangerously-load-development-channels`, with a background `Stop` hook. The
  wake has no text of the mail, and has limits.
- OpenCode 2: the tools, the team commands and the wakes, without a port.
- `inband install --json` and `--events`, and `inband agents`.

Changed

- The install writes the Codex MCP server in `config.toml` itself, so it needs no
  Codex CLI. A TOML parser checks the file, and the other settings stay as they are.
- A daemon that does not answer, or that nothing starts, is a failed install, unless
  you ask for `--no-service`.
- On Windows, the Claude Code hook has no quotes, or is in the exec form.
- The waiting hook needs Claude Code 2.1.290.

Fixed

- The hooks of Claude Code did not run on Windows without Git Bash.
- `inband uninstall` removes the files of every release also without a record of the
  install, and keeps the directories that the install did not make.
- A command or a plugin of InBand that you changed is never lost: the install copies
  it before it writes its own, and the uninstall keeps it.
- Without `claude`, the install changes `~/.claude.json` without a rewrite, after a
  copy. It starts again when Claude Code wrote the file in between.
- `inband uninstall` does not ask to run the binary that it removed.
- The install finds `claude` and `codex` in `~/.local/bin` and, on Windows, in the
  directory of npm, when they are not on the `PATH`.

## 2.1.0 (2026-11-28)

Added

- macOS and Windows. The daemon starts at login: launchd agent on macOS, Run
  key on Windows, systemd user service on Linux as before.
- `InBand-Setup.exe` for Windows x86_64. It is not signed.
- `inband uninstall`, and `--purge` to remove the data too.
- `inband start` starts the daemon in the background.
- `inband install --binary` keeps the binary of a package manager where it is.
- The release has `install.sh`, and a build attestation for each file.

Changed

- On Linux, the first install turns on linger, so the daemon runs after the
  logout. An upgrade does not.
- The install stops a daemon that you started by hand, and starts the new one.
  It fails with a message when another program holds the port.
- The daemon sets its data directory to mode 700 and `tokens.env` to mode 600 at
  each start.
- `install.sh` downloads over HTTPS only. It builds from source only in an
  InBand checkout.
- On Windows, InBand uses `USERPROFILE` before `HOME`.

Fixed

- The install and the uninstall keep the key order, the indent and the line
  ends of your JSON files.
- The install keeps your own commands, hooks and `.bak` files. It follows a
  linked settings file and does not replace the link.
- It renames changed v1 files to `.bak` and does not delete them.
- The mailbox of a Claude Code session stays the same when the agent changes
  directory.
- Every link names Melow-code/InBand.
- Rust and the libraries that had security advisories are updated.

## 2.0.0 (2026-10-02)

- One Rust binary replaces the Bun daemon, the shell hooks and the channel
  shim.
- Several teams, with `/lead x`, `/join x` and `/solo`. A new session is solo.
  The mesh routing option and the `claim_lead` tool are removed.
- Each OpenCode session has its own mailbox, through a plugin.
- The daemon checks the session of each call: sending, reading, waiting and
  team commands.
- Codex uses the shim and needs no token in its environment.
- The hooks refuse and report changed InBand command files.

v1 clients cannot talk to a v2 daemon. See
[docs/migration.md](docs/migration.md).

## 1.0.0 (2026-10-02)

- First release. One mailbox for each Claude Code and Codex session, with the
  mail in SQLite.
- The daemon wakes idle sessions: a channel for Claude Code, `codex queue` for
  Codex, `prompt_async` for OpenCode.
- `/lead` selects the lead session.
- `install.sh --client` connects a second machine through an SSH tunnel.
- The daemon listens on loopback only. The hooks sign their requests.
- Installs of the previous name, agent-bridge, migrate.
