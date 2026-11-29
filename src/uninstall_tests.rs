use serde_json::json;

use super::*;
use crate::install::fake::FakeRunner;
use crate::install::{InstallOptions, install};

/// A home directory of a user of the three clients. It goes at the end of the test.
struct Home {
    dir: PathBuf,
    manager: Manager,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const CLAUDE: &str = r#"{"model": "opus", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "notify-send done"}]}], "SessionStart": [{"hooks": [{"type": "command", "command": "my-own-start"}]}], "PreToolUse": []}, "cost": 1.50}"#;
const CODEX: &str = "{\r\n\t\"version\": 2,\r\n\t\"hooks\": { \"Stop\": [] }\r\n}";
const CODEX_CONFIG: &str =
    "model = \"o4\"\n# my comment\n\n[mcp_servers.other]\ncommand = \"x\"\n\n\n";
const CODEX_TABLE: &str =
    "\n[mcp_servers.inband]\ncommand = \"/b/inband\"\nargs = [\"shim\", \"--codex\"]\n";
const CLAUDE_SERVER: &str = r#"{"numStartups": 3, "mcpServers": {"inband": {"type": "stdio", "command": "/b/inband", "args": ["shim"]}, "mine": {"command": "x"}}}"#;

impl Home {
    fn new(name: &str, manager: Manager) -> Self {
        let dir =
            std::env::temp_dir().join(format!("inband-uninstall-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in [".claude", ".codex", ".config/opencode"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("inband-build"), "binary").unwrap();
        Self { dir, manager }
    }

    fn env(&self) -> EnvMap {
        [
            ("HOME".to_owned(), self.dir.display().to_string()),
            ("USER".to_owned(), "dev".to_owned()),
        ]
        .into()
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.path(path)).unwrap()
    }

    fn data(&self) -> PathBuf {
        data_dir(&self.dir, &self.env())
    }

    fn binary(&self) -> PathBuf {
        crate::assets::installed_binary(&self.dir, &self.env())
    }

    fn install_options(&self) -> InstallOptions {
        InstallOptions {
            home: self.dir.clone(),
            source_binary: self.path("inband-build"),
            client_only: false,
            service: true,
            env: self.env(),
            manager: self.manager,
            binary: None,
        }
    }

    fn install(&self) {
        let report = install(&self.install_options(), &runner()).unwrap();
        assert_eq!(report.failures, [] as [String; 0]);
    }

    fn options(&self, purge: bool) -> UninstallOptions {
        UninstallOptions {
            home: self.dir.clone(),
            env: self.env(),
            purge,
            current_exe: None,
            manager: self.manager,
        }
    }

    fn uninstall(&self, purge: bool, runner: &FakeRunner) -> Report {
        uninstall(&self.options(purge), runner)
    }

    /// The files of the user before the install.
    fn user_files(&self) {
        self.write(".claude/settings.json", CLAUDE);
        self.write(".claude/commands/solo.md", "my own command");
        self.write(".codex/hooks.json", CODEX);
        self.write(".codex/config.toml", CODEX_CONFIG);
        self.write(".config/opencode/plugin/mine.js", "mine");
    }

    /// Every file under the home, with its text.
    fn files(&self) -> Vec<(PathBuf, String)> {
        let mut files = Vec::new();
        let mut dirs = vec![self.dir.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap();
                    files.push((path, text));
                }
            }
        }
        files.sort();
        files
    }
}

/// The programs of the three systems. All commands succeed.
fn runner() -> FakeRunner {
    let runner = FakeRunner::new(&[
        "claude",
        "codex",
        "systemctl",
        "loginctl",
        "launchctl",
        "id",
        "powershell",
        "ps",
        "sh",
    ]);
    runner.reply("show-user dev", true, "no\n");
    runner.reply("id -u", true, "501\n");
    runner.reply("$add = $true", true, "inband:added\r\n");
    runner.reply("$add = $false", true, "inband:removed\r\n");
    runner.reply("$value = ''", true, "inband:removed\r\n");
    runner.reply("Run')", true, "inband:set\r\n");
    runner.reply("Win32_Process -Filter \"Name", true, "inband:daemons 7\r\n");
    runner.reply("Win32_Process -Filter", true, "inband:stopped 1\r\n");
    runner.reply("MethodName Create", true, "inband:started 7\r\n");
    runner
}

fn ok(report: &Report) {
    assert_eq!(report.failures, [] as [String; 0]);
}

