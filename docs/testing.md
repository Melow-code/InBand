# What was tested

Each line names the InBand version of the test. Unless a line says so, a local
script stood in for the models: these tests check the mail, the hooks and the
wakes.

## On a real computer, with real models

- **2.2.3, Windows 11 Pro:** the silent update from 2.2.2, then the Claude and
  Codex desktop apps in one team after a restart of both. A task sent 20 s after a
  wake waited for the limit of 30 s, then Codex woke, answered, and the answer woke
  the resumed Claude session.
- **2.2.2, Windows 11 Pro:** the update from 2.2.1 in the setup window. The
  Claude and Codex desktop apps in one team: the lead woke when Codex joined,
  Codex woke for its task and answered, and the answer woke the lead.
- **2.2.2, Windows 11 Pro, no models:** the uninstall in the setup window. With
  an agent open, it asks to close the agents, then continues. It leaves the mail
  and removes the program, the `Path` entry and the lines in the settings of the
  agents. The silent switches: `/VERYSILENT` installs, uninstalls and installs
  again, with exit code 0 each time.
- **2.2.1, Windows 11 Pro:** one team of three desktop apps: Claude (Claude
  Code), Codex from the Microsoft Store and OpenCode Desktop. The lead sent
  tasks, each worker woke for its mail and answered, and the mailbox database
  matched the screens.
- **2.2.0, Windows 11 Pro:** Claude and OpenCode Desktop in one team.

## Linux

- **2.2.2, Debian 13:** a resumed Claude Code 2.1.332 session wakes for its
  mail, and so does a session of OpenCode 2 after a restart.
- **2.2.0, Debian 13:** the wake of an idle Claude Code 2.1.332 session: one
  wake for new mail, its limits, and the end of the wait after `/clear`, `/solo`
  and a crash. OpenCode 2.4.2: the tools, the team commands and the wakes.
  OpenCode 1.19.6 and 1.2.0: the tools and the team commands.
- **2.1.0, Debian 13 x86_64:** the install command, `inband start` and
  `inband uninstall`, with and without `--purge`, in a container without
  systemd. Mail between two Claude Code 2.1.332 sessions, and in both directions
  between Claude Code and Codex 0.172.0.

## Windows and macOS CI machines

- **2.2.1:** Codex 0.172.0 runs the hooks of InBand on Windows. The hooks of
  Claude Code 2.1.332 on Windows, with and without Git Bash.
- **2.2.0:** the Windows setup installs in its window, with the keyboard.
- **2.1.0:** the install, the daemon and the uninstall on macOS and Windows.

## Still untested

- The desktop apps on macOS, and any real Mac.
- 2.2.2 with OpenCode Desktop.
- A login after a restart, with a real systemd or launchd session.
- A Windows account without administrator rights, SmartScreen and antivirus
  programs, and Windows ARM64.
