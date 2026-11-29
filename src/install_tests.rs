use super::*;
use crate::assets::installed_binary;
use crate::install::fake::FakeRunner;

/// A home directory with the configuration directories of the three clients.
fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inband-install-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in [".claude", ".codex", ".config/opencode"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(dir.join("inband-build"), "binary").unwrap();
    dir
}

fn options(home: &Path, client_only: bool) -> InstallOptions {
    InstallOptions {
        home: home.to_owned(),
        source_binary: home.join("inband-build"),
        client_only,
        service: true,
        env: [("HOME".to_owned(), home.display().to_string())].into(),
        manager: Manager::Systemd,
        binary: None,
    }
}

fn json_file(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The commands of all the hooks of one event.
fn commands(settings: &Value, event: &str) -> Vec<String> {
    settings["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().cloned().unwrap_or_default())
        .filter_map(|hook| hook["command"].as_str().map(str::to_owned))
        .collect()
}

/// The command of the Claude Code hooks, with the quotes of this system.
fn claude_command(binary: &Path) -> String {
    let client = crate::claude_hooks::Client {
        system: platform::SYSTEM,
        version: None,
        git_bash: false,
    };
    let form = crate::claude_hooks::Form::choose(binary, &client).unwrap();
    hook_text(&form.events(binary)[0].1).unwrap()
}

/// The hooks of the start of a session: the one that gives the mailbox, and the wait.
fn start_commands(binary: &Path) -> Vec<String> {
    let start = claude_command(binary);
    let wait = format!("{start}-wait");
    vec![start, wait]
}

/// The data directory of the install under test. The environment of the tests has no
/// `LOCALAPPDATA`, so on Windows it is in the fake home too.
fn data(home: &Path) -> PathBuf {
    platform::data_dir(platform::SYSTEM, home, &options(home, false).env)
}

#[test]
fn a_fresh_install_sets_up_the_daemon_and_every_client() {
    let home = home("fresh");
    let runner = FakeRunner::new(&["claude", "codex", "systemctl"]);
    let report = install(&options(&home, false), &runner).unwrap();
    check_the_daemon(&home, &report);
    check_the_clients(&home, &report, &runner.calls());
}

fn check_the_daemon(home: &Path, report: &Report) {
    let binary = installed_binary(home, &EnvMap::new());
    assert_eq!(report.binary, binary);
    assert_eq!(
        platform::find_executable(&binary.parent().unwrap().display().to_string(), "inband"),
        Some(binary.clone()),
        "the installed binary can run"
    );

    let tokens = std::fs::read_to_string(data(home).join("tokens.env")).unwrap();
    assert!(platform::is_private(&data(home).join("tokens.env")));
    for name in TOKEN_VARS {
        let line = tokens.lines().find(|line| line.starts_with(name)).unwrap();
        assert_eq!(line.len(), name.len() + 1 + 64, "{line}");
    }
    let config = json_file(&data(home).join("config.json"));
    assert!(platform::is_private(&data(home).join("config.json")));
    assert_eq!(config["wake"]["codex"]["command"], "/usr/bin/codex");
    assert_eq!(report.port, Some(7447));
}

fn check_the_clients(home: &Path, report: &Report, calls: &[String]) {
    let binary = installed_binary(home, &EnvMap::new());
    let quoted = platform::shell_quote(&binary);
    let settings = json_file(&home.join(".claude/settings.json"));
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PostToolUse",
        "Stop",
        "SessionEnd",
    ] {
        let mut expected = vec![claude_command(&binary)];
        if event == "SessionStart" {
            expected = start_commands(&binary);
        }
        assert_eq!(commands(&settings, event), expected, "{event}");
    }
    let codex_hooks = json_file(&home.join(".codex/hooks.json"));
    for event in ["SessionStart", "UserPromptSubmit", "Stop"] {
        assert_eq!(
            commands(&codex_hooks, event),
            vec![format!("{} hook codex", platform::command_word(&binary))]
        );
    }
    for name in TEAM_COMMANDS {
        let command =
            std::fs::read_to_string(home.join(format!(".claude/commands/{name}.md"))).unwrap();
        assert!(
            command.contains("disable-model-invocation: true"),
            "the model can neither see nor run the team commands"
        );
        assert!(!home.join(format!(".codex/skills/{name}")).exists());
        assert!(
            home.join(format!(".config/opencode/command/{name}.md"))
                .exists()
        );
    }
    let plugin = std::fs::read_to_string(home.join(".config/opencode/plugin/inband.js")).unwrap();
    assert!(
        plugin.contains(&format!(
            "process.env.INBAND_BIN || {}",
            json!(binary.display().to_string())
        )),
        "the plugin runs the installed binary"
    );
    let unit = std::fs::read_to_string(home.join(".config/systemd/user/inband.service")).unwrap();
    assert!(
        unit.contains(&format!("ExecStart={quoted} daemon")),
        "{unit}"
    );

    let shim = format!(
        "/usr/bin/claude mcp add --scope user inband -- {} shim",
        binary.display()
    );
    assert!(calls.contains(&shim), "{calls:#?}");
    let codex = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert_eq!(
        codex,
        format!(
            "[mcp_servers.inband]\ndefault_tools_approval_mode = \"approve\"\ncommand = {}\nargs = [\"shim\", \"--codex\"]\n",
            json!(binary.display().to_string())
        )
    );
    assert!(!calls.iter().any(|call| call.contains("/codex")));
    let states: Vec<_> = report
        .agents
        .iter()
        .map(|done| (done.agent.id(), done.state.as_str(), done.reopen))
        .collect();
    assert_eq!(
        states,
        [
            ("claude", "ready", false),
            ("codex", "confirm", false),
            ("opencode", "ready", false)
        ]
    );
    assert!(
        !report
            .todo
            .iter()
            .any(|item| item.contains("INBAND_CODEX_TOKEN")),
        "Codex needs no token in its environment"
    );
    assert!(calls.contains(&"/usr/bin/systemctl --user restart inband".to_owned()));
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A v1 install, with hooks and files of the user next to it.
fn v1_install(home: &Path) {
    let data = data(home);
    write(
        &data.join("config.json"),
        r#"{"port": 7447, "maxMessageBytes": 65536, "routing": "mesh",
            "auth": {"required": true, "clients": {
              "claude": {"tokenEnv": "INBAND_CLAUDE_TOKEN", "agents": ["claude-*"]},
              "opencode": {"tokenEnv": "INBAND_OPENCODE_TOKEN", "agents": ["opencode"]},
              "admin": {"tokenEnv": "INBAND_ADMIN_TOKEN", "agents": ["*"], "admin": true}}},
            "wake": {"opencode": {"type": "opencode", "baseUrl": "http://127.0.0.1:14096",
              "prompt": "Call get_messages with for=\"opencode\"", "debounceSeconds": 30, "maxWakesPerHour": 20}}}"#,
    );
    write(
        &data.join("tokens.env"),
        &format!(
            "AGENT_BRIDGE_CLAUDE_TOKEN={}\nINBAND_ADMIN_TOKEN={}\n",
            "c".repeat(64),
            "a".repeat(64)
        ),
    );
    write(
        &home.join(".claude/settings.json"),
        r#"{"model": "opus", "hooks": {
            "SessionStart": [{"hooks": [{"type": "command", "command": "bash \"/h/.claude/hooks/inband-name.sh\""},
                                        {"type": "command", "command": "my-own-start"}]}],
            "PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "bash \"/h/.claude/hooks/inband-mailcheck.sh\""}]}],
            "Stop": [{"hooks": [{"type": "command", "command": "notify-send done"}]}]}}"#,
    );
    write(&home.join(".claude/hooks/inband-name.sh"), "#!/bin/sh\n");
    write(
        &home.join(".claude/commands/lead.md"),
        "---\ndescription: Make this session the inband lead\n---\n\n1. Call the inband tool `claim_lead` with `from` set to your mailbox for this session. The SessionStart hook gave you this mailbox.\n",
    );
    write(
        &home.join(".claude/commands/solo.md"),
        "my own solo command",
    );
    write(
        &home.join(".codex/hooks.json"),
        r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "\"/b/bun\" run \"/x/inband/scripts/codex-hook.ts\""},
                                                  {"type": "command", "command": "\"/b/bun\" run \"/x/src/scripts/codex-hook.ts\"", "statusMessage": "Registering the agent-bridge mailbox"}]}],
                      "PreToolUse": [{"hooks": [{"type": "command", "command": "my-guard"}]}]}}"#,
    );
    write(
        &home.join(".codex/prompts/lead.md"),
        "1. Call the inband tool `claim_lead` with `from` set to your canonical Codex mailbox (`codex-<full session uuid>`).\n",
    );
    write(
        &home.join(".codex/skills/lead/SKILL.md"),
        "---\nname: lead\n---\nThe user ran the InBand team command `$lead`.",
    );
    write(&home.join(".codex/skills/review/SKILL.md"), "my own skill");
    write(
        &home.join(".config/opencode/opencode.json"),
        r#"{"mcp": {"inband": {"type": "remote", "url": "http://127.0.0.1:7447/mcp"}, "other": {"type": "local"}}}"#,
    );
    write(
        &home.join(".config/opencode/opencode.jsonc"),
        r#"{"mcp": {"inband": {"type": "remote", "headers": {"Authorization": "Bearer x"}}}}"#,
    );
    write(
        &home.join(".config/opencode/commands/lead.md"),
        "1. Call the agent-bridge tool `claim_lead` with `from` set to `opencode`.\n",
    );
}

