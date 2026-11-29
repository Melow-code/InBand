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

/// The user can have turned it off since the first install.
#[test]
fn an_upgrade_does_not_turn_linger_on() {
    let setup = Setup::new("linger-upgrade");
    let unit = setup.config.join("systemd/user/inband.service");
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    std::fs::write(&unit, SERVICE_UNIT).unwrap();
    let runner = FakeRunner::new(&["systemctl", "loginctl"]);
    runner.reply("show-user dev", true, "no\n");
    let mut report = Report::default();
    let service = setup.service(Manager::Systemd, &runner);
    service.install(&mut report).unwrap();
    assert!(
        !runner
            .calls()
            .iter()
            .any(|call| call.contains("enable-linger"))
    );
    let text = report.lines.join("\n");
    assert!(text.contains("loginctl enable-linger dev"), "{text}");
    assert!(!setup.data.join(STATE_FILE).exists());
}

/// A daemon that the user started holds the port: it stops before the service starts.
#[test]
fn a_daemon_that_the_user_started_stops_before_the_service_starts() {
    for manager in [Manager::Systemd, Manager::Launchd] {
        let setup = Setup::new(&format!("by-hand-{manager:?}"));
        let runner = FakeRunner::new(&["systemctl", "launchctl", "id", "ps", "sh"]);
        runner.reply("id -u", true, "501\n");
        let daemon = format!(
            " 4242 {} daemon --dir {}\n",
            setup.binary.display(),
            setup.data.display()
        );
        runner.reply_once("ps xww", &daemon);
        let data = setup.data.display().to_string();
        runner.process(4242, &["inband", "daemon", "--dir", &data], &[]);
        let mut report = Report::default();
        setup
            .service(manager, &runner)
            .install(&mut report)
            .unwrap();
        assert_eq!(report.failures, [] as [String; 0]);
        assert!(
            report
                .lines
                .join("\n")
                .contains("daemon stopped (process 4242)")
        );
        let calls = runner.calls();
        let index = |part: &str| calls.iter().position(|call| call.contains(part)).unwrap();
        let started = match manager {
            Manager::Launchd => index("bootstrap"),
            _ => index("--user restart inband"),
        };
        assert!(index("kill -TERM 4242") < started, "{calls:#?}");
    }
}

/// Another program on the port would answer as if the daemon had restarted.
#[test]
fn a_port_that_another_program_holds_is_a_clear_failure() {
    for manager in [Manager::Systemd, Manager::Launchd, Manager::RunKey] {
        let setup = Setup::new(&format!("busy-{manager:?}"));
        let runner = FakeRunner::new(&["systemctl", "launchctl", "id", "powershell"]);
        runner.reply("id -u", true, "501\n");
        runner.reply("Run')", true, "inband:set\r\n");
        runner.reply("Win32_Process -Filter", true, "inband:daemons \r\n");
        runner.busy_port(PORT_TRIES);
        let mut report = Report::default();
        setup
            .service(manager, &runner)
            .install(&mut report)
            .unwrap();
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert!(report.failures[0].contains("did NOT restart"));
        assert!(report.failures[0].contains("127.0.0.1:7447"));
        assert!(
            report.port_taken,
            "no health check: the other program would answer"
        );
        let calls = runner.calls();
        for start in ["--user restart", "bootstrap", "MethodName Create"] {
            assert!(!calls.iter().any(|call| call.contains(start)), "{calls:#?}");
        }
        assert!(!report.lines.join("\n").contains("restarted"));
    }

    // A port that becomes free is not a failure.
    let setup = Setup::new("busy-short");
    let runner = FakeRunner::new(&["systemctl"]);
    runner.busy_port(2);
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &runner)
        .install(&mut report)
        .unwrap();
    assert_eq!(report.failures, [] as [String; 0]);
    assert!(report.lines.join("\n").contains("enabled and restarted"));
}

