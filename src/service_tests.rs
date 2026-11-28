use super::*;
use crate::install::fake::{FakeRunner, decode_command};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inband-service-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Setup {
    dir: PathBuf,
    binary: PathBuf,
    data: PathBuf,
    config: PathBuf,
    env: EnvMap,
}

impl Setup {
    fn new(name: &str) -> Self {
        let dir = temp(name);
        Self {
            binary: dir.join("bin/inband"),
            data: dir.join("data"),
            config: dir.join("config"),
            env: [
                ("USER".to_owned(), "dev".to_owned()),
                ("PATH".to_owned(), dir.join("bin").display().to_string()),
            ]
            .into(),
            dir,
        }
    }

    fn service<'a>(&'a self, manager: Manager, runner: &'a FakeRunner) -> Service<'a> {
        Service {
            manager,
            home: &self.dir,
            binary: &self.binary,
            data: &self.data,
            config_home: &self.config,
            env: &self.env,
            runner,
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
#[test]
fn systemd_install_enables_linger_once_and_uninstall_undoes_it() {
    let setup = Setup::new("linger");
    let runner = FakeRunner::new(&["systemctl", "loginctl"]);
    runner.reply("show-user dev", true, "no\n");
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &runner)
        .install(&mut report)
        .unwrap();
    let unit = setup.config.join("systemd/user/inband.service");
    assert!(std::fs::read_to_string(&unit).unwrap().contains("daemon"));
    let calls = runner.calls();
    assert!(calls.contains(&"/usr/bin/systemctl --user restart inband".to_owned()));
    assert!(calls.contains(&"/usr/bin/loginctl enable-linger dev".to_owned()));
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.lines.join("\n").contains("linger enabled"));

    // The linger stays on until the uninstall, also when a second install finds it on.
    let wants = setup
        .config
        .join("systemd/user/default.target.wants/inband.service");
    std::fs::create_dir_all(wants.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&unit, &wants).unwrap();
    let runner = FakeRunner::new(&["systemctl", "loginctl"]);
    runner.reply("show-user dev", true, "yes\n");
    let mut report = Report::default();
    let service = setup.service(Manager::Systemd, &runner);
    service.install(&mut report).unwrap();
    service.uninstall(&mut report).unwrap();
    let calls = runner.calls();
    assert!(!calls.iter().any(|call| call.contains("enable-linger")));
    assert!(calls.contains(&"/usr/bin/systemctl --user disable --now inband".to_owned()));
    assert!(calls.contains(&"/usr/bin/loginctl disable-linger dev".to_owned()));
    assert!(!unit.exists() && !wants.is_symlink());
    assert!(!setup.data.join(STATE_FILE).exists());
    assert!(report.failures.is_empty(), "{:?}", report.failures);

    // A second uninstall finds nothing.
    let runner = FakeRunner::new(&["systemctl", "loginctl"]);
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &runner)
        .uninstall(&mut report)
        .unwrap();
    assert!(runner.calls().is_empty(), "{:?}", runner.calls());
    assert!(report.lines.join("\n").contains("no service to remove"));
}

#[test]
fn a_linger_that_was_on_before_the_install_stays_on() {
    let setup = Setup::new("linger-before");
    let runner = FakeRunner::new(&["systemctl", "loginctl"]);
    runner.reply("show-user dev", true, "yes\n");
    let mut report = Report::default();
    let service = setup.service(Manager::Systemd, &runner);
    service.install(&mut report).unwrap();
    service.uninstall(&mut report).unwrap();
    assert!(
        !runner
            .calls()
            .iter()
            .any(|call| call.contains("disable-linger"))
    );
}