const MANAGERS: [(&str, Manager); 3] = [
    ("systemd", Manager::Systemd),
    ("launchd", Manager::Launchd),
    ("run-key", Manager::RunKey),
];

#[test]
fn install_then_uninstall_gives_every_file_back_on_each_system() {
    for (name, manager) in MANAGERS {
        let home = Home::new(&format!("full-{name}"), manager);
        home.user_files();
        let before = home.files();
        home.install();
        assert!(home.binary().exists());
        assert!(home.read(".claude/settings.json").contains("hook claude"));
        assert!(home.path(".claude/settings.json.bak").exists());
        // A second install keeps what the first one recorded.
        home.install();

        let report = home.uninstall(true, &runner());
        ok(&report);
        assert_eq!(home.files(), before, "{name}: {:#?}", report.lines);
        assert!(!home.data().exists() && !home.binary().exists());

        // Again: nothing to do, and nothing changes.
        let again = runner();
        ok(&home.uninstall(true, &again));
        assert_eq!(home.files(), before);
        assert!(!again.calls().iter().any(|call| call.contains("mcp remove")
            || call.contains("disable")
            || call.contains("$add")));
    }
}

#[test]
fn each_system_undoes_its_service() {
    for (name, manager) in MANAGERS {
        let home = Home::new(&format!("service-{name}"), manager);
        home.install();
        let runner = runner();
        let report = home.uninstall(false, &runner);
        ok(&report);
        let calls = runner.calls();
        let expected: &[&str] = match manager {
            Manager::Systemd => &[
                "systemctl --user disable --now inband",
                "loginctl disable-linger dev",
            ],
            Manager::Launchd => &["launchctl bootout gui/501/cc.melow.inband"],
            Manager::RunKey => &["$value = ''", "Win32_Process -Filter", "$add = $false"],
        };
        for part in expected {
            assert!(
                calls.iter().any(|call| call.contains(part)),
                "{name}: {part}: {calls:#?}"
            );
        }
        assert!(
            !home.path(".config/systemd/user/inband.service").exists()
                && !home
                    .path("Library/LaunchAgents/cc.melow.inband.plist")
                    .exists()
        );
        // The daemon stops before its files go: the service is the first step.
        assert!(report.lines[0].contains("Daemon service"));
        assert!(
            home.data().join("tokens.env").exists(),
            "no purge, the data stays"
        );
        let lines = report.lines.join("\n");
        // The command is gone: the user cannot run it again.
        assert!(!lines.contains("--purge") && lines.contains("Delete this directory"));
        assert!(!home.data().join(STATE_FILE).exists(), "nothing to undo");
        ok(&home.uninstall(true, &runner));
        assert!(!home.data().exists());
    }
}

#[test]
fn without_an_install_nothing_changes() {
    for (name, manager) in MANAGERS {
        let home = Home::new(&format!("none-{name}"), manager);
        home.user_files();
        home.write(
            ".claude.json",
            r#"{"mcpServers":{"inband":{"type":"http","url":"http://127.0.0.1:7447/mcp"}},"x":1}"#,
        );
        let before = home.files();
        let runner = runner();
        ok(&home.uninstall(true, &runner));
        assert_eq!(home.files(), before);
        assert!(!home.data().exists());
        assert!(!runner.calls().iter().any(|call| call.contains("systemctl")
            || call.contains("linger")
            || call.contains("mcp")));
    }
}

#[test]
fn what_the_user_changed_after_the_install_stays() {
    let home = Home::new("edited", Manager::Systemd);
    home.user_files();
    home.install();
    let mut settings: Value = serde_json::from_str(&home.read(".claude/settings.json")).unwrap();
    settings["model"] = json!("sonnet");
    settings["hooks"]["SessionStart"][1]["hooks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": "command", "command": "'/x/inband-app' hook claude"}));
    home.write(
        ".claude/settings.json",
        serde_json::to_string_pretty(&settings).unwrap().as_str(),
    );
    home.write(
        ".codex/config.toml",
        &format!("{CODEX_CONFIG}{CODEX_TABLE}default_tools_approval_mode = \"approve\"\n\n[mcp_servers.inband.env]\nX = \"[1]\"\n\n# of mine\n[mine]\na = 1\n"),
    );
    home.write(".claude/settings.json.bak", "my own copy");
    ok(&home.uninstall(false, &runner()));

    let text = home.read(".claude/settings.json");
    let after: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(after["model"], "sonnet");
    let start = serde_json::to_string(&after["hooks"]["SessionStart"]).unwrap();
    assert!(
        start.contains("my-own-start") && start.contains("inband-app"),
        "{start}"
    );
    assert!(
        !text.contains("inband' hook") && !text.contains("inband.exe"),
        "{text}"
    );
    assert!(!text.ends_with('\n'), "the user's editor wrote no line end");
    assert_eq!(home.read(".claude/settings.json.bak"), "my own copy");
    assert_eq!(
        home.read(".codex/config.toml"),
        format!("{CODEX_CONFIG}\n# of mine\n[mine]\na = 1\n")
    );
}