#[test]
fn a_service_file_of_the_user_is_not_overwritten_and_one_of_v1_is() {
    let setup = Setup::new("unit-foreign");
    let files = [
        (
            Manager::Systemd,
            setup.config.join("systemd/user/inband.service"),
        ),
        (
            Manager::Launchd,
            setup.dir.join("Library/LaunchAgents/cc.melow.inband.plist"),
        ),
    ];
    for (manager, file) in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "mine\n").unwrap();
        let runner = FakeRunner::new(&["systemctl", "launchctl", "id"]);
        let mut report = Report::default();
        setup
            .service(*manager, &runner)
            .install(&mut report)
            .unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), "mine\n");
        assert!(report.failures[0].contains("is yours, left untouched"));
        assert!(runner.calls().is_empty(), "{:?}", runner.calls());
    }
    let unit = &files[0].1;
    std::fs::write(
        unit,
        "[Unit]\nDescription=inband MCP daemon (async messaging between coding agents)\n",
    )
    .unwrap();
    let runner = FakeRunner::new(&["systemctl"]);
    let mut report = Report::default();
    setup
        .service(Manager::Systemd, &runner)
        .install(&mut report)
        .unwrap();
    assert_eq!(report.failures, [] as [String; 0]);
    assert!(std::fs::read_to_string(unit).unwrap().contains(OURS_MARKER));
}

#[test]
fn a_run_value_of_another_program_stays() {
    let setup = Setup::new("run-foreign");
    let runner = FakeRunner::new(&["powershell"]);
    runner.reply("Run')", true, "inband:kept\r\n");
    runner.reply("Win32_Process -Filter", true, "inband:daemons \r\n");
    runner.reply("MethodName Create", true, "inband:started 1\r\n");
    let mut report = Report::default();
    setup
        .service(Manager::RunKey, &runner)
        .install(&mut report)
        .unwrap();
    assert!(report.failures[0].contains("does NOT start at logon"));
    assert!(!report.lines.join("\n").contains("starts at each logon"));
}

/// The registry itself, on the machine of the CI: the script never replaces a foreign value.
#[cfg(windows)]
#[test]
fn the_run_key_script_replaces_only_a_value_of_inband() {
    let path = std::env::var("PATH").ok();
    let runner = crate::install::SystemRunner {
        path,
        program_dirs: Vec::new(),
    };
    let setup = Setup::new("run-key");
    let service = Service {
        manager: Manager::RunKey,
        home: &setup.dir,
        binary: &setup.binary,
        data: &setup.data,
        config_home: &setup.config,
        env: &setup.env,
        runner: &runner,
    };
    let name = format!("inband-test-{}", std::process::id());
    let set =
        |value: &str| service.powershell(&[("name", &name), ("value", value)], WINDOWS_RUN_KEY);
    // A quote of each kind reaches the registry as it is.
    let ours = "\"C:\\O\u{2019}Brien's\\inband.exe\" start --dir \"x\"";
    assert_eq!(set(ours).unwrap(), "set");
    assert_eq!(set(ours).unwrap(), "present");
    assert_eq!(set("\"y\" start --dir \"y\"").unwrap(), "set");
    let foreign = format!(
        "{}\n[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\\Microsoft\\Windows\\CurrentVersion\\Run').SetValue($name, 'mine')\n'inband:done'",
        with_variables(&[("name", &name)], "")
    );
    service.powershell(&[], &foreign).unwrap();
    assert_eq!(set(ours).unwrap(), "kept");
    assert_eq!(set("").unwrap(), "kept");
    let clean = foreign.replace(".SetValue($name, 'mine')", ".DeleteValue($name)");
    service.powershell(&[], &clean).unwrap();
    assert_eq!(set("").unwrap(), "absent");
}