#[test]
fn a_refused_linger_tells_the_user_why_and_how() {
    let setup = Setup::new("linger-refused");
    let runner = FakeRunner::new(&["systemctl", "loginctl"]);
    runner.reply("show-user dev", true, "no\n");
    runner.reply("enable-linger", false, "Access denied\n");
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &runner)
        .install(&mut report)
        .unwrap();
    assert!(report.lines.join("\n").contains("Access denied"));
    assert!(
        report
            .todo
            .iter()
            .any(|item| item.contains("sudo loginctl enable-linger dev"))
    );
    assert!(!setup.data.join(STATE_FILE).exists());
}

#[test]
fn a_unit_of_the_user_is_not_removed() {
    let setup = Setup::new("unit-user");
    let unit = setup.config.join("systemd/user/inband.service");
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    std::fs::write(&unit, "[Service]\nExecStart=/opt/mine\n").unwrap();
    let runner = FakeRunner::new(&[]);
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &runner)
        .uninstall(&mut report)
        .unwrap();
    assert!(unit.exists());
    assert!(report.lines.join("\n").contains("is yours, left untouched"));
}

#[test]
fn windows_install_sets_the_logon_start_and_starts_the_daemon_through_wmi() {
    let setup = Setup::new("windows");
    let runner = FakeRunner::new(&["powershell"]);
    runner.reply("Run')", true, "inband:set\r\n");
    runner.reply("Win32_Process -Filter", true, "inband:stopped 1\r\n");
    runner.reply("MethodName Create", true, "inband:started 4242\r\n");
    let mut report = Report::default();
    setup
        .service(Manager::RunKey, &runner)
        .install(&mut report)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let text = report.lines.join("\n");
    assert!(text.contains("daemon started 4242"), "{text}");
    assert!(text.contains("daemon stopped 1"), "{text}");

    let calls = runner.calls();
    assert_eq!(calls.len(), 3, "{calls:#?}");
    let run_key = &calls[0];
    assert!(run_key.contains("$name = 'inband'"), "{run_key}");
    // The value of the Run key runs the installed binary, which starts the daemon.
    let value = run_key
        .split("$value = '")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .unwrap();
    assert_eq!(
        value,
        format!(
            "\"{}\" start --dir \"{}\"",
            setup.binary.display(),
            setup.data.display()
        )
    );
    assert!(calls[1].contains(&format!(
        "'{}'",
        setup.binary.with_extension("old").display()
    )));
    assert!(calls[2].contains(&format!(
        "$log = '{}'",
        setup.data.join("daemon.log").display()
    )));
    assert!(!calls.iter().any(|call| call.contains("systemctl")));
}