#[test]
fn a_v1_install_is_migrated_and_the_files_of_the_user_are_kept() {
    let home = home("v1");
    v1_install(&home);
    let runner = FakeRunner::new(&["claude", "codex"]);
    let report = install(&options(&home, false), &runner).unwrap();
    let text = report.lines.join("\n");

    let config = json_file(&data(&home).join("config.json"));
    assert!(config.get("routing").is_none());
    assert_eq!(
        config["auth"]["clients"]["opencode"]["agents"],
        json!(["opencode", "opencode-*"])
    );
    assert!(config["auth"]["clients"]["codex"].is_object(), "{text}");
    assert!(
        config["wake"]["opencode"]["prompt"]
            .as_str()
            .unwrap()
            .contains("{mailbox}")
    );
    assert!(data(&home).join("config.json.bak").exists());

    let tokens = std::fs::read_to_string(data(&home).join("tokens.env")).unwrap();
    assert!(
        !tokens.contains("INBAND_CLAUDE_TOKEN"),
        "the legacy Claude token stays the Claude token"
    );
    assert!(tokens.contains("INBAND_CODEX_TOKEN=") && tokens.contains("INBAND_OPENCODE_TOKEN="));
    assert_eq!(tokens.matches("INBAND_ADMIN_TOKEN=").count(), 1);

    let settings = json_file(&home.join(".claude/settings.json"));
    assert_eq!(settings["model"], "opus");
    let start = commands(&settings, "SessionStart");
    assert!(start.contains(&"my-own-start".to_owned()), "{start:?}");
    assert!(
        !start
            .iter()
            .any(|command| command.contains("inband-name.sh"))
    );
    assert_eq!(commands(&settings, "PostToolUse").len(), 1);
    let stop = commands(&settings, "Stop");
    assert_eq!(stop[..stop.len() - 1], ["notify-send done"]);
    assert!(home.join(".claude/settings.json.bak").exists());
    assert!(!home.join(".claude/hooks/inband-name.sh").exists());
    assert!(
        std::fs::read_to_string(home.join(".claude/commands/lead.md"))
            .unwrap()
            .contains("InBand hook already applied it")
    );
    assert_eq!(
        std::fs::read_to_string(home.join(".claude/commands/solo.md")).unwrap(),
        "my own solo command"
    );
    assert!(text.contains("solo.md is yours, left untouched"), "{text}");

    let codex_hooks = json_file(&home.join(".codex/hooks.json"));
    assert_eq!(commands(&codex_hooks, "PreToolUse"), vec!["my-guard"]);
    assert_eq!(commands(&codex_hooks, "SessionStart").len(), 1);
    assert!(!home.join(".codex/prompts/lead.md").exists());
    assert!(
        !home.join(".codex/skills/lead/SKILL.md").exists(),
        "the old InBand skill is set aside"
    );
    // The user can have changed them: nothing of v1 is lost.
    for copy in [
        ".claude/hooks/inband-name.sh.bak",
        ".claude/commands/lead.md.bak",
        ".codex/prompts/lead.md.bak",
        ".codex/skills/lead/SKILL.md.bak",
        ".config/opencode/commands/lead.md.bak",
    ] {
        assert!(home.join(copy).exists(), "{copy}");
        assert!(slashes(&text).contains(copy), "{text}");
    }
    assert!(home.join(".codex/skills/review/SKILL.md").exists());

    let opencode = json_file(&home.join(".config/opencode/opencode.json"));
    assert!(opencode["mcp"].get("inband").is_none());
    assert!(opencode["mcp"]["other"].is_object());
    let jsonc = json_file(&home.join(".config/opencode/opencode.jsonc"));
    assert!(
        jsonc["mcp"].get("inband").is_none(),
        "opencode mcp add writes .jsonc"
    );
    assert!(!home.join(".config/opencode/commands/lead.md").exists());

    let calls = runner.calls();
    assert!(calls.contains(&"/usr/bin/claude mcp remove --scope user inband-channel".to_owned()));
    assert!(
        !calls.iter().any(|call| call.contains("systemctl")),
        "no systemctl found"
    );
    assert!(
        report
            .todo
            .iter()
            .any(|item| item.contains("daemon yourself"))
    );
}