#[test]
fn files_that_install_made_go_unless_the_user_added_to_them() {
    let home = Home::new("made", Manager::Systemd);
    home.install();
    home.write(".codex/config.toml", CODEX_TABLE.trim_start());
    ok(&home.uninstall(true, &runner()));
    assert!(!home.path(".claude/settings.json").exists());
    assert!(!home.path(".codex/hooks.json").exists());
    assert!(!home.path(".codex/config.toml").exists());

    home.install();
    let mut settings: Value = serde_json::from_str(&home.read(".claude/settings.json")).unwrap();
    settings["model"] = json!("opus");
    home.write(".claude/settings.json", &settings.to_string());
    ok(&home.uninstall(true, &runner()));
    assert_eq!(
        home.read(".claude/settings.json"),
        "{\n  \"model\": \"opus\"\n}"
    );
}

/// Codex writes its configuration again at `codex mcp add`, and loses comments.
#[test]
fn the_codex_config_comes_back_from_the_copy_when_only_the_install_changed_it() {
    let home = Home::new("codex-copy", Manager::Systemd);
    home.user_files();
    home.install();
    let rewritten =
        format!("model = \"o4\"\n\n[mcp_servers.other]\ncommand = \"x\"\n{CODEX_TABLE}");
    home.write(".codex/config.toml", &rewritten);
    record::installed(&home.data(), &home.path(".codex").join("config.toml")).unwrap();
    ok(&home.uninstall(false, &runner()));
    assert_eq!(home.read(".codex/config.toml"), CODEX_CONFIG);
    assert!(!home.path(".codex/config.toml.bak").exists());
}

#[test]
fn a_v1_install_stays() {
    let home = Home::new("v1", Manager::Systemd);
    let settings = r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "~/.claude/hooks/inband-name.sh"}]}]}}"#;
    home.write(".claude/settings.json", settings);
    home.write(".claude/commands/lead.md", "Call claim_lead of InBand.");
    home.write(
        ".codex/config.toml",
        "[mcp_servers.inband]\nurl = \"http://127.0.0.1:7447/mcp\"\n",
    );
    home.write(
        ".config/systemd/user/inband.service",
        "[Service]\nExecStart=bun src/index.ts\n",
    );
    let data = home.data();
    std::fs::create_dir_all(data.join("src")).unwrap();
    std::fs::write(data.join("src/index.ts"), "v1").unwrap();
    let before = home.files();
    let runner = runner();
    ok(&home.uninstall(true, &runner));
    assert_eq!(home.files(), before);
    assert!(!runner.calls().iter().any(|call| call.contains("disable")));

    // After a migration, the copy of the v1 settings stays, and so does the v1 checkout.
    std::fs::remove_file(home.path(".config/systemd/user/inband.service")).unwrap();
    home.install();
    let report = home.uninstall(true, &runner);
    ok(&report);
    assert_eq!(home.read(".claude/settings.json.bak"), settings);
    assert!(data.join("src/index.ts").exists());
    assert!(!data.join("tokens.env").exists() && !data.join("config.json").exists());
    assert!(report.lines.join("\n").contains("has other files"));
}

#[test]
fn the_mcp_server_of_claude_goes_with_or_without_the_program() {
    let home = Home::new("claude-mcp", Manager::Systemd);
    home.write(".claude.json", CLAUDE_SERVER);
    let with = runner();
    ok(&home.uninstall(false, &with));
    assert!(
        with.calls()
            .contains(&"/usr/bin/claude mcp remove --scope user inband".to_owned())
    );
    let without = FakeRunner::new(&[]);
    ok(&home.uninstall(false, &without));
    let after: Value = serde_json::from_str(&home.read(".claude.json")).unwrap();
    assert_eq!(
        after,
        json!({"numStartups": 3, "mcpServers": {"mine": {"command": "x"}}})
    );

    // The configuration directory of the user counts.
    let mut options = home.options(false);
    options.env.insert(
        "CLAUDE_CONFIG_DIR".to_owned(),
        home.path("cc").display().to_string(),
    );
    home.write("cc/.claude.json", CLAUDE_SERVER);
    ok(&uninstall(&options, &without));
    assert!(!home.read("cc/.claude.json").contains("shim"));
}