/// Windows documents 260 characters for a `Run` value. A usual profile fits, a longer one is a
/// clear failure, and a path that ends with `\` keeps its closing quote.
#[test]
fn the_logon_command_is_short() {
    let profile = r"C:\Users\Firstname.Lastname-of-a-long-name\AppData\Local";
    let binary = PathBuf::from(format!(r"{profile}\Programs\inband\inband.exe"));
    let data = PathBuf::from(format!(r"{profile}\inband"));
    let runner = FakeRunner::new(&["powershell"]);
    let env = EnvMap::new();
    let service = |data: &'_ Path| {
        Service {
            manager: Manager::RunKey,
            home: Path::new("h"),
            binary: &binary,
            data,
            config_home: Path::new("c"),
            env: &env,
            runner: &runner,
        }
        .logon_command()
    };
    let command = service(&data).unwrap();
    assert!(
        command.len() <= RUN_VALUE_MAX,
        "{} {command}",
        command.len()
    );
    assert!(command.ends_with(r#"inband.exe" start --dir "C:\Users\Firstname.Lastname-of-a-long-name\AppData\Local\inband""#));
    let root = service(Path::new(r"D:\")).unwrap();
    assert!(root.ends_with(r#" --dir "D:\.""#), "{root}");
    let long = PathBuf::from(format!(r"{profile}\{}", "d".repeat(200)));
    let error = service(&long).unwrap_err();
    assert!(error.contains("Windows allows 260"), "{error}");
}

/// `inband start` returns at once, and the daemon writes its output to the log.
#[cfg(unix)]
#[test]
fn the_daemon_starts_apart_with_its_log() {
    let setup = Setup::new("start");
    // A free port, so a daemon of this machine does not count.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    write_config(&setup.data, port);
    // `sh daemon --dir <data>` fails to open the script `daemon`: its error goes to the log.
    let Started::Spawned(id) = start(Path::new("/bin/sh"), &setup.data).unwrap() else {
        panic!("nothing started");
    };
    assert!(id > 0);
    let log = setup.data.join(DAEMON_LOG);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("daemon") {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "log: {text:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn write_config(data: &Path, port: u16) {
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(data.join("config.json"), format!("{{\"port\": {port}}}\n")).unwrap();
}

/// A second `inband start`, for example at a logon while the daemon runs, starts nothing.
#[test]
fn start_does_nothing_when_a_daemon_owns_the_port() {
    let setup = Setup::new("start-running");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    write_config(&setup.data, port);
    let missing = setup.dir.join("no-such-binary");
    assert_eq!(
        start(&missing, &setup.data).unwrap(),
        Started::Running(port)
    );
    assert!(!setup.data.join(DAEMON_LOG).exists());
    assert_eq!(configured_port(&setup.dir), crate::install::DEFAULT_PORT);
}

#[test]
fn a_failed_windows_step_is_a_failure() {
    let setup = Setup::new("windows-fail");
    let runner = FakeRunner::new(&["powershell"]);
    runner.reply("Run')", true, "inband:set\r\n");
    runner.reply("Win32_Process -Filter", true, "inband:stopped 0\r\n");
    runner.reply("MethodName Create", false, "inband:failed WMI error 2\r\n");
    let mut report = Report::default();
    setup
        .service(Manager::RunKey, &runner)
        .install(&mut report)
        .unwrap();
    assert_eq!(
        report.failures,
        ["cannot start the daemon: failed WMI error 2"]
    );

    let runner = FakeRunner::new(&[]);
    let mut report = Report::default();
    setup
        .service(Manager::RunKey, &runner)
        .install(&mut report)
        .unwrap();
    assert!(
        report
            .failures
            .iter()
            .all(|failure| failure.contains("no powershell"))
    );
}

#[test]
fn windows_uninstall_removes_the_logon_start_and_stops_the_daemon() {
    let setup = Setup::new("windows-uninstall");
    let runner = FakeRunner::new(&["powershell"]);
    runner.reply("Run')", true, "inband:removed\r\n");
    runner.reply("Win32_Process -Filter", true, "inband:stopped 1\r\n");
    let mut report = Report::default();
    setup
        .service(Manager::RunKey, &runner)
        .uninstall(&mut report)
        .unwrap();
    assert_eq!(report.failures, [] as [String; 0]);
    let calls = runner.calls();
    assert!(calls[0].contains("$value = ''"), "{}", calls[0]);
    assert!(report.lines.join("\n").contains("logon start removed"));
}

#[test]
fn the_path_of_the_user_gets_the_binary_on_windows_only() {
    let setup = Setup::new("path");
    let runner = FakeRunner::new(&["powershell"]);
    runner.reply("$add = $true", true, "inband:added\r\n");
    runner.reply("$add = $false", true, "inband:removed\r\n");
    let windows = setup.service(Manager::RunKey, &runner);
    let mut report = Report::default();
    windows.add_to_path(&mut report);
    windows.remove_from_path(&mut report).unwrap();
    assert!(
        !setup.data.join(STATE_FILE).exists(),
        "the record goes with the entry"
    );
    // Without a record, the entry is the user's.
    let count = runner.calls().len();
    windows.remove_from_path(&mut report).unwrap();
    assert_eq!(runner.calls().len(), count);
    let dir = setup.binary.parent().unwrap().display().to_string();
    let calls = runner.calls();
    assert!(
        calls[0].contains(&format!("$dir = '{dir}'")),
        "{}",
        calls[0]
    );
    assert!(calls[0].contains("DoNotExpandEnvironmentNames"));
    assert!(report.lines.join("\n").contains("removed from your Path"));
    assert_eq!(report.failures, [] as [String; 0]);

    // On Linux, the installer only checks the PATH.
    let unix = FakeRunner::new(&["powershell"]);
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &unix)
        .add_to_path(&mut report);
    setup
        .service(Manager::Systemd, &unix)
        .remove_from_path(&mut report)
        .unwrap();
    assert!(unix.calls().is_empty() && report.todo.is_empty());
    let mut other = Setup::new("path-missing");
    other.env.insert("PATH".to_owned(), "/usr/bin".to_owned());
    other
        .service(Manager::Systemd, &unix)
        .add_to_path(&mut report);
    assert!(report.todo[0].contains("is not on your PATH"));
}

#[test]
fn variables_reach_powershell_as_they_are() {
    let script = with_variables(&[("dir", r"C:\Users\O'Brien é"), ("add", "$true")], "x");
    assert_eq!(script, "$dir = 'C:\\Users\\O''Brien é'\n$add = $true\nx");
    let args = powershell_args("Write-Output 'é'", true);
    assert_eq!(
        args[..4],
        ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden"]
    );
    assert_eq!(decode_command(&args[5]), "Write-Output 'é'");
}

#[test]
fn the_health_hint_fits_the_system() {
    let (binary, data) = (Path::new("/b/inband"), Path::new("/d"));
    let mac = health_hint(Manager::Launchd, binary, data);
    assert!(
        mac.starts_with("launchctl print gui/$(id -u)/cc.melow.inband"),
        "{mac}"
    );
    assert!(mac.contains(&data.join("daemon.log").display().to_string()));
    assert!(health_hint(Manager::Systemd, binary, data).starts_with("journalctl --user -u inband"));
    let windows = health_hint(Manager::RunKey, binary, data);
    assert!(windows.contains(&data.join("daemon.log").display().to_string()));
    assert!(!windows.contains("journalctl"));
}

#[test]
fn the_launchd_agent_runs_the_daemon_at_login_with_its_log() {
    let binary = Path::new("/Users/Hélène Dupont/.local/bin/inband");
    let data = Path::new("/Users/Hélène Dupont/.local/share/mcp-servers/R&D <x>");
    let log = data.join(DAEMON_LOG);
    let plist = launchd_plist(binary, data, &log);
    let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- InBand daemon: mail between the coding agents of this user. Written by inband install. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>cc.melow.inband</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/Hélène Dupont/.local/bin/inband</string>
    <string>daemon</string>
    <string>--dir</string>
    <string>/Users/Hélène Dupont/.local/share/mcp-servers/R&amp;D &lt;x&gt;</string>
  </array>
  <key>WorkingDirectory</key>
  <string>/Users/Hélène Dupont/.local/share/mcp-servers/R&amp;D &lt;x&gt;</string>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>StandardOutPath</key>
  <string>/Users/Hélène Dupont/.local/share/mcp-servers/R&amp;D &lt;x&gt;/daemon.log</string>
  <key>StandardErrorPath</key>
  <string>/Users/Hélène Dupont/.local/share/mcp-servers/R&amp;D &lt;x&gt;/daemon.log</string>
</dict>
</plist>
"#;
    if cfg!(unix) {
        assert_eq!(plist, expected);
    }
    assert!(
        plist.contains("InBand"),
        "the uninstall knows the file by this mark"
    );
}

#[test]
fn launchd_install_loads_the_agent_and_a_reinstall_reloads_it() {
    let setup = Setup::new("launchd");
    let runner = FakeRunner::new(&["launchctl", "id"]);
    runner.reply("id -u", true, "501\n");
    runner.reply("launchctl print", false, "Could not find service\n");
    let mut report = Report::default();
    let service = setup.service(Manager::Launchd, &runner);
    service.install(&mut report).unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let plist = setup
        .dir
        .join("Library/LaunchAgents")
        .join("cc.melow.inband.plist");
    let text = std::fs::read_to_string(&plist).unwrap();
    assert_eq!(
        text,
        launchd_plist(&setup.binary, &setup.data, &setup.data.join(DAEMON_LOG))
    );
    assert_eq!(
        runner.calls(),
        [
            "/usr/bin/id -u".to_owned(),
            "/usr/bin/launchctl print gui/501/cc.melow.inband".to_owned(),
            format!("/usr/bin/launchctl bootstrap gui/501 {}", plist.display()),
        ]
    );
    assert!(report.lines.join("\n").contains("starts at each login"));
    assert!(!runner.calls().iter().any(|call| call.contains("systemctl")));

    // A loaded agent goes out first, so it runs the new plist and binary.
    let runner = FakeRunner::new(&["launchctl", "id"]);
    runner.reply("id -u", true, "501\n");
    let mut report = Report::default();
    setup
        .service(Manager::Launchd, &runner)
        .install(&mut report)
        .unwrap();
    let calls = runner.calls();
    assert_eq!(
        calls[2],
        "/usr/bin/launchctl bootout gui/501/cc.melow.inband"
    );
    assert!(calls[3].starts_with("/usr/bin/launchctl bootstrap gui/501 "));

    // The uninstall stops the agent and removes its file; a second one finds nothing.
    let mut report = Report::default();
    setup
        .service(Manager::Launchd, &runner)
        .uninstall(&mut report)
        .unwrap();
    assert!(!plist.exists());
    assert!(
        report
            .lines
            .join("\n")
            .contains("agent cc.melow.inband stopped")
    );
    let runner = FakeRunner::new(&["launchctl", "id"]);
    runner.reply("id -u", true, "501\n");
    runner.reply("launchctl print", false, "");
    let mut report = Report::default();
    setup
        .service(Manager::Launchd, &runner)
        .uninstall(&mut report)
        .unwrap();
    assert!(report.lines.join("\n").contains("no agent to remove"));
    assert!(report.failures.is_empty(), "{:?}", report.failures);
}

#[test]
fn a_refused_bootstrap_is_a_failure_that_says_why() {
    let setup = Setup::new("launchd-fail");
    let runner = FakeRunner::new(&["launchctl", "id"]);
    runner.reply("id -u", true, "501\n");
    runner.reply("launchctl print", false, "");
    runner.reply(
        "bootstrap",
        false,
        "Bootstrap failed: 125: Domain does not support specified action\n",
    );
    let mut report = Report::default();
    setup
        .service(Manager::Launchd, &runner)
        .install(&mut report)
        .unwrap();
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(report.failures[0].contains("Domain does not support"));
    assert!(report.failures[0].contains("next login"));
    let tries = runner
        .calls()
        .iter()
        .filter(|call| call.contains("bootstrap"))
        .count();
    assert_eq!(tries, 3);

    // Without launchctl, the user starts the daemon.
    let runner = FakeRunner::new(&[]);
    let mut report = Report::default();
    setup
        .service(Manager::Launchd, &runner)
        .install(&mut report)
        .unwrap();
    assert!(report.todo[0].starts_with("Start the daemon yourself"));
    assert!(report.failures.is_empty(), "{:?}", report.failures);
}

#[test]
fn the_install_state_keeps_a_kept_binary() {
    let setup = Setup::new("state");
    assert_eq!(recorded_binary(&setup.data), None);
    write_state(&setup.data, &json!({"binary": "/opt/homebrew/bin/inband"})).unwrap();
    assert!(platform::is_private(&setup.data.join(STATE_FILE)));
    assert_eq!(
        recorded_binary(&setup.data),
        Some(PathBuf::from("/opt/homebrew/bin/inband"))
    );
    write_state(&setup.data, &json!({})).unwrap();
    assert!(!setup.data.join(STATE_FILE).exists());
}