#[test]
fn only_a_daemon_of_this_version_is_the_new_one() {
    assert_eq!(
        other_version(&json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})),
        None
    );
    assert_eq!(
        other_version(&json!({"ok": true, "version": "1.0.0"})).as_deref(),
        Some("1.0.0")
    );
    assert_eq!(
        other_version(&json!({"ok": true})).as_deref(),
        Some("older than 2.1")
    );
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
    runner.reply(
        "Win32_Process -Filter \"Name",
        true,
        "inband:daemons 7 8\r\n",
    );
    runner.reply("Win32_Process -Filter", true, "inband:stopped 1\r\n");
    runner.reply("MethodName Create", true, "inband:started 4242\r\n");
    let data = setup.data.display().to_string();
    let other = setup.dir.display().to_string();
    runner.process(7, &["inband.exe", "daemon"], &[("INBAND_HOME", &data)]);
    runner.process(8, &["inband.exe", "daemon"], &[("INBAND_HOME", &other)]);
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
    assert_eq!(calls.len(), 4, "{calls:#?}");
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
    // The daemon 8 is one of another data directory.
    assert!(calls[2].contains("$ids = @(7)\n"), "{}", calls[2]);
    assert!(calls[3].contains(&format!(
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
    let error = start(Path::new("/bin/sh"), &setup.data).unwrap_err();
    assert!(error.to_string().contains("ended at once"), "{error}");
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

/// Two starts at the same time: one daemon, and the second start says that one runs.
#[cfg(unix)]
#[test]
fn two_starts_at_the_same_time_start_one_daemon() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new("start-twice");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    write_config(&setup.data, port);
    let opened = setup.dir.join("opened");
    let program = setup.dir.join("program");
    // It stays alive. The test listens for it, after some time.
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho x >> '{}'\nexec sleep 3\n",
            opened.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let results = std::thread::scope(|scope| {
        let starts = [0, 1].map(|_| scope.spawn(|| start(&program, &setup.data).unwrap()));
        while !opened.exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        starts.map(|start| start.join().unwrap())
    });
    assert_eq!(std::fs::read_to_string(&opened).unwrap(), "x\n");
    assert!(results.contains(&Started::Running(port)), "{results:?}");
    assert!(
        results
            .iter()
            .any(|result| matches!(result, Started::Spawned(_))),
        "{results:?}"
    );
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
    runner.reply("Win32_Process -Filter", true, "inband:daemons \r\n");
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
    runner.reply(
        "Win32_Process -Filter \"Name",
        true,
        "inband:daemons 7 8\r\n",
    );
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
    // The binary goes, so all its daemons stop.
    assert!(calls[2].contains("$ids = @(7, 8)\n"), "{}", calls[2]);
}

/// The path of a daemon of a fake `ps`, then its process.
fn add_daemon(runner: &FakeRunner, setup: &Setup, id: u32, env: &[(&str, &str)]) -> String {
    let binary = setup.binary.display().to_string();
    runner.process(id, &[&binary, "daemon"], env);
    format!(" {id} {binary} daemon\n")
}

/// `ps` shows no environment: two daemons of one binary look the same there.
#[test]
fn an_install_does_not_stop_the_daemon_of_another_data_directory() {
    for manager in [Manager::Systemd, Manager::Launchd] {
        let setup = Setup::new(&format!("other-data-{manager:?}"));
        let runner = FakeRunner::new(&["systemctl", "launchctl", "id", "ps", "sh"]);
        runner.reply("id -u", true, "501\n");
        let data = setup.data.display().to_string();
        let other = setup.dir.join("other").display().to_string();
        let home = setup.dir.display().to_string();
        let mut list = add_daemon(&runner, &setup, 11, &[("INBAND_HOME", &other)]);
        // Its default data directory.
        list += &add_daemon(&runner, &setup, 12, &[("HOME", &home)]);
        // A relative directory, and no known process: not known, so left alone.
        list += &add_daemon(&runner, &setup, 13, &[("INBAND_HOME", "data")]);
        list.extend([" 14 ", &setup.binary.display().to_string(), " daemon\n"]);
        runner.reply_once("ps xww", &list);
        let mut report = Report::default();
        let service = setup.service(manager, &runner);
        service.install(&mut report).unwrap();
        assert_eq!(report.failures, [] as [String; 0]);
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|call| call.contains("kill")),
            "{calls:#?}"
        );

        list += &add_daemon(&runner, &setup, 15, &[("INBAND_HOME", &data)]);
        runner.reply_once("ps xww", &list);
        let mut report = Report::default();
        service.install(&mut report).unwrap();
        let calls = runner.calls();
        assert!(
            calls.iter().any(|call| call.ends_with("kill -TERM 15")),
            "{calls:#?}"
        );
    }
}