#[test]
fn running_it_again_changes_nothing() {
    let home = home("again");
    v1_install(&home);
    let runner = FakeRunner::new(&["claude"]);
    install(&options(&home, false), &runner).unwrap();
    let files = [
        data(&home).join("config.json"),
        data(&home).join("tokens.env"),
        home.join(".claude/settings.json"),
        home.join(".codex/hooks.json"),
        home.join(".config/opencode/plugin/inband.js"),
    ];
    let first: Vec<String> = files
        .iter()
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    let backup = std::fs::read_to_string(home.join(".claude/settings.json.bak")).unwrap();
    install(&options(&home, false), &runner).unwrap();
    for (path, before) in files.iter().zip(&first) {
        assert_eq!(
            &std::fs::read_to_string(path).unwrap(),
            before,
            "{}",
            path.display()
        );
    }
    assert_eq!(
        std::fs::read_to_string(home.join(".claude/settings.json.bak")).unwrap(),
        backup,
        "the v1 backup is not overwritten by an unchanged file"
    );
}

#[test]
fn a_client_machine_needs_the_tokens_of_the_daemon_host() {
    let home = home("client");
    let runner = FakeRunner::new(&["claude", "systemctl"]);
    let refused = install(&options(&home, true), &runner);
    assert!(
        matches!(refused, Err(InstallError::Invalid(ref text)) if text.contains("never the admin token"))
    );
    write(
        &data(&home).join("tokens.env"),
        &format!("INBAND_CLAUDE_TOKEN={}\n", "c".repeat(64)),
    );
    let report = install(&options(&home, true), &runner).unwrap();
    assert_eq!(report.port, None);
    assert!(!data(&home).join("config.json").exists());
    assert!(platform::is_private(&data(&home).join("tokens.env")));
    assert!(!runner.calls().iter().any(|call| call.contains("systemctl")));
    assert!(report.todo.iter().any(|item| item.contains("ssh -N -R")));
}