#[test]
fn a_failed_step_is_a_failure_the_others_run_and_a_retry_finishes() {
    let home = Home::new("fail", Manager::Systemd);
    home.user_files();
    home.install();
    let installed = home.read(".claude/settings.json");
    home.write(".claude/settings.json", "{ not json");
    home.write(".claude.json", CLAUDE_SERVER);
    let failing = FakeRunner::new(&["claude", "systemctl", "loginctl"]);
    failing.reply("mcp remove", false, "permission denied\n");
    failing.reply("disable-linger", false, "Access denied\n");
    failing.reply("disable --now", false, "no bus\n");
    let report = home.uninstall(true, &failing);
    let text = report.failures.join("\n");
    assert_eq!(report.failures.len(), 4, "{text}");
    for part in [
        "no bus",
        "Access denied",
        "permission denied",
        "not valid JSON",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!home.path(".config/opencode/plugin/inband.js").exists());
    assert!(home.data().join("tokens.env").exists(), "purge waits");

    home.write(".claude/settings.json", &installed);
    std::fs::remove_file(home.path(".claude.json")).unwrap();
    let retry = runner();
    ok(&home.uninstall(true, &retry));
    assert!(
        retry
            .calls()
            .contains(&"/usr/bin/loginctl disable-linger dev".to_owned())
    );
    assert_eq!(home.read(".claude/settings.json"), CLAUDE);
    assert!(!home.data().exists());
}

#[test]
fn only_the_binary_that_install_copied_goes() {
    // A package manager installed it.
    let home = Home::new("binary", Manager::Systemd);
    home.write("opt/bin/inband-2", "package");
    let mut given = home.install_options();
    given.binary = Some(home.path("opt/bin/inband-2"));
    install(&given, &runner()).unwrap();
    let report = home.uninstall(false, &runner());
    ok(&report);
    assert_eq!(home.read("opt/bin/inband-2"), "package");
    assert!(!home.path(".claude/settings.json").exists(), "its hooks go");
    assert!(report.lines.join("\n").contains("package manager"));

    // The user built it in place.
    std::fs::create_dir_all(home.binary().parent().unwrap()).unwrap();
    std::fs::write(home.binary(), "cargo").unwrap();
    let mut same = home.install_options();
    same.source_binary = home.binary();
    install(&same, &runner()).unwrap();
    ok(&home.uninstall(false, &runner()));
    assert!(home.binary().exists());

    // The user replaced the copy.
    std::fs::remove_file(home.binary()).unwrap();
    home.install();
    std::fs::write(home.binary(), "mine").unwrap();
    let report = home.uninstall(false, &runner());
    ok(&report);
    assert!(home.binary().exists());
    assert!(report.lines.join("\n").contains("it changed after"));
}

#[test]
fn a_binary_in_use_on_windows_is_a_clear_failure_or_goes_later() {
    let home = Home::new("in-use", Manager::RunKey);
    home.install();
    let data = home.data();
    let options = home.options(true);
    let binary = home.binary();
    let env = home.env();
    let config = home.path(".config");
    let error = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let call = |runner: &FakeRunner, options: &UninstallOptions| {
        let service = Service {
            manager: Manager::RunKey,
            home: &home.dir,
            binary: &binary,
            data: &data,
            config_home: &config,
            env: &env,
            runner,
        };
        let mut report = Report::default();
        let later = remove_later(
            &service,
            options,
            &binary,
            binary.parent().unwrap(),
            std::slice::from_ref(&binary),
            &error,
            &mut report,
        );
        (later, report)
    };

    let shim = runner();
    shim.reply("ProcessId -ne $own", true, "inband:users 12, 34\r\n");
    let (later, report) = call(&shim, &options);
    assert!(!later);
    assert!(report.failures[0].contains("in use by process 12, 34"));
    assert!(
        report.failures[0].contains("uninstall"),
        "{:?}",
        report.failures
    );
    assert!(!shim.calls().iter().any(|call| call.starts_with("spawn")));

    // Only this command runs it: it goes when the command ends.
    let own = runner();
    own.reply("ProcessId -ne $own", true, "inband:users \r\n");
    let running = UninstallOptions {
        current_exe: Some(binary.clone()),
        ..home.options(true)
    };
    let (later, report) = call(&own, &running);
    assert!(later);
    ok(&report);
    let calls = own.calls();
    let spawned = calls.iter().find(|call| call.starts_with("spawn")).unwrap();
    let quoted = binary.display().to_string().replace('\'', "''");
    assert!(
        spawned.contains(&format!("$bins = @('{quoted}')")),
        "{spawned}"
    );
    assert!(spawned.contains("Wait-Process") && spawned.contains("-WindowStyle Hidden"));

    // Another reason.
    let (later, report) = call(&own, &options);
    assert!(!later);
    assert!(report.failures[0].contains("cannot remove"));
}

