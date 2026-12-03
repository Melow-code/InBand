# InBand

[![CI](https://github.com/Melow-code/InBand/actions/workflows/ci.yml/badge.svg)](https://github.com/Melow-code/InBand/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Melow-code/InBand)](https://github.com/Melow-code/InBand/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**A team of coding agents on your computer: Claude Code, Codex and OpenCode send
each other tasks and results.**

You talk to one session, the lead. It hands work to the other sessions, they do
it and report back. An idle session wakes up when its mail arrives.

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/demo-still.png">
  <img src="docs/demo.webp" alt="Animation in two parts. First, a cursor copies messages between Claude Code, Codex and OpenCode, faster and faster. Then cables connect the three. The lead, Claude Code, gets one request. OpenCode writes the code, Codex writes and runs the tests. One test fails, the lead sends it back, OpenCode fixes it, and the three tests pass.">
</picture>

*An illustration of a team with a lead and two workers.*

[Install](#install) · [Start a team](#start-a-team) · [Clients](#clients) ·
[Limits](#limits) · [Uninstall](#uninstall) · [Reference](docs/reference.md)

## Install

**Windows** (x86_64): download `InBand-Setup.exe` from the
[latest release](https://github.com/Melow-code/InBand/releases/latest) and
double-click it. One window, in English or French, finds your agents and
connects them. If SmartScreen shows a warning, click "More info", then
"Run anyway".

<a href="https://slint.dev"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/made-with-slint-dark.svg">
  <img src="docs/made-with-slint-light.svg" alt="Made with Slint" height="60">
</picture></a>

**Linux and macOS** (x86_64 or ARM64):

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/Melow-code/InBand/releases/latest/download/install.sh | sh
```

The script downloads the latest release, checks its SHA-256 and runs
`inband install`. That command connects every client it finds and starts the
daemon at login. The
[installer reference](docs/reference.md#installer) lists every file it touches.

The first time Codex opens after the install, it asks you to review the hooks of
InBand: accept them.

To upgrade, install again.

## Start a team

1. Open two agent sessions, for example Claude Code in one terminal and Codex
   in another. In Codex, send one message first.
2. In the first one, type `/lead demo`. In the second one, type `/join demo`
   (`$join demo` in Codex).
3. Ask the lead for something, for example:

   ```
   Ask the worker of my team to write the tests for src/parser.rs, then review them.
   ```

The worker wakes, reads its mail, does the work and answers. The answer wakes
the lead. Each client may ask you once to approve the InBand tools.

| Command      | Claude Code, OpenCode | Codex     |
| ------------ | --------------------- | --------- |
| Lead team x  | `/lead x`             | `$lead x` |
| Join team x  | `/join x`             | `$join x` |
| Leave        | `/solo`               | `$solo`   |

- A team has one lead and any number of workers, from any client.
- Workers write to their lead, the lead writes to its workers.
- You put each session in its team.

The agents get five MCP tools: `send_message`, `wait_for_messages`,
`get_messages`, `get_history` and `ping`. InBand stores the mail in SQLite on
your computer.

## Clients

| Client      | Terminal | Desktop app                                     |
| ----------- | -------- | ----------------------------------------------- |
| Claude Code | yes      | yes (Claude desktop app)                        |
| Codex       | yes      | yes (Microsoft Store, or `/Applications` on macOS) |
| OpenCode    | yes      | yes                                             |

Claude Code, Codex and OpenCode worked together in one team through their
desktop apps on Windows 11. [docs/testing.md](docs/testing.md) lists what was
tested, on which system and with which version.

## Limits

- **Each wake is one turn of the model**, with its cost. A session wakes at most
  once in 30 s and 20 times in an hour.
- **Codex** asks you to accept the hooks of InBand once, and again when an
  update changes them. Its wakes need `codex queue`: the CLI, or the desktop app
  while it runs.
- **OpenCode 1** must start with `opencode --port 14096`.
- **Claude Code** after `/clear` starts a new, solo mailbox: type `/lead x` or
  `/join x` again.
- **Security:** each request is signed for its session. An agent that runs shell
  commands as you can read the tokens. See the
  [security model](docs/reference.md#security).

Agents on another machine: see [client machines](docs/reference.md#client-machines).

## Uninstall

```sh
inband uninstall           # keeps the tokens, the config and the mail
inband uninstall --purge   # removes them too
```

Close your agents first. On Windows, you can also use the Apps list in the
settings.

## Documentation

- [docs/reference.md](docs/reference.md): tools, teams, wakes, configuration,
  security model.
- [docs/testing.md](docs/testing.md): what was tested.
- [docs/migration.md](docs/migration.md): moving a v1 install to v2.
- [CHANGELOG.md](CHANGELOG.md) · [SECURITY.md](SECURITY.md)

To check that the release workflow built a file:
`gh attestation verify <file> --repo Melow-code/InBand`.

## Development

From a checkout, `./install.sh` builds InBand with Rust.

```sh
cargo test                                  # tests, attack tests included
cargo clippy --all-targets -- -D warnings   # lints
cargo fmt --check
```

## License

[MIT](LICENSE)