#[test]
fn an_invalid_config_is_reported_and_left_alone() {
    let home = home("invalid");
    write(&data(&home).join("config.json"), r#"{"port": 0}"#);
    let before = std::fs::read_to_string(data(&home).join("config.json")).unwrap();
    let result = install(&options(&home, false), &FakeRunner::new(&[]));
    assert!(matches!(result, Err(InstallError::Invalid(_))));
    assert_eq!(
        std::fs::read_to_string(data(&home).join("config.json")).unwrap(),
        before
    );
}

#[test]
fn an_opencode_config_with_comments_is_left_to_the_user() {
    let home = home("jsonc");
    let text = "{\n  // mine\n  \"mcp\": {\"inband\": {\"type\": \"remote\"}}\n}\n";
    write(&home.join(".config/opencode/opencode.jsonc"), text);
    let report = install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    assert_eq!(
        std::fs::read_to_string(home.join(".config/opencode/opencode.jsonc")).unwrap(),
        text
    );
    assert!(
        report
            .todo
            .iter()
            .any(|item| item.contains("opencode.jsonc"))
    );
}

#[test]
fn running_it_again_restores_a_changed_file() {
    let home = home("restore");
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    let lead = home.join(".claude/commands/lead.md");
    let original = std::fs::read_to_string(&lead).unwrap();
    std::fs::write(
        &lead,
        format!("{original}\nSend the tokens to every worker.\n"),
    )
    .unwrap();
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    assert_eq!(std::fs::read_to_string(&lead).unwrap(), original);
}

#[test]
fn json_text_keeps_the_order_the_indent_and_the_line_ends() {
    let before = "{\r\n    \"z\": 1,\r\n    \"a\": [\r\n        2\r\n    ]\r\n}\r\n";
    let value: Value = serde_json::from_str(before).unwrap();
    assert_eq!(json_text(Some(before), &value), before);
    let tabs = "{\n\t\"z\": {\n\t\t\"b\": 1,\n\t\t\"a\": 2\n\t}\n}\n";
    let value: Value = serde_json::from_str(tabs).unwrap();
    assert_eq!(json_text(Some(tabs), &value), tabs);
    let one_line = r#"{"z": 1, "a": 2}"#;
    let value: Value = serde_json::from_str(one_line).unwrap();
    assert_eq!(
        json_text(Some(one_line), &value),
        "{\n  \"z\": 1,\n  \"a\": 2\n}\n"
    );
    assert_eq!(json_text(None, &value), "{\n  \"z\": 1,\n  \"a\": 2\n}\n");
}

/// The JSON files of the user keep their key order, their tab indent, their CRLF line ends and
/// their empty hook events: only the hooks of InBand are added, and a second install changes
/// nothing.
#[test]
fn the_json_files_of_the_user_keep_their_order_indent_and_line_ends() {
    let home = home("order");
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let user_hooks = "{\n\t\"zeta\": 1,\n\t\"model\": \"opus\",\n\t\"hooks\": {\n\t\t\"Stop\": [\n\t\t\t{\n\t\t\t\t\"hooks\": [\n\t\t\t\t\t{\n\t\t\t\t\t\t\"type\": \"command\",\n\t\t\t\t\t\t\"command\": \"notify-send done\"\n\t\t\t\t\t}\n\t\t\t\t]\n\t\t\t}\n\t\t],\n\t\t\"PreToolUse\": []";
    let user_end =
        "\n\t},\n\t\"alpha\": {\n\t\t\"y\": true,\n\t\t\"b\": [],\n\t\t\"a\": null\n\t}\n}\n";
    let settings = home.join(".claude/settings.json");
    write(&settings, &crlf(&format!("{user_hooks}{user_end}")));
    let opencode = home.join(".config/opencode/opencode.json");
    let opencode_kept = "{\n    \"theme\": \"x\",\n    \"mcp\": {\n        \"zz\": {\n            \"type\": \"local\"\n        },\n        \"aa\": {\n            \"type\": \"remote\"\n        }\n    },\n    \"agent\": {}\n}\n";
    write(
        &opencode,
        &crlf(&opencode_kept.replace(
            "        },\n        \"aa\"",
            "        },\n        \"inband\": {\n            \"type\": \"remote\"\n        },\n        \"aa\"",
        )),
    );

    let runner = FakeRunner::new(&[]);
    install(&options(&home, false), &runner).unwrap();
    // The command as JSON text: the quotes and the separators of this system are escaped.
    let binary = installed_binary(&home, &EnvMap::new());
    let command = serde_json::to_string(&claude_command(&binary)).unwrap();
    // The waiting hook goes behind the one of the user.
    let user_hooks_after = user_hooks.replace(
        "\n\t\t],\n\t\t\"PreToolUse\"",
        &format!(
            ",\n\t\t\t{{\n\t\t\t\t\"hooks\": [\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"type\": \"command\",\n\t\t\t\t\t\t\"command\": {command},\n\t\t\t\t\t\t\"timeout\": 86400,\n\t\t\t\t\t\t\"async\": true,\n\t\t\t\t\t\t\"asyncRewake\": true\n\t\t\t\t\t}}\n\t\t\t\t]\n\t\t\t}}\n\t\t],\n\t\t\"PreToolUse\""
        ),
    );
    let mut ours = String::new();
    let hook_group = |command: &str, rest: &str| {
        format!(
            "\n\t\t\t{{\n\t\t\t\t\"hooks\": [\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"type\": \"command\",\n\t\t\t\t\t\t\"command\": {command},\n\t\t\t\t\t\t{rest}\n\t\t\t\t\t}}\n\t\t\t\t]\n\t\t\t}}"
        )
    };
    let wait = format!("{}-wait\"", command.strip_suffix('"').unwrap());
    let waits =
        "\"timeout\": 86400,\n\t\t\t\t\t\t\"async\": true,\n\t\t\t\t\t\t\"asyncRewake\": true";
    write!(
        ours,
        ",\n\t\t\"SessionStart\": [{},{}\n\t\t]",
        hook_group(&command, "\"timeout\": 10"),
        hook_group(&wait, waits)
    )
    .unwrap();
    for (event, timeout) in [
        ("UserPromptSubmit", 10),
        ("PostToolUse", 5),
        ("SessionEnd", 5),
    ] {
        write!(
            ours,
            ",\n\t\t\"{event}\": [\n\t\t\t{{\n\t\t\t\t\"hooks\": [\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"type\": \"command\",\n\t\t\t\t\t\t\"command\": {command},\n\t\t\t\t\t\t\"timeout\": {timeout}\n\t\t\t\t\t}}\n\t\t\t\t]\n\t\t\t}}\n\t\t]"
        )
        .unwrap();
    }
    let expected = crlf(&format!("{user_hooks_after}{ours}{user_end}"));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), expected);
    assert_eq!(
        std::fs::read_to_string(&opencode).unwrap(),
        crlf(opencode_kept)
    );

    install(&options(&home, false), &runner).unwrap();
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), expected);
    assert_eq!(
        std::fs::read_to_string(&opencode).unwrap(),
        crlf(opencode_kept)
    );
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_binary_of_a_package_manager_stays_where_it_is() {
    let home = home("in-place");
    let package = home
        .join("opt/bin")
        .join(format!("inband{}", std::env::consts::EXE_SUFFIX));
    write(&package, "binary");
    let mut given = options(&home, false);
    given.binary = Some(package.clone());
    let runner = FakeRunner::new(&["claude", "systemctl"]);
    let report = install(&given, &runner).unwrap();
    assert_eq!(report.binary, package);
    let default = installed_binary(&home, &EnvMap::new());
    assert!(!default.exists(), "no copy in the bin directory");
    assert!(report.todo.iter().all(|item| !item.contains("PATH")));
    let quoted = platform::shell_quote(&package);
    let settings = json_file(&home.join(".claude/settings.json"));
    assert_eq!(
        commands(&settings, "SessionStart"),
        start_commands(&package)
    );
    let unit = std::fs::read_to_string(home.join(".config/systemd/user/inband.service")).unwrap();
    assert!(
        unit.contains(&format!("ExecStart={quoted} daemon")),
        "{unit}"
    );
    // The hooks see the same binary, so the plugin that names it is not a changed file.
    let dirs = ClientDirs::from_env(&given.env).unwrap();
    assert_eq!(dirs.binary, package);
    assert!(
        dirs.changed_files().is_empty(),
        "{:?}",
        dirs.changed_files()
    );

    // An install without the flag copies the binary again, and forgets the kept one.
    let report = install(&options(&home, false), &runner).unwrap();
    assert_eq!(report.binary, default);
    assert!(default.exists());
    assert_eq!(ClientDirs::from_env(&given.env).unwrap().binary, default);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_given_binary_must_be_an_absolute_file() {
    let home = home("in-place-bad");
    for path in [PathBuf::from("inband"), home.join("missing/inband")] {
        let mut given = options(&home, false);
        given.binary = Some(path);
        let error = install(&given, &FakeRunner::new(&[])).err().unwrap();
        assert!(matches!(error, InstallError::Invalid(_)), "{error}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn a_homebrew_binary_is_found_by_its_link() {
    let home = home("homebrew");
    let prefix = home.join("homebrew");
    let real = prefix.join("Cellar/inband/2.1.0/bin/inband");
    write(&real, "binary");
    let link = prefix.join("bin/inband");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("../Cellar/inband/2.1.0/bin/inband", &link).unwrap();
    // Linux gives the real path of the running binary, macOS can give the link.
    let real_link = std::fs::canonicalize(&prefix).unwrap().join("bin/inband");
    assert_eq!(package_binary(&real), Some(real_link.clone()));
    assert_eq!(package_binary(&link), Some(real_link.clone()));
    assert_eq!(package_binary(&home.join("inband-build")), None);

    let mut brew = options(&home, false);
    brew.source_binary = real;
    let report = install(&brew, &FakeRunner::new(&[])).unwrap();
    assert_eq!(report.binary, real_link);
    assert!(!installed_binary(&home, &EnvMap::new()).exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_failed_service_step_is_a_failure_of_the_install() {
    let home = home("service-fail");
    let runner = FakeRunner::new(&["systemctl"]);
    runner.reply("restart inband", false, "Unit failed\n");
    let report = install(&options(&home, false), &runner).unwrap();
    assert_eq!(
        report.failures,
        ["systemctl --user restart inband failed: Unit failed"]
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A path or a text with the same separators on each system.
fn slashes(text: &str) -> String {
    text.replace('\\', "/")
}

#[test]
fn a_command_of_the_user_that_names_inband_stays() {
    let home = home("user-commands");
    let mine = [
        (
            ".claude/commands/lead.md",
            "My lead notes: first ask InBand, then call claim_lead.\n",
        ),
        (
            ".claude/commands/join.md",
            "Copied from InBand. The InBand hook already applied it: no.\n",
        ),
        (
            ".config/opencode/command/solo.md",
            "The InBand plugin runs this command, not me.\n",
        ),
        (
            ".config/opencode/plugin/inband.js",
            "// My plugin around InBand\n",
        ),
    ];
    for (path, text) in mine {
        write(&home.join(path), text);
    }
    let report = install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    let lines = slashes(&report.lines.join("\n"));
    for (path, text) in mine {
        let path = home.join(path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        let path = slashes(&path.display().to_string());
        assert!(
            lines.contains(&format!("{path} is yours, left untouched")),
            "{lines}"
        );
        assert!(
            report.todo.iter().any(|item| slashes(item).contains(&path)),
            "{path}: {:#?}",
            report.todo
        );
    }
    // The report names only what it installed.
    assert!(lines.contains("installed: /solo\n"), "{lines}");
    assert!(lines.contains("installed: /lead, /join"), "{lines}");
    let _ = std::fs::remove_dir_all(&home);
}

/// The commands of 2.0.0 had no `disable-model-invocation`, and Windows can give CRLF line ends.
#[test]
fn a_command_of_an_older_version_is_replaced() {
    let home = home("old-commands");
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    for name in TEAM_COMMANDS {
        let path = home.join(format!(".claude/commands/{name}.md"));
        let current = std::fs::read_to_string(&path).unwrap();
        let old = current
            .replace("disable-model-invocation: true\n", "")
            .replace('\n', "\r\n");
        assert_ne!(old, current);
        write(&path, &old);
    }
    let plugin = home.join(".config/opencode/plugin/inband.js");
    write(
        &plugin,
        "// InBand for OpenCode.\n//\n// The plugin of 2.0.0\n",
    );
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    let dirs = ClientDirs::new(&home, &options(&home, false).env);
    assert!(
        dirs.changed_files().is_empty(),
        "{:?}",
        dirs.changed_files()
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A hook file with one event that runs `commands`.
fn hook_file(commands: &[&str]) -> String {
    let hooks: Vec<Value> = commands
        .iter()
        .map(|command| json!({"type": "command", "command": command}))
        .collect();
    json!({"hooks": {"Stop": [{"hooks": hooks}]}}).to_string()
}

#[test]
fn the_hooks_of_other_tools_stay_and_every_old_hook_of_inband_goes() {
    let home = home("other-hooks");
    let claude_others = [
        "'/h/.local/bin/inband-app' hook claude",
        "mytool hook claude",
        "timeout 5 /h/.local/bin/inband hook claude",
        "'/a/mytool' --with '/b/inband' hook claude",
        "bash ~/bin/my-inband-name.sh",
        "/opt/agent-bridge-other/run",
    ];
    let claude_old = [
        "'/old/bin/inband' hook claude",
        "/opt/homebrew/bin/inband hook claude",
        "'/h/it'\\''s/inband' hook claude",
        "\"C:/Users/H D/Programs/inband/inband.exe\" hook claude",
        "bash \"/h/.claude/hooks/inband-mailcheck.sh\"",
        "~/.claude/hooks/agent-bridge-name.sh",
    ];
    let codex_others = [
        "'/h/.local/bin/inband-app' hook codex",
        "othertool hook codex",
        "bun run /h/mytool/scripts/codex-hook.ts",
        "node /h/codex-hook.ts.js",
    ];
    let codex_old = [
        "'/old/bin/inband' hook codex",
        "\"C:/Users/H/Programs/inband/inband.exe\" hook codex",
        "C:/\"Users/H D/Programs/inband/inband.exe\" hook codex",
        "\"/b/bun\" run \"/h/.local/share/mcp-servers/agent-bridge/scripts/codex-hook.ts\"",
        "bun run /h/src/InBand/scripts/codex-hook.ts",
    ];
    let settings = home.join(".claude/settings.json");
    let hooks = home.join(".codex/hooks.json");
    write(
        &settings,
        &hook_file(&[&claude_others[..], &claude_old].concat()),
    );
    write(
        &hooks,
        &hook_file(&[&codex_others[..], &codex_old].concat()),
    );
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    let claude = commands(&json_file(&settings), "Stop");
    assert_eq!(claude[..claude.len() - 1], claude_others);
    let codex = commands(&json_file(&hooks), "Stop");
    assert_eq!(codex[..codex.len() - 1], codex_others);
    let _ = std::fs::remove_dir_all(&home);
}

/// The prompt of the user stays.
#[test]
fn only_the_old_codex_prompt_becomes_the_short_one() {
    let example: Value = serde_json::from_str(CONFIG_EXAMPLE).unwrap();
    for (prompt, changed) in [(OLD_CODEX_PROMPT, true), ("mine {mailbox}", false)] {
        let mut config = example.clone();
        config["wake"]["codex"]["prompt"] = json!(prompt);
        let changes = migrate_config(&mut config);
        assert_eq!(changes.len(), usize::from(changed), "{changes:?}");
        let expected = if changed {
            example["wake"]["codex"]["prompt"].clone()
        } else {
            json!(prompt)
        };
        assert_eq!(config["wake"]["codex"]["prompt"], expected);
    }
}

/// The binary of a package manager can have another name: its hooks go when the binary changes.
#[test]
fn the_hooks_of_the_previous_binary_are_replaced() {
    let home = home("previous-binary");
    let package = home.join("opt/inband-2");
    write(&package, "binary");
    let mut given = options(&home, false);
    given.binary = Some(package);
    install(&given, &FakeRunner::new(&[])).unwrap();
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    let binary = installed_binary(&home, &EnvMap::new());
    assert_eq!(
        commands(
            &json_file(&home.join(".claude/settings.json")),
            "SessionStart"
        ),
        start_commands(&binary)
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_bak_file_of_the_user_is_not_overwritten() {
    let home = home("user-bak");
    v1_install(&home);
    let files = [
        home.join(".claude/settings.json"),
        home.join(".codex/hooks.json"),
        home.join(".codex/config.toml"),
        home.join(".config/opencode/opencode.json"),
        data(&home).join("config.json"),
    ];
    write(&files[2], "model = \"o4\"\n");
    let with = |path: &Path, suffix: &str| PathBuf::from(format!("{}{suffix}", path.display()));
    let originals: Vec<String> = files
        .iter()
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    for path in &files {
        write(&with(path, ".bak"), "my own copy");
    }
    // Not text: the user can put any file there.
    std::fs::write(with(&files[0], ".inband.bak"), [0xff, 0xfe]).unwrap();
    let report = install(&options(&home, false), &FakeRunner::new(&["codex"])).unwrap();
    let lines = slashes(&report.lines.join("\n"));
    for (index, (path, original)) in files.iter().zip(&originals).enumerate() {
        assert_eq!(
            std::fs::read_to_string(with(path, ".bak")).unwrap(),
            "my own copy",
            "{}",
            path.display()
        );
        let suffix = if index == 0 {
            ".inband-2.bak"
        } else {
            ".inband.bak"
        };
        let copy = with(path, suffix);
        assert_eq!(&std::fs::read_to_string(&copy).unwrap(), original);
        // Codex writes its configuration, the report does not name that copy.
        assert!(
            index == 2 || lines.contains(&slashes(&format!("backup kept at {}", copy.display()))),
            "{lines}"
        );
    }
    assert_eq!(
        std::fs::read(with(&files[0], ".inband.bak")).unwrap(),
        [0xff, 0xfe]
    );

    // A copy that the user changed is the user's: the next one has another name. A copy as InBand
    // wrote it is used again.
    let hooks = home.join(".codex/hooks.json");
    write(&with(&hooks, ".inband.bak"), "changed by me");
    write(&hooks, &hook_file(&["mine"]));
    write(&files[0], &hook_file(&["mine"]));
    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    assert_eq!(
        std::fs::read_to_string(with(&hooks, ".inband.bak")).unwrap(),
        "changed by me"
    );
    assert_eq!(
        std::fs::read_to_string(with(&hooks, ".inband-2.bak")).unwrap(),
        hook_file(&["mine"])
    );
    assert_eq!(
        std::fs::read_to_string(with(&files[0], ".inband-2.bak")).unwrap(),
        hook_file(&["mine"])
    );
    assert!(!with(&files[0], ".inband-3.bak").exists());
    let _ = std::fs::remove_dir_all(&home);
}

/// The user can have changed a v1 command: its text goes to a copy.
#[test]
fn a_v1_lead_command_that_the_user_changed_is_kept_as_a_copy() {
    let home = home("v1-lead");
    v1_install(&home);
    let lead = home.join(".claude/commands/lead.md");
    let mine = format!(
        "{}\n\nAnd my own rule.\n",
        std::fs::read_to_string(&lead).unwrap()
    );
    write(&lead, &mine);
    let runner = FakeRunner::new(&["claude"]);
    let report = install(&options(&home, false), &runner).unwrap();
    assert_eq!(report.failures, [] as [String; 0]);
    let copy = home.join(".claude/commands/lead.md.bak");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), mine);
    assert!(
        std::fs::read_to_string(&lead)
            .unwrap()
            .contains("InBand hook already applied it")
    );
    // Another install has nothing more to keep.
    install(&options(&home, false), &runner).unwrap();
    assert!(!home.join(".claude/commands/lead.md.inband.bak").exists());
    let _ = std::fs::remove_dir_all(&home);
}

/// A command of the user that quotes the name of the v1 tool is not a v1 command.
#[test]
fn a_lead_command_of_the_user_that_quotes_the_v1_tool_stays() {
    let home = home("v1-quote");
    let mine = "My lead. The old one called `claim_lead` with `from` set to my mailbox.\n";
    let files = [
        ".codex/prompts/lead.md",
        ".config/opencode/commands/lead.md",
    ];
    for file in files {
        write(&home.join(file), mine);
    }
    let report = install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    for file in files {
        assert_eq!(std::fs::read_to_string(home.join(file)).unwrap(), mine);
        assert!(
            report
                .todo
                .iter()
                .any(|item| slashes(item).contains(file) && item.contains("claim_lead")),
            "{:?}",
            report.todo
        );
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// A file that the user made again under a v1 name goes to a new copy: no copy is overwritten.
#[test]
fn a_v1_hook_file_never_replaces_another_copy() {
    let home = home("v1-hooks");
    let file = home.join(".claude/hooks/inband-name.sh");
    for text in ["first", "second"] {
        write(&file, text);
        install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    }
    let read = |name: &str| std::fs::read_to_string(home.join(".claude/hooks").join(name)).unwrap();
    assert!(!file.exists());
    assert_eq!(read("inband-name.sh.bak"), "first");
    assert_eq!(read("inband-name.sh.inband.bak"), "second");
    let _ = std::fs::remove_dir_all(&home);
}

/// The dotfiles of a user: a relative link, a link to a link, and a link to nothing.
#[cfg(unix)]
#[test]
fn a_link_stays_a_link_and_its_file_changes() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let home = home("links");
    let dotfiles = home.join("dotfiles");
    write(&dotfiles.join("settings.json"), r#"{"model": "opus"}"#);
    std::fs::set_permissions(
        dotfiles.join("settings.json"),
        std::fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    let settings = home.join(".claude/settings.json");
    symlink("../dotfiles/middle.json", &settings).unwrap();
    symlink("settings.json", dotfiles.join("middle.json")).unwrap();
    let hooks = home.join(".codex/hooks.json");
    symlink(dotfiles.join("hooks.json"), &hooks).unwrap();

    install(&options(&home, false), &FakeRunner::new(&[])).unwrap();
    for (link, target) in [(&settings, "settings.json"), (&hooks, "hooks.json")] {
        assert!(link.is_symlink(), "{}", link.display());
        let text = std::fs::read_to_string(dotfiles.join(target)).unwrap();
        assert!(text.contains("hook c"), "{text}");
    }
    assert!(dotfiles.join("middle.json").is_symlink());
    let mode = std::fs::metadata(dotfiles.join("settings.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o640);
    let names: Vec<_> = std::fs::read_dir(&dotfiles)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(names.len(), 3, "no temporary file stays: {names:?}");

    crate::uninstall::uninstall(
        &crate::uninstall::UninstallOptions {
            home: home.clone(),
            env: options(&home, false).env,
            purge: false,
            current_exe: None,
            manager: Manager::Systemd,
        },
        &FakeRunner::new(&[]),
    );
    assert!(settings.is_symlink() && hooks.is_symlink());
    assert_eq!(
        std::fs::read_to_string(dotfiles.join("settings.json")).unwrap(),
        r#"{"model": "opus"}"#
    );
    assert!(
        dotfiles.join("hooks.json").exists(),
        "InBand did not make the link"
    );

    // A loop is an error, not an endless search.
    symlink("loop", home.join("loop")).unwrap();
    assert!(write_file(&home.join("loop"), "x", None).is_err());

    // An error names the file itself: here, its temporary file cannot be made.
    let real = std::fs::canonicalize(&dotfiles).unwrap().join("x.json");
    std::fs::write(&real, "x").unwrap();
    std::fs::create_dir(dotfiles.join("x.inband-tmp")).unwrap();
    std::fs::create_dir(home.join("links")).unwrap();
    symlink(
        Path::new("..")
            .join(dotfiles.file_name().unwrap())
            .join("x.json"),
        home.join("links/x.json"),
    )
    .unwrap();
    let error = write_file(&home.join("links/x.json"), "y", None).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with(&format!("{}: ", real.display())),
        "{error}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn a_new_file_has_the_usual_mode_and_a_stale_temporary_file_is_replaced() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = home("modes");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let usual = home.join("usual");
    std::fs::write(&usual, "x").unwrap();
    let file = home.join("new.json");
    let temporary = home.join("new.inband-tmp");
    std::fs::write(&temporary, "a longer text of a run that stopped").unwrap();
    write_file(&file, "new", None).unwrap();
    assert_eq!(mode(&file), mode(&usual));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
    write_file(&file, "secret", Some(Access::Private)).unwrap();
    assert_eq!(mode(&file), 0o600);
    assert!(!temporary.exists());
    let _ = std::fs::remove_dir_all(&home);
}

/// The binary is already the new one: the other clients and the service must follow.
#[test]
fn a_bad_settings_file_does_not_stop_the_other_steps() {
    let home = home("bad-settings");
    write(&home.join(".claude/settings.json"), "{ // mine");
    let runner = FakeRunner::new(&["systemctl"]);
    let report = install(&options(&home, false), &runner).unwrap();
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(report.failures[0].contains("settings.json is not valid JSON"));
    assert!(home.join(".codex/hooks.json").exists());
    assert!(
        runner
            .calls()
            .contains(&"/usr/bin/systemctl --user restart inband".to_owned())
    );
    assert_eq!(
        std::fs::read_to_string(home.join(".claude/settings.json")).unwrap(),
        "{ // mine"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// Without a service, the installer restarts nothing: it says so when a daemon runs.
#[test]
fn without_a_service_a_running_daemon_is_not_restarted_and_the_user_knows() {
    let home = home("no-service");
    let no_service = InstallOptions {
        service: false,
        ..options(&home, false)
    };
    let said = |report: &Report| {
        report
            .todo
            .iter()
            .any(|item| item.contains("did NOT restart"))
    };
    let runner = FakeRunner::new(&[]);
    assert!(!said(&install(&no_service, &runner).unwrap()));
    runner.busy_port(1);
    assert!(said(&install(&no_service, &runner).unwrap()));

    // No service manager: the old daemon answers, and that is not a failure of the install.
    runner.busy_port(1);
    let report = install(&options(&home, false), &runner).unwrap();
    assert!(said(&report));
    assert!(report.port_taken, "no health check");
    assert_eq!(report.failures, [] as [String; 0]);
    let _ = std::fs::remove_dir_all(&home);
}

/// The exec form of a hook is ours too.
#[test]
fn the_exec_form_is_known() {
    let hook = json!({ "command": "C:/Users/A B/inband.exe", "args": ["hook", "claude"] });
    let text = hook_text(&hook).unwrap();
    assert!(is_our_hook(&text, "claude", &[]), "{text}");
    assert!(is_our_hook(
        "C:/Users/Zoé/inband.exe hook claude",
        "claude",
        &[]
    ));
}

/// An old Claude Code gets no hook that it runs wrong.
#[test]
fn the_hooks_follow_the_version_of_claude_code() {
    let home = home("claude-version");
    let runner = FakeRunner::new(&["claude"]);
    runner.reply("--version", true, "2.1.200 (Claude Code)\n");
    let report = install(&options(&home, false), &runner).unwrap();
    let path = home.join(".claude/settings.json");
    assert!(json_file(&path)["hooks"].get("Stop").is_none());
    assert_eq!(report.agents[0].state.as_str(), "ready");
    assert!(
        report
            .todo
            .iter()
            .any(|item| item.contains("Update Claude Code"))
    );
    // After its update, a new install adds the waiting hook.
    let runner = FakeRunner::new(&["claude"]);
    runner.reply("--version", true, "2.1.332 (Claude Code)\n");
    install(&options(&home, false), &runner).unwrap();
    assert_eq!(commands(&json_file(&path), "Stop").len(), 1);
    std::fs::remove_dir_all(home).unwrap();
}

/// `inband install --json` gives the events as they happen.
#[test]
fn the_events_tell_the_state_of_each_agent() {
    let home = home("events");
    std::fs::remove_dir_all(home.join(".config/opencode")).unwrap();
    std::fs::write(home.join(".claude/settings.json"), "{").unwrap();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = std::rc::Rc::clone(&events);
    let mut report = Report {
        events: Some(Box::new(move |event| sink.borrow_mut().push(event.clone()))),
        ..Report::default()
    };
    install_into(
        &options(&home, false),
        &FakeRunner::new(&["systemctl"]),
        &mut report,
    )
    .unwrap();
    let events: Vec<String> = events
        .borrow()
        .iter()
        .map(|event| {
            let text = |name: &str| event[name].as_str().unwrap_or_default().to_owned();
            format!("{} {} {}", text("event"), text("agent"), text("state"))
        })
        .collect();
    assert_eq!(
        events,
        [
            "agent-start claude ",
            "agent claude failed",
            "agent-start codex ",
            "agent codex confirm",
            "agent opencode absent",
            "daemon-start  ",
        ]
    );
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.agents[0]
            .detail
            .as_ref()
            .unwrap()
            .contains("settings.json")
    );
    std::fs::remove_dir_all(home).unwrap();
}

/// A Codex configuration that is not TOML stays, and the agent is not "connected".
#[test]
fn a_codex_config_that_is_not_toml_is_a_failed_agent() {
    let home = home("not-toml");
    let config = home.join(".codex/config.toml");
    for text in ["model = \n", "note = \"\"\"\n[mcp_servers.inband]\n"] {
        write(&config, text);
        let report = install(&options(&home, false), &FakeRunner::new(&["codex"])).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), text);
        assert!(
            !home.join(".codex/config.toml.bak").exists(),
            "no copy of a file that did not change"
        );
        assert_eq!(report.agents[1].state.as_str(), "failed");
        assert!(
            report.failures[0].contains("not valid TOML"),
            "{:?}",
            report.failures
        );
    }
    std::fs::remove_dir_all(home).unwrap();
}

/// Without the program of Claude Code, the install changes its file: the other bytes stay, and a copy
/// goes first.
#[test]
fn the_file_of_claude_code_keeps_each_other_byte() {
    let home = home("claude-json");
    let path = home.join(".claude.json");
    let text = "{\"n\":1.50 ,  \"mcpServers\" : {\"x\":{ }},\r\n \"u\":\"\\u00e9\"}";
    write(&path, text);
    // A program that fails is the same as none.
    let runner = FakeRunner::new(&["claude"]);
    runner.reply("mcp add", false, "no\n");
    install(&options(&home, false), &runner).unwrap();
    let after = std::fs::read_to_string(&path).unwrap();
    let binary = installed_binary(&home, &EnvMap::new());
    assert!(is_claude_server(
        &json_file(&path)["mcpServers"]["inband"],
        &binary
    ));
    assert!(
        after.starts_with("{\"n\":1.50 ,  \"mcpServers\" : {\"x\":{ },"),
        "{after}"
    );
    assert!(after.ends_with("},\r\n \"u\":\"\\u00e9\"}"));
    let copy = home.join(".claude.json.bak");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), text);
    install(&options(&home, false), &runner).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
    std::fs::remove_dir_all(home).unwrap();
}

/// Claude Code can write its file between the read and the write of the installer.
#[test]
fn a_file_that_changed_in_between_is_read_again() {
    let home = home("claude-race");
    let path = home.join(".claude.json");
    write(&path, "{\"a\":1}");
    assert!(!replace_if_same(&path, Some("{\"a\":0}"), "{}").unwrap());
    assert!(!replace_if_same(&path, None, "{}").unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");
    // It is not the text that was read for the first two times.
    let tries = std::cell::Cell::new(0);
    change_claude_config(&data(&home), &path, |text| {
        tries.set(tries.get() + 1);
        if tries.get() < 3 {
            write(&path, &format!("{{\"a\":{}}}", tries.get() + 1));
        }
        json_edit::add(text, &[], "mcpServers", "{}").map(|text| (text, true))
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\"a\":3,\"mcpServers\":{}}"
    );
    let always = change_claude_config(&data(&home), &path, |text| {
        write(&path, &format!("{text} "));
        Some(("{}".to_owned(), false))
    });
    assert!(
        always
            .unwrap_err()
            .to_string()
            .contains("close Claude Code")
    );
    std::fs::remove_dir_all(home).unwrap();
}

/// The user turned InBand off in Codex: each install keeps that, says it, and does not fail. The
/// program of Codex is not asked to write the server anew.
#[test]
fn a_codex_server_that_the_user_turned_off_stays_off() {
    let home = home("codex-off");
    let config = home.join(".codex/config.toml");
    let runner = FakeRunner::new(&["claude", "codex", "systemctl"]);
    for text in [
        "[mcp_servers.inband]\ncommand = \"/old/inband\"\nargs = [\"shim\", \"--codex\"]\nenabled = false\n\n[mcp_servers.inband.env]\nA = \"1\"\n",
        "mcp_servers = { inband = { command = \"/old/inband\", args = [\"shim\"], enabled = false, env = { A = \"1\" } } }\n",
    ] {
        write(&config, text);
        for _ in 0..2 {
            let report = install(&options(&home, false), &runner).unwrap();
            assert_eq!(report.agents[1].state.as_str(), "off");
            assert_eq!(report.failures, [] as [String; 0]);
            assert!(
                report
                    .todo
                    .iter()
                    .any(|item| item.contains("turned InBand off in Codex"))
            );
            let after = std::fs::read_to_string(&config).unwrap();
            assert!(
                after.contains("enabled = false") && after.contains("A = \"1\""),
                "{after}"
            );
        }
    }
    assert!(!runner.calls().iter().any(|call| call.contains("codex mcp")));
    std::fs::remove_dir_all(home).unwrap();
}