#[test]
fn purge_takes_only_the_files_of_inband() {
    let home = Home::new("purge", Manager::Systemd);
    let mut options = home.options(true);
    options.env.insert(
        "INBAND_HOME".to_owned(),
        home.path("mine").display().to_string(),
    );
    home.write("mine/config.json", "not InBand");
    let report = uninstall(&options, &runner());
    ok(&report);
    assert_eq!(home.read("mine/config.json"), "not InBand");
    assert!(report.lines.join("\n").contains("no file of InBand"));

    home.write("mine/tokens.env", "INBAND_ADMIN_TOKEN=x\n");
    home.write("mine/bridge.db", "db");
    home.write("mine/notes.txt", "keep");
    ok(&uninstall(&options, &runner()));
    assert_eq!(
        std::fs::read_dir(home.path("mine")).unwrap().count(),
        1,
        "only the notes"
    );
}

#[test]
fn hooks_of_other_programs_are_not_ours() {
    for ours in [
        "'/home/u/.local/bin/inband' hook claude",
        "\"C:/Users/H D/Programs/inband/inband.exe\" hook claude",
        "/opt/homebrew/bin/inband hook claude",
        "/opt/homebrew/bin/inband hook claude-wait",
        "C:/\"Users/H D/Programs/inband/inband.exe\" hook claude",
    ] {
        assert!(is_our_hook(ours, "claude", &[]), "{ours}");
        assert!(!is_our_hook(ours, "codex", &[]));
    }
    for other in [
        "'/home/u/.local/bin/inband-app' hook claude",
        "mytool hook claude",
        "echo inband hook claude",
        "mytool hook claude-wait",
        "C:/\"Users/H D/x.exe\" \"/inband.exe\" hook claude",
        "~/.claude/hooks/inband-name.sh",
    ] {
        assert!(!is_our_hook(other, "claude", &[]), "{other}");
    }
}

#[test]
fn a_server_in_an_inline_table_goes() {
    let home = Home::new("inline", Manager::Systemd);
    home.write(
        ".codex/config.toml",
        "[mcp_servers]\ninband = { command = \"/b/inband\", args = [\"shim\", \"--codex\"] }\n",
    );
    ok(&home.uninstall(false, &FakeRunner::new(&[])));
    assert_eq!(home.read(".codex/config.toml"), "[mcp_servers]\n");
    // The server of another product is not ours.
    let other = "[mcp_servers.inband-app]\ncommand = \"/b/inband-app\"\nargs = [\"shim\"]\n";
    home.write(".codex/config.toml", other);
    ok(&home.uninstall(false, &FakeRunner::new(&[])));
    assert_eq!(home.read(".codex/config.toml"), other);
    // What is not TOML stays, and the uninstall says so.
    home.write(".codex/config.toml", "[mcp_servers.inband]\ncommand =\n");
    let report = home.uninstall(false, &FakeRunner::new(&[]));
    assert!(report.failures[0].contains("not valid TOML"));
    assert_eq!(
        home.read(".codex/config.toml"),
        "[mcp_servers.inband]\ncommand =\n"
    );
}