/// The user has one service. An install for another data directory must not stop its daemon.
#[test]
fn a_service_of_another_data_directory_is_left_alone() {
    for manager in [Manager::Systemd, Manager::Launchd] {
        let setup = Setup::new(&format!("other-service-{manager:?}"));
        let runner = FakeRunner::new(&["systemctl", "launchctl", "id"]);
        runner.reply("id -u", true, "501\n");
        runner.reply("MainPID", true, "4242\n");
        runner.reply(
            "launchctl print",
            true,
            "{\n\tstate = running\n\tpid = 4242\n}\n",
        );
        let other = setup.dir.join("other").display().to_string();
        add_daemon(&runner, &setup, 4242, &[("INBAND_HOME", &other)]);
        let mut report = Report::default();
        let service = setup.service(manager, &runner);
        service.install(&mut report).unwrap();
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert!(
            report.failures[0].contains(&other) && report.failures[0].contains("start --dir"),
            "{:?}",
            report.failures
        );
        assert!(!service.unit().exists() && !service.plist().exists());
        for change in ["stop", "restart", "bootout", "bootstrap", "daemon-reload"] {
            let calls = runner.calls();
            assert!(
                !calls.iter().any(|call| call.contains(change)),
                "{calls:#?}"
            );
        }

        // The daemon of this data directory restarts.
        let runner = FakeRunner::new(&["systemctl", "launchctl", "id"]);
        runner.reply("id -u", true, "501\n");
        runner.reply("MainPID", true, "4242\n");
        runner.reply("launchctl print", true, "\tpid = 4242\n");
        let data = setup.data.display().to_string();
        add_daemon(&runner, &setup, 4242, &[("INBAND_HOME", &data)]);
        let mut report = Report::default();
        let service = setup.service(manager, &runner);
        service.install(&mut report).unwrap();
        assert_eq!(report.failures, [] as [String; 0]);
        assert!(service.unit().exists() || service.plist().exists());
    }
}

/// The service must run the daemon of the data directory of the install.
#[cfg(unix)]
#[test]
fn the_unit_names_a_data_directory_that_is_not_the_default() {
    let mut setup = Setup::new("unit-dir");
    let unit = |setup: &Setup| {
        let runner = FakeRunner::new(&["systemctl"]);
        let service = setup.service(Manager::Systemd, &runner);
        service.install(&mut Report::default()).unwrap();
        std::fs::read_to_string(service.unit()).unwrap()
    };
    let line = format!(
        "ExecStart='{}' daemon --dir '{}'\n",
        setup.binary.display(),
        setup.data.display()
    );
    assert!(unit(&setup).contains(&line), "{}", unit(&setup));
    setup.data = setup.dir.join("100%");
    assert!(unit(&setup).contains("/100%%'\n"));
    setup.data = setup.dir.join(".local/share/mcp-servers/inband");
    assert!(unit(&setup).contains("' daemon\n"), "{}", unit(&setup));
}

/// A daemon that ran before the install must not stay stopped when the service does not start.
#[test]
fn a_daemon_that_was_stopped_starts_again_when_the_service_does_not_start() {
    for manager in [Manager::Systemd, Manager::Launchd, Manager::RunKey] {
        let setup = Setup::new(&format!("again-{manager:?}"));
        let programs = ["systemctl", "launchctl", "id", "ps", "sh", "powershell"];
        let runner = FakeRunner::new(&programs);
        runner.reply("id -u", true, "501\n");
        runner.reply("launchctl print", false, "");
        runner.reply(
            "bootstrap",
            false,
            "Domain does not support specified action\n",
        );
        runner.reply("--user restart", false, "no\n");
        runner.reply("Run')", true, "inband:set\r\n");
        runner.reply(
            "Win32_Process -Filter \"Name",
            true,
            "inband:daemons 4242\r\n",
        );
        runner.reply("Win32_Process -Filter", true, "inband:stopped 1\r\n");
        runner.reply("MethodName Create", false, "inband:failed WMI error 2\r\n");
        let data = setup.data.display().to_string();
        let list = add_daemon(&runner, &setup, 4242, &[("INBAND_HOME", &data)]);
        runner.reply_once("ps xww", &list);
        // The port is free once, then the daemon that starts again holds it.
        runner.busy_port_after(1, 1);
        let mut report = Report::default();
        setup
            .service(manager, &runner)
            .install(&mut report)
            .unwrap();
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        let spawn = format!("spawn {} start --dir {data}", setup.binary.display());
        assert!(runner.calls().contains(&spawn), "{:#?}", runner.calls());
        let text = report.lines.join("\n");
        assert!(text.contains("runs again"), "{text}");
    }
}

