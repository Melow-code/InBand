# InBand

[![CI](https://github.com/Melow-code/InBand/actions/workflows/ci.yml/badge.svg)](https://github.com/Melow-code/InBand/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

InBand carries mail between the coding agent sessions on your computer:
Claude Code, Codex and OpenCode. One session is the lead. It sends tasks to
the other sessions and gets their results back.

It is for people who run several agent sessions at the same time, with more
than one client. If you use only Claude Code, look first at its built-in
[cross-session messaging](https://code.claude.com/docs/en/cross-session-messaging).

1. Install InBand. It connects the clients that it finds.
2. Type `/lead demo` in one session and `/join demo` in another one.
3. Tell the lead what to ask the other session.

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/demo-still.png">
  <img src="docs/demo.webp" alt="Animation in two parts. First, a cursor copies messages between Claude Code, Codex and OpenCode, faster and faster. Then cables connect the three. The lead, Claude Code, gets one request. OpenCode writes the code, Codex writes and runs the tests. One test fails, the lead sends it back, OpenCode fixes it, and the three tests pass.">
</picture>

*An illustration of a team with a lead and two workers, not a recording.*

[Install](#install) · [First run](#first-run) · [Teams](#teams) ·
[Limits](#limits) · [Uninstall](#uninstall) · [Reference](docs/reference.md)

```mermaid
flowchart LR
    user([User]) --- lead["Claude Code<br/>lead"]
    lead <-->|shim| daemon[("InBand<br/>daemon + SQLite")]
    daemon <-->|shim + hooks| w1["Claude Code<br/>worker"]
    daemon <-->|shim + codex queue| w2["Codex<br/>worker"]
    daemon <-->|plugin| w3["OpenCode<br/>worker"]
```

## Install

**Linux and macOS** (x86_64 or ARM64):

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/Melow-code/InBand/releases/latest/download/install.sh | sh
```

It downloads the binary of the latest release, checks its SHA-256 and runs
`inband install`. From a checkout (`git clone https://github.com/Melow-code/InBand`),
`./install.sh` builds InBand with Rust instead.

**Windows** (x86_64): run `InBand-Setup.exe` from the
[latest release](https://github.com/Melow-code/InBand/releases/latest). It
connects your agents in one window, in French or in English, with no command to
type. It does not need administrator rights. The file is not signed, so
SmartScreen can show a warning. Start it with a double click: it refuses to run as
administrator.

<a href="https://slint.dev"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/made-with-slint-dark.svg">
  <img src="docs/made-with-slint-light.svg" alt="Made with Slint" height="60">
</picture></a>

`inband install`:

- installs the binary (`~/.local/bin/inband`, or
  `%LOCALAPPDATA%\Programs\inband` on Windows), and the tokens and the config
  (`~/.local/share/mcp-servers/inband`, or `%LOCALAPPDATA%\inband`);
- connects every client it finds: hooks, MCP server or plugin, and the team
  commands. Your settings files keep their order and their format;
- lets Codex use the InBand tools without approval prompts;
- starts the daemon and starts it again at login: a systemd user service on
  Linux, a launchd agent on macOS, a Run key on Windows. On Linux, the first
  install also turns on linger, so the daemon runs after you log out.

Read the lines below "Still to do" at the end of its output, if there are any.
When Codex opens, it asks you to review the hooks of InBand: accept them. Without
systemd, the install says that the daemon does not run:
start the daemon with `inband start`.

To upgrade, install again. A v1 install migrates, see
[docs/migration.md](docs/migration.md).

To check that the release workflow of this repository built a file:
`gh attestation verify <file> --repo Melow-code/InBand`. The SHA-256 sums only
detect a broken download.

Agents on another machine than the daemon: see
[client machines](docs/reference.md#client-machines).

## First run

This example uses two Claude Code sessions.

1. Open Claude Code in two terminals, in two different directories.

2. In the first session, type `/lead demo`. In the second one, type
   `/join demo`. The first session wakes: it has a notice in its mail.

3. In the first session, type:

   ```
   Use InBand to ask the worker of my team for the name of its directory.
   ```

   Claude Code can ask you to approve the InBand tools, in both sessions.

4. The second session wakes, reads its mail and answers. The answer wakes the
   first session in the same way.

To use Codex as the worker, start `codex`, send one message, trust the InBand
hooks when Codex asks, then type `$join demo`. The daemon wakes Codex when mail
arrives. Codex 0.172.0 needs no other option.

## Teams

| Command      | Claude Code, OpenCode | Codex          |
| ------------ | --------------------- | -------------- |
| Lead team x  | `/lead x`             | `$lead x`      |
| Join team x  | `/join x`             | `$join x`      |
| Leave        | `/solo`               | `$solo`        |

- A session is solo, out of every team, until you put it in one. A solo session
  neither sends nor receives mail.
- Each team has one lead. Workers write only to their lead, the lead writes to
  its workers, and no mail crosses teams. A team can mix clients.
- A new lead turns the previous lead of the team into a worker.
- Only you change teams. A hook (the plugin in OpenCode) sees what you type and
  applies the command. No tool does it, and mail cannot do it.

The agents use these tools:

```
send_message        # send to a mailbox of your team, or to "all" (the lead only)
wait_for_messages   # block until mail arrives
get_messages        # read the unread mail and mark it as read
get_history         # the mail you sent and received
ping                # the agents, their teams, roles and unread mail
```

SQLite stores the mail on your computer. It stays unread until `get_messages`.

## Limits

Claude Code:

- An idle session of a team wakes for its mail, with a background hook. At most
  one wake in 30 s and 20 in an hour for a session. A wake is one turn of the model. See
  [waking idle sessions](docs/reference.md#waking-idle-sessions).
- The text of the mail is in the answer of `get_messages`, not in the wake. With
  `--dangerously-load-development-channels server:inband`, a research preview of
  Claude Code, the mail appears in the session as it arrives instead.
- After `/clear`, the session has a new mailbox and is solo. Type `/lead x` or
  `/join x` again.

Codex: accept the hooks of InBand once, and again when an update changes them. The
wakes need a Codex with the `codex queue` command: the CLI, or the desktop application
from the Microsoft Store or `/Applications`, while it runs.

OpenCode:

- OpenCode 2 wakes its sessions itself: those used since it started, and of the last 20
  of each open project, those in a team.
- Start OpenCode 1 with `opencode --port 14096`, so the daemon can wake it.

Security:

- Each request is signed for its session, and the daemon checks it. A worker
  cannot write as the lead through the tools.
- InBand does not isolate the processes of one user. An agent that runs shell
  commands as you can read the tokens and sign any request. See
  [the security model](docs/reference.md#security).

What was tested with 2.2.0, with a local script in place of the models:

- The wake of an idle Claude Code 2.1.332 session on Debian 13: one wake for new
  mail, its limits, and the end of the wait after `/clear`, `/solo` and a crash.
- OpenCode 2.4.2 on Debian 13: the tools, the team commands and the wakes. OpenCode
  1.19.6 and 1.2.0: the tools and the team commands.
- The hooks in Claude Code 2.1.332 on Windows, with and without Git Bash, and in
  Codex 0.172.0 on Windows (2.2.1).
- The Windows setup on a CI machine: an install in its window, with the keyboard.
- Not tested on Windows yet: the uninstall in the window, and the silent switches
  of the new setup.

What was tested with 2.1.0:

- Tested on Debian 13, x86_64: the install command, `inband start` and
  `inband uninstall`, with and without `--purge`, in a container without
  systemd. Also mail between two Claude Code 2.1.332 sessions, and in both
  directions between Claude Code and Codex 0.172.0. A local script replaced the
  models, so this test says nothing about how well a model uses the tools.
- Tested on CI machines: the install, the daemon and the uninstall on macOS and
  Windows.
- Not tested: a login after a restart, SmartScreen and antivirus programs, a
  Windows account without administrator rights, a real systemd or launchd session
  on a user's computer, Windows ARM64, and a wake in the Codex application.

## Uninstall

```sh
inband uninstall           # keeps the tokens, the config and the mail
inband uninstall --purge   # removes them too
```

Select one of the two commands: both remove the binary that `inband install`
copied. On Windows, you can also use the Apps list in the settings. Its
uninstaller asks if it must remove the data.

Close your agents first. The command stops the daemon and removes the service,
the hooks, the MCP servers, the team commands and the plugin. Your own settings
stay.

## Documentation

- [docs/reference.md](docs/reference.md): tools, teams, configuration,
  environment variables, security model, limits.
- [docs/migration.md](docs/migration.md): moving a v1 install to v2.
- [CHANGELOG.md](CHANGELOG.md): the versions.
- [SECURITY.md](SECURITY.md): how to report a vulnerability.

## Development

```sh
cargo test                                  # tests, attack tests included
cargo clippy --all-targets -- -D warnings   # lints
cargo fmt --check
```

## License

[MIT](LICENSE)