#[test]
fn a_daemon_that_the_service_does_not_own_stops() {
    let home = Home::new("daemon", Manager::Launchd);
    let binary = home.binary().display().to_string();
    let data = home.data().display().to_string();
    let runner = runner();
    runner.reply_once(
        "ps xww",
        &format!(
            "  11 {binary} daemon --dir {data}\n  12 {binary} daemon --dir /elsewhere\n  13 {binary} shim\n  14 {binary} daemon\n  15 vi {binary} daemon\n"
        ),
    );
    let report = home.uninstall(false, &runner);
    ok(&report);
    assert!(
        runner
            .calls()
            .contains(&"/usr/bin/sh -c kill -TERM 11 14".to_owned()),
        "{:?}",
        runner.calls()
    );
    assert!(
        report
            .lines
            .join("\n")
            .contains("daemon stopped (process 11, 14)")
    );
}

#[test]
fn the_files_of_the_user_next_to_inband_come_back() {
    for (name, manager) in MANAGERS {
        let home = Home::new(&format!("next-{name}"), manager);
        home.user_files();
        for path in [
            ".claude/settings.json.bak",
            ".codex/hooks.json.bak",
            ".codex/hooks.json.inband.bak",
            ".codex/config.toml.bak",
        ] {
            home.write(path, "my own copy");
        }
        home.write(".claude/commands/lead.md", "My notes on InBand.");
        home.write(
            ".claude/commands/join.md",
            "Not InBand's. The InBand hook already applied it.",
        );
        home.write(
            ".codex/hooks.json",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"'/b/inband-app' hook codex"}]}]}}"#,
        );
        let before = home.files();
        home.install();
        assert!(home.path(".claude/settings.json.inband.bak").exists());
        assert!(home.path(".codex/hooks.json.inband-2.bak").exists());
        home.install();
        let report = home.uninstall(true, &runner());
        ok(&report);
        assert_eq!(home.files(), before, "{name}: {:#?}", report.lines);
        assert!(!home.data().exists());
    }
}

#[test]
fn purge_takes_only_the_config_copy_that_inband_wrote() {
    let v1 =
        include_str!("../assets/config.example.json").replacen('{', "{\"routing\": \"mesh\",", 1);
    let home = Home::new("config-copy", Manager::Systemd);
    let config = home.data().join("config.json");
    std::fs::create_dir_all(home.data()).unwrap();
    std::fs::write(&config, &v1).unwrap();
    home.install();
    assert!(home.data().join("config.json.bak").exists());
    ok(&home.uninstall(true, &runner()));
    assert!(!home.data().exists());

    std::fs::create_dir_all(home.data()).unwrap();
    std::fs::write(&config, &v1).unwrap();
    std::fs::write(home.data().join("config.json.bak"), "my own copy").unwrap();
    home.install();
    ok(&home.uninstall(true, &runner()));
    let left: Vec<_> = std::fs::read_dir(home.data())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["config.json.bak"]);
}

#[test]
fn the_copy_of_a_v1_opencode_config_stays_and_the_record_goes() {
    let home = Home::new("opencode-copy", Manager::Systemd);
    let v1 = r#"{"mcp": {"inband": {"type": "remote"}}}"#;
    home.write(".config/opencode/opencode.json", v1);
    home.install();
    let report = home.uninstall(false, &runner());
    ok(&report);
    assert_eq!(home.read(".config/opencode/opencode.json.bak"), v1);
    assert!(!home.data().join(STATE_FILE).exists(), "nothing to undo");
}

/// A command of InBand that the user changed, and the directories of the user, stay.
#[test]
fn what_was_there_before_the_install_stays() {
    let home = Home::new("before", Manager::Systemd);
    home.write("inband-build", "binary");
    let current = managed(&home, ".claude/commands/lead.md");
    let changed = format!("{}\nAnd be kind.\n", current.text);
    home.write(".claude/commands/lead.md", &changed);
    std::fs::create_dir_all(home.path(".config/opencode/plugin")).unwrap();
    let before = home.files();
    for _ in 0..2 {
        home.install();
        home.install();
        assert_eq!(home.read(".claude/commands/lead.md"), current.text);
        ok(&home.uninstall(false, &runner()));
        assert_eq!(home.read(".claude/commands/lead.md"), changed);
        for gone in [
            ".claude/commands/solo.md",
            ".config/opencode/command",
            ".config/opencode/plugins",
        ] {
            assert!(!home.path(gone).exists(), "{gone}");
        }
        assert!(
            home.path(".config/opencode/plugin").is_dir(),
            "not made by InBand"
        );
    }
    ok(&home.uninstall(true, &runner()));
    assert_eq!(home.files(), before);
}