/// A fake Path in the registry, on the machine of the CI: the removal gives each byte back.
#[cfg(windows)]
#[test]
fn the_path_comes_back_byte_for_byte() {
    let path = std::env::var("PATH").ok();
    let runner = crate::install::SystemRunner {
        path,
        program_dirs: Vec::new(),
    };
    let setup = Setup::new("path-bytes");
    let service = Service {
        manager: Manager::RunKey,
        home: &setup.dir,
        binary: &setup.binary,
        data: &setup.data,
        config_home: &setup.config,
        env: &setup.env,
        runner: &runner,
    };
    let root = format!("Software\\inband-test-{}", std::process::id());
    let open = "$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($root)\n";
    let run = |text: &str, script: &str| {
        let script = format!("{open}{script}");
        service
            .powershell(&[("root", &root), ("text", text)], &script)
            .unwrap()
    };
    // The text between bars, so that its end shows.
    let read = "if ($key.GetValueNames() -contains 'Path') { 'inband:' + $key.GetValueKind('Path') + '|' + $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames') + '|' } else { 'inband:none' }";
    let dir = r"C:\Users\Hélène O'Brien\inband";
    let cases: &[(&str, &str, &str)] = &[
        ("String", "", ";"),
        ("String", r"C:\a", r"C:\a;"),
        (
            "ExpandString",
            r"%USERPROFILE%\WindowsApps;",
            r"%USERPROFILE%\WindowsApps;;",
        ),
        ("String", r";;C:\a;;C:\b\;;", r";;C:\a;;C:\b\;;;"),
        ("ExpandString", ";", ";;"),
    ];
    for (kind, before, added) in cases {
        run(
            before,
            &format!("$key.SetValue('Path', $text, '{kind}'); 'inband:done'"),
        );
        let change = |add: &str| service.change_path(dir, add, &root).unwrap();
        assert_eq!(change("$true"), "added");
        assert_eq!(run("", read), format!("{kind}|{added}{dir}|"));
        assert_eq!(change("$true"), "present");
        assert_eq!(change("$false"), "removed");
        assert_eq!(run("", read), format!("{kind}|{before}|"));
        assert_eq!(change("$false"), "absent");
    }
    // No value before: none after.
    run("", "$key.DeleteValue('Path'); 'inband:done'");
    assert_eq!(service.change_path(dir, "$true", &root).unwrap(), "added");
    assert_eq!(run("", read), format!("ExpandString|{dir}|"));
    assert_eq!(
        service.change_path(dir, "$false", &root).unwrap(),
        "removed"
    );
    assert_eq!(run("", read), "none");
    // An entry that another program added behind stays.
    run(
        &format!(r"C:\a;{dir}\;C:\b;"),
        "$key.SetValue('Path', $text); 'inband:done'",
    );
    assert_eq!(
        service.change_path(dir, "$false", &root).unwrap(),
        "removed"
    );
    assert_eq!(run("", read), r"String|C:\a;C:\b;|");
    run(
        "",
        "[Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($root); 'inband:done'",
    );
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
    // PowerShell ends a string at a curly quote too.
    assert_eq!(
        powershell_quote("a\u{2018}b\u{2019}c\u{201a}d\u{201b}e\u{201c}"),
        "'a\u{2018}\u{2018}b\u{2019}\u{2019}c\u{201a}\u{201a}d\u{201b}\u{201b}e\u{201c}'"
    );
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