fn managed(home: &Home, path: &str) -> crate::assets::ManagedFile {
    ClientDirs::new(&home.dir, &home.env())
        .managed_files()
        .into_iter()
        .find(|file| file.path == home.path(path))
        .unwrap()
}

/// The files of an earlier release go, with the record of that install, without one (2.0.0, 2.1.0),
/// and after the data directory was lost, with and without a new install.
#[test]
fn the_files_of_every_release_go() {
    for lost in [false, true] {
        for again in [false, true] {
            let home = Home::new("releases", Manager::Systemd);
            home.write("inband-build", "binary");
            let before = home.files();
            home.install();
            for name in ["lead", "join", "solo"] {
                let path = format!(".config/opencode/command/{name}.md");
                let old = home.read(&path).replace(&format!(" ({name})"), "");
                home.write(&path, &old);
            }
            let mut state = read_state(&home.data()).unwrap();
            for name in ["version", "dirs", "files"] {
                state.as_object_mut().unwrap().shift_remove(name);
            }
            write_state(&home.data(), &state).unwrap();
            if lost {
                std::fs::remove_dir_all(home.data()).unwrap();
            }
            if again {
                home.install();
            }
            home.uninstall(true, &runner());
            let left: Vec<_> = home
                .files()
                .into_iter()
                .filter(|file| !before.contains(file))
                .filter(|(path, _)| {
                    let path = path.display().to_string().replace('\\', "/");
                    path.contains("/commands/") || path.contains("/opencode/")
                })
                .collect();
            assert_eq!(left, [], "lost {lost}, again {again}");
        }
    }
}

/// A plugin that the user changed stays as a copy: it names a binary that goes.
#[test]
fn a_changed_plugin_does_not_run_without_its_binary() {
    for installed in [false, true] {
        let home = Home::new("changed-plugin", Manager::Systemd);
        home.write("inband-build", "binary");
        let plugin = ".config/opencode/plugin/inband.js";
        let changed = format!("{}\n// mine\n", managed(&home, plugin).text);
        home.write(plugin, &changed);
        if installed {
            home.install();
        }
        ok(&home.uninstall(false, &runner()));
        assert!(!home.path(plugin).exists());
        assert_eq!(home.read(&format!("{plugin}.bak")), changed);
    }
}

#[test]
fn the_file_of_claude_code_comes_back_byte_for_byte() {
    for text in [
        "{\"n\":1.50 ,  \"mcpServers\" : {\"x\":{ }},\r\n \"u\":\"\\u00e9\"}",
        "{\n  \"numStartups\": 3\n}\n",
        "{\"mcpServers\":{}}",
        "{}",
    ] {
        let home = Home::new("claude-bytes", Manager::Systemd);
        home.write("inband-build", "binary");
        home.write(".claude.json", text);
        home.install();
        home.install();
        assert!(home.read(".claude.json").contains("shim"));
        ok(&home.uninstall(false, &FakeRunner::new(&[])));
        assert_eq!(home.read(".claude.json"), text);
        assert!(!home.path(".claude.json.bak").exists());
    }
}

/// A command or a plugin that the user changes after the install is never lost: not by the uninstall,
/// not by a second install, not by two changes with an install after each.
#[test]
fn a_change_of_the_user_is_never_lost() {
    for path in [
        ".claude/commands/lead.md",
        ".config/opencode/command/join.md",
        ".config/opencode/plugin/inband.js",
        ".config/opencode/plugins/inband/index.js",
    ] {
        for installs in 0..3 {
            let home = Home::new("user-change", Manager::Systemd);
            home.write("inband-build", "binary");
            home.install();
            let ours = home.read(path);
            let mut mine = vec![format!("{ours}\n// change 0\n")];
            home.write(path, &mine[0]);
            for number in 1..=installs {
                home.install();
                assert_eq!(home.read(path), ours);
                mine.push(format!("{ours}\n// change {number}\n"));
                home.write(path, &mine[number]);
            }
            ok(&home.uninstall(false, &runner()));
            let texts: Vec<String> = home.files().into_iter().map(|(_, text)| text).collect();
            for text in &mine {
                assert!(
                    texts.contains(text),
                    "{path}, {installs} install(s): {text}"
                );
            }
            let active = home.path(path).exists();
            // A plugin would name a binary that is gone. A command stays the last change.
            assert_eq!(active, !path.contains("plugin"), "{path}");
            if active {
                assert_eq!(home.read(path), mine[installs]);
            }
        }
    }
}
