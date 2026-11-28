//! The daemon service of `inband install`, and `inband start`.
//!
//! - Linux: a systemd user unit, and the linger of the user, so that the daemon runs after the
//!   logout.
//! - macOS: a launchd agent of the user in `~/Library/LaunchAgents`, which starts at each login and
//!   restarts after a crash.
//! - Windows: a value in the `Run` key of the user, which runs `inband start` at each logon (see
//!   [`start`]), and a first start through WMI. A process that WMI starts does not belong to the
//!   SSH session, so it keeps running when the session ends. No step needs an administrator.
//!
//! Each step runs its programs through a [`Runner`], so the tests never touch systemd, launchd or
//! the registry. The Windows steps are `PowerShell` scripts. The scripts get their values in
//! UTF-16, so a path with any letter, for example `C:\Users\Hélène`, reaches the registry as it is.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::config::EnvMap;
use crate::install::{
    InstallError, Removal, Report, Runner, read_optional, remove_owned, write_file,
};
use crate::platform::{self, Access};

/// The systemd user unit. `@BIN@` becomes the path of the binary.
const SERVICE_UNIT: &str = include_str!("../assets/inband.service");
/// The name of the systemd unit and of the `Run` value.
const NAME: &str = "inband";
/// The label of the launchd agent, and the name of its file.
pub const LAUNCHD_LABEL: &str = "cc.melow.inband";
/// What the installer did that it cannot see later. It is in the data directory.
const STATE_FILE: &str = "install-state.json";
/// The log of the daemon on macOS and Windows, in the data directory.
pub const DAEMON_LOG: &str = "daemon.log";
/// The start of each line that the `PowerShell` scripts print for the installer.
const MARK: &str = "inband:";
/// The longest command line of a `Run` value that Windows documents (the page "Run and `RunOnce`
/// Registry Keys").
pub const RUN_VALUE_MAX: usize = 260;
/// The tries of `launchctl bootstrap`: right after a `bootout`, launchd can still hold the agent.
const BOOTSTRAP_TRIES: u32 = 3;

/// Starts the daemon through WMI, hidden, with the environment of the script. A process that WMI
/// starts does not belong to the job of the SSH session. `cmd` writes the output of the daemon to
/// the log.
const WINDOWS_START: &str = r#"$ErrorActionPreference = 'Stop'
try {
  $cmd = Join-Path $env:SystemRoot 'System32\cmd.exe'
  $line = $cmd + ' /D /S /C ""' + $bin + '" daemon >> "' + $log + '" 2>&1"'
  $envs = [string[]](Get-ChildItem Env: | ForEach-Object { $_.Name + '=' + $_.Value })
  $si = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{ ShowWindow = [uint16]0; EnvironmentVariables = $envs }
  $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $line; CurrentDirectory = $data; ProcessStartupInformation = $si }
  if ($r.ReturnValue -ne 0) { 'inband:failed WMI error ' + $r.ReturnValue; exit 1 }
  'inband:started ' + $r.ProcessId
} catch {
  'inband:failed ' + $_
  exit 1
}
"#;

/// Stops the daemons of the installed binary, the previous binary (`.old`) included.
const WINDOWS_STOP: &str = r#"$ErrorActionPreference = 'Stop'
try {
  $n = 0
  Get-CimInstance -ClassName Win32_Process -Filter "Name LIKE 'inband%'" |
    Where-Object { $bins -contains $_.ExecutablePath -and $_.CommandLine -match '\sdaemon(\s|$)' } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force; $n++ }
  'inband:stopped ' + $n
} catch {
  'inband:failed ' + $_
  exit 1
}
"#;

/// Sets the `Run` value of the user, or removes it when `$value` is empty.
const WINDOWS_RUN_KEY: &str = r"$ErrorActionPreference = 'Stop'
try {
  $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
  $old = $key.GetValue($name)
  if ($value -eq '') {
    if ($null -eq $old) { 'inband:absent' } else { $key.DeleteValue($name); 'inband:removed' }
  } elseif ($old -ceq $value) {
    'inband:present'
  } else {
    $key.SetValue($name, $value, 'String'); 'inband:set'
  }
} catch {
  'inband:failed ' + $_
  exit 1
}
";

/// Adds `$dir` to the `Path` of the user (`$add` true), or removes it. The other entries stay as
/// they are, `%VARIABLES%` included. Programs that start after it see the change.
const WINDOWS_PATH: &str = r"$ErrorActionPreference = 'Stop'
try {
  $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
  $exists = $key.GetValueNames() -contains 'Path'
  $old = ''
  $kind = 'ExpandString'
  if ($exists) {
    $old = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    $kind = $key.GetValueKind('Path')
  }
  $parts = @($old -split ';')
  $entry = $dir.TrimEnd('\')
  $found = @($parts | Where-Object { $_.TrimEnd('\') -eq $entry }).Count -gt 0
  if ($add) {
    if ($found) { 'inband:present'; exit 0 }
    $new = $old.TrimEnd(';')
    if ($new -eq '') { $new = $dir } else { $new = $new + ';' + $dir }
    $key.SetValue('Path', $new, $kind)
    $state = 'added'
  } else {
    if (-not $found) { 'inband:absent'; exit 0 }
    $kept = @($parts | Where-Object { $_.TrimEnd('\') -ne $entry })
    $new = $kept -join ';'
    if ($new.Trim(';') -eq '') { $key.DeleteValue('Path') } else { $key.SetValue('Path', $new, $kind) }
    $state = 'removed'
  }
  # Each change of a user variable through .NET tells the programs that the environment changed.
  [Environment]::SetEnvironmentVariable('INBAND_PATH_CHANGED', '1', 'User')
  [Environment]::SetEnvironmentVariable('INBAND_PATH_CHANGED', $null, 'User')
  'inband:' + $state
} catch {
  'inband:failed ' + $_
  exit 1
}
";

/// The program that starts the daemon at login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    /// Linux: a systemd user unit.
    Systemd,
    /// macOS: a launchd agent of the user.
    Launchd,
    /// Windows: the `Run` key of the user.
    RunKey,
}

/// The service manager of this system.
pub const MANAGER: Manager = if cfg!(windows) {
    Manager::RunKey
} else if cfg!(target_os = "macos") {
    Manager::Launchd
} else {
    Manager::Systemd
};

/// The places of the service, for one user.
pub struct Service<'a> {
    pub manager: Manager,
    /// The home directory: macOS keeps the agents of the user in it.
    pub home: &'a Path,
    /// The installed binary.
    pub binary: &'a Path,
    /// The data directory.
    pub data: &'a Path,
    /// `$XDG_CONFIG_HOME`, else `~/.config`.
    pub config_home: &'a Path,
    pub env: &'a EnvMap,
    pub runner: &'a dyn Runner,
}

impl Service<'_> {
    /// Installs and starts the service.
    ///
    /// # Errors
    ///
    /// Returns an error when a file cannot be read or written. A failed program is in the report.
    pub fn install(&self, report: &mut Report) -> Result<(), InstallError> {
        match self.manager {
            Manager::Systemd => self.install_systemd(report),
            Manager::Launchd => self.install_launchd(report),
            Manager::RunKey => {
                self.install_windows(report);
                Ok(())
            }
        }
    }

    /// Stops and removes the service. Safe to run when nothing is installed.
    ///
    /// # Errors
    ///
    /// Returns an error when a file cannot be read or removed. A failed program is in the report.
    pub fn uninstall(&self, report: &mut Report) -> Result<(), InstallError> {
        match self.manager {
            Manager::Systemd => self.uninstall_systemd(report),
            Manager::Launchd => self.uninstall_launchd(report),
            Manager::RunKey => {
                self.uninstall_windows(report);
                Ok(())
            }
        }
    }

    fn unit(&self) -> PathBuf {
        self.config_home.join("systemd/user/inband.service")
    }

    fn log(&self) -> PathBuf {
        self.data.join(DAEMON_LOG)
    }

    fn install_systemd(&self, report: &mut Report) -> Result<(), InstallError> {
        let Some(systemctl) = self.runner.find("systemctl") else {
            report.say("no systemctl");
            report.todo.push(format!(
                "Start the daemon yourself: {} daemon",
                self.binary.display()
            ));
            return Ok(());
        };
        let path = self.unit();
        let units = path.parent().unwrap_or(self.config_home);
        create_dir(units)?;
        // The service of an earlier name uses the same port.
        let old = units.join("agent-bridge.service");
        if old.exists() {
            self.runner
                .run(&systemctl, &["--user", "disable", "--now", "agent-bridge"]);
            std::fs::remove_file(&old).map_err(|source| InstallError::Io {
                path: old.clone(),
                source,
            })?;
            report.say("stopped and removed the old agent-bridge service");
        }
        let unit = SERVICE_UNIT.replace("@BIN@", &platform::shell_quote(self.binary));
        write_file(&path, &unit, Some(Access::Readable))?;
        for args in [
            &["--user", "daemon-reload"][..],
            &["--user", "enable", NAME],
            &["--user", "restart", NAME],
        ] {
            let (ok, output) = self.runner.run(&systemctl, args);
            if !ok {
                report.fail(format!(
                    "systemctl {} failed: {}",
                    args.join(" "),
                    output.trim()
                ));
                return Ok(());
            }
        }
        report.say("service inband enabled and restarted");
        self.enable_linger(report)
    }

    /// The user name for `loginctl`.
    fn user(&self) -> Option<&str> {
        ["USER", "LOGNAME"]
            .iter()
            .find_map(|name| self.env.get(*name).filter(|value| !value.is_empty()))
            .map(String::as_str)
    }

    /// Lets the services of the user run without a session, so the daemon survives the logout.
    /// The state file records a linger that the installer turned on: only that one goes at the
    /// uninstall.
    fn enable_linger(&self, report: &mut Report) -> Result<(), InstallError> {
        let logout = "the daemon stops when your last session ends";
        let (Some(loginctl), Some(user)) = (self.runner.find("loginctl"), self.user()) else {
            report.say(format!("no loginctl or no USER: {logout}"));
            return Ok(());
        };
        let (ok, output) = self.runner.run(
            &loginctl,
            &["show-user", user, "--property=Linger", "--value"],
        );
        if ok && output.trim() == "yes" {
            report.say("linger is on: the daemon runs after your logout");
            return Ok(());
        }
        let (ok, output) = self.runner.run(&loginctl, &["enable-linger", user]);
        if ok {
            let mut state = read_state(self.data)?;
            state["linger"] = json!(user);
            write_state(self.data, &state)?;
            report.say("linger enabled: the daemon runs after your logout");
        } else {
            report.say(format!(
                "loginctl enable-linger was refused ({}): {logout}",
                output.trim()
            ));
            report.todo.push(format!(
                "So that the daemon runs after your logout, run: sudo loginctl enable-linger {user}"
            ));
        }
        Ok(())
    }

    fn uninstall_systemd(&self, report: &mut Report) -> Result<(), InstallError> {
        let path = self.unit();
        let systemctl = self.runner.find("systemctl");
        if let Some(systemctl) = &systemctl
            && path.exists()
        {
            let (ok, output) = self
                .runner
                .run(systemctl, &["--user", "disable", "--now", NAME]);
            if ok {
                report.say("service inband stopped and disabled");
            } else {
                report.fail(format!(
                    "systemctl --user disable --now inband failed: {}",
                    output.trim()
                ));
            }
        }
        // `disable` removes this link. Without systemctl, or after a failure, it can stay.
        let wants = self
            .config_home
            .join("systemd/user/default.target.wants/inband.service");
        if wants.is_symlink() {
            std::fs::remove_file(&wants).map_err(|source| InstallError::Io {
                path: wants.clone(),
                source,
            })?;
        }
        match remove_owned(&path, report)? {
            Removal::Removed => {
                if let Some(systemctl) = &systemctl {
                    self.runner.run(systemctl, &["--user", "daemon-reload"]);
                }
            }
            Removal::Absent => report.say("no service to remove"),
            Removal::Kept => {}
        }

        let mut state = read_state(self.data)?;
        if let Some(user) = state["linger"].as_str().map(str::to_owned) {
            match self.runner.find("loginctl") {
                Some(loginctl) => {
                    let (ok, output) = self.runner.run(&loginctl, &["disable-linger", &user]);
                    if ok {
                        report.say("linger disabled, as before the install");
                    } else {
                        report.fail(format!(
                            "loginctl disable-linger {user} failed: {}",
                            output.trim()
                        ));
                    }
                }
                None => report.todo.push(format!(
                    "The install enabled linger. To disable it, run: loginctl disable-linger {user}"
                )),
            }
            if let Some(object) = state.as_object_mut() {
                object.shift_remove("linger");
            }
            write_state(self.data, &state)?;
        }
        Ok(())
    }

    /// `~/Library/LaunchAgents/<label>.plist`.
    fn plist(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{LAUNCHD_LABEL}.plist"))
    }

    /// The launchd domain of the login session of the user: `gui/<uid>`.
    fn launchd_domain(&self) -> Result<String, String> {
        let id = self.runner.find("id").ok_or("no id program")?;
        let (ok, output) = self.runner.run(&id, &["-u"]);
        let uid = output.trim();
        if ok && !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()) {
            Ok(format!("gui/{uid}"))
        } else {
            Err(format!("id -u failed: {uid}"))
        }
    }

    fn install_launchd(&self, report: &mut Report) -> Result<(), InstallError> {
        let Some(launchctl) = self.runner.find("launchctl") else {
            report.say("no launchctl");
            report.todo.push(format!(
                "Start the daemon yourself: {} daemon",
                self.binary.display()
            ));
            return Ok(());
        };
        let path = self.plist();
        create_dir(path.parent().unwrap_or(self.home))?;
        let log = self.log();
        write_file(
            &path,
            &launchd_plist(self.binary, self.data, &log),
            Some(Access::Readable),
        )?;
        let domain = match self.launchd_domain() {
            Ok(domain) => domain,
            Err(error) => {
                report.fail(format!("cannot find your launchd domain: {error}"));
                return Ok(());
            }
        };
        let target = format!("{domain}/{LAUNCHD_LABEL}");
        let plist = path.display().to_string();
        // A loaded agent keeps its old plist and binary: it goes out, then comes back.
        if self.runner.run(&launchctl, &["print", &target]).0 {
            self.runner.run(&launchctl, &["bootout", &target]);
        }
        let mut failure = String::new();
        for attempt in 1..=BOOTSTRAP_TRIES {
            let (ok, output) = self.runner.run(&launchctl, &["bootstrap", &domain, &plist]);
            if ok {
                report.say(format!(
                    "agent {LAUNCHD_LABEL} loaded: it starts at each login, its log is {}",
                    log.display()
                ));
                return Ok(());
            }
            output.trim().clone_into(&mut failure);
            if attempt < BOOTSTRAP_TRIES {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        report.fail(format!(
            "launchctl bootstrap {domain} {plist} failed: {failure}. Without a desktop session \
             (SSH only), the agent starts at your next login"
        ));
        Ok(())
    }

    fn uninstall_launchd(&self, report: &mut Report) -> Result<(), InstallError> {
        let path = self.plist();
        if let (Some(launchctl), Ok(domain)) =
            (self.runner.find("launchctl"), self.launchd_domain())
        {
            let target = format!("{domain}/{LAUNCHD_LABEL}");
            if self.runner.run(&launchctl, &["print", &target]).0 {
                let (ok, output) = self.runner.run(&launchctl, &["bootout", &target]);
                if ok {
                    report.say(format!("agent {LAUNCHD_LABEL} stopped"));
                } else {
                    report.fail(format!(
                        "launchctl bootout {target} failed: {}",
                        output.trim()
                    ));
                }
            }
        }
        if remove_owned(&path, report)? == Removal::Absent {
            report.say("no agent to remove");
        }
        Ok(())
    }

    /// Runs a `PowerShell` script with these variables, and returns the mark that it printed, or
    /// the failure.
    fn powershell(&self, variables: &[(&str, &str)], script: &str) -> Result<String, String> {
        let Some(powershell) = self.runner.find("powershell") else {
            return Err("no powershell".to_owned());
        };
        let script = with_variables(variables, script);
        let args = powershell_args(&script, false);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (ok, output) = self.runner.run(&powershell, &args);
        let mark = output
            .lines()
            .find_map(|line| line.trim().strip_prefix(MARK))
            .map(str::to_owned);
        match mark {
            Some(mark) if ok && !mark.starts_with("failed") => Ok(mark),
            Some(mark) => Err(mark),
            None => Err(output.trim().to_owned()),
        }
    }

    fn old_binary(&self) -> PathBuf {
        self.binary.with_extension("old")
    }

    /// Stops the running daemons. Returns `false` after a failure, which is in the report.
    fn stop_windows(&self, report: &mut Report) -> bool {
        let bins = format!(
            "@({}, {})",
            powershell_quote(&self.binary.display().to_string()),
            powershell_quote(&self.old_binary().display().to_string())
        );
        match self.powershell(&[], &format!("$bins = {bins}\n{WINDOWS_STOP}")) {
            Ok(mark) if mark == "stopped 0" => true,
            Ok(mark) => {
                report.say(format!("daemon {mark}"));
                true
            }
            Err(error) => {
                report.fail(format!("cannot stop the daemon: {error}"));
                false
            }
        }
    }

    /// The command that the `Run` key runs at logon: the installed binary, which starts the daemon
    /// in the background (see [`start`]). It must fit in [`RUN_VALUE_MAX`].
    fn logon_command(&self) -> Result<String, String> {
        let command = format!(
            "{} start --dir {}",
            windows_argument(self.binary),
            windows_argument(self.data)
        );
        let length = command.chars().count();
        if length > RUN_VALUE_MAX {
            return Err(format!(
                "the logon command has {length} characters, Windows allows {RUN_VALUE_MAX}: \
                 {command}. Use a shorter data directory (INBAND_HOME)"
            ));
        }
        Ok(command)
    }

    fn install_windows(&self, report: &mut Report) {
        match self.logon_command() {
            Ok(command) => {
                match self.powershell(&[("name", NAME), ("value", &command)], WINDOWS_RUN_KEY) {
                    Ok(_) => {
                        report.say("starts at each logon (Run key of the user, no administrator)");
                    }
                    Err(error) => report.fail(format!("cannot set the Run key: {error}")),
                }
            }
            Err(error) => report.fail(format!("cannot set the Run key: {error}")),
        }
        if !self.stop_windows(report) {
            return;
        }
        let (bin, log, data) = (
            self.binary.display().to_string(),
            self.log().display().to_string(),
            self.data.display().to_string(),
        );
        let variables = [("bin", bin.as_str()), ("log", &log), ("data", &data)];
        match self.powershell(&variables, WINDOWS_START) {
            Ok(mark) => report.say(format!("daemon {mark}, its log is {log}")),
            Err(error) => report.fail(format!("cannot start the daemon: {error}")),
        }
    }

    fn uninstall_windows(&self, report: &mut Report) {
        match self.powershell(&[("name", NAME), ("value", "")], WINDOWS_RUN_KEY) {
            Ok(mark) if mark == "removed" => report.say("logon start removed"),
            Ok(_) => report.say("no logon start to remove"),
            Err(error) => report.fail(format!("cannot remove the Run key: {error}")),
        }
        self.stop_windows(report);
    }

    /// Adds the directory of the binary to the `Path` of the user, on Windows. On Linux and macOS
    /// the installer only checks the `PATH`: a shell profile is the user's.
    pub fn add_to_path(&self, report: &mut Report) {
        let Some(dir) = self.binary.parent() else {
            return;
        };
        if self.manager != Manager::RunKey {
            let on_path = self
                .env
                .get("PATH")
                .is_some_and(|path| std::env::split_paths(path).any(|entry| entry == dir));
            if !on_path {
                report.todo.push(format!(
                    "{} is not on your PATH. Add it to your shell profile, or run {} by its full path",
                    dir.display(),
                    self.binary.display()
                ));
            }
            return;
        }
        let dir = dir.display().to_string();
        match self.powershell(&[("dir", &dir), ("add", "$true")], WINDOWS_PATH) {
            Ok(mark) if mark == "added" => {
                report.say(format!("{dir} added to your Path"));
                report
                    .todo
                    .push("Open a new terminal to run inband by its name".to_owned());
            }
            Ok(_) => report.say(format!("{dir} is on your Path")),
            Err(error) => report.fail(format!("cannot add {dir} to your Path: {error}")),
        }
    }

    /// Removes the directory of the binary from the `Path` of the user, on Windows.
    pub fn remove_from_path(&self, report: &mut Report) {
        let Some(dir) = self.binary.parent() else {
            return;
        };
        if self.manager != Manager::RunKey {
            return;
        }
        let dir = dir.display().to_string();
        match self.powershell(&[("dir", &dir), ("add", "$false")], WINDOWS_PATH) {
            Ok(mark) if mark == "removed" => report.say(format!("{dir} removed from your Path")),
            Ok(_) => {}
            Err(error) => report.fail(format!("cannot remove {dir} from your Path: {error}")),
        }
    }
}

fn create_dir(dir: &Path) -> Result<(), InstallError> {
    std::fs::create_dir_all(dir).map_err(|source| InstallError::Io {
        path: dir.to_owned(),
        source,
    })
}

/// The launchd agent: the daemon at each login, again after a crash, with its output in `log`.
/// A clean stop (exit 0) stays stopped.
#[must_use]
pub fn launchd_plist(binary: &Path, data: &Path, log: &Path) -> String {
    let text = |path: &Path| xml_escape(&path.display().to_string());
    let (binary, data, log) = (text(binary), text(data), text(log));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- InBand daemon: mail between the coding agents of this user. Written by inband install. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LAUNCHD_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{binary}</string>
    <string>daemon</string>
    <string>--dir</string>
    <string>{data}</string>
  </array>
  <key>WorkingDirectory</key>
  <string>{data}</string>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    )
}

/// A text as XML character data.
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Where to look when the daemon does not answer.
#[must_use]
pub fn health_hint(manager: Manager, binary: &Path, data: &Path) -> String {
    let log = data.join(DAEMON_LOG);
    match manager {
        Manager::Systemd => format!(
            "journalctl --user -u inband -n 30, or run {} daemon",
            binary.display()
        ),
        Manager::Launchd => format!(
            "launchctl print gui/$(id -u)/{LAUNCHD_LABEL}, the log {}, or run {} daemon",
            log.display(),
            binary.display()
        ),
        Manager::RunKey => format!("{}, or run \"{}\" daemon", log.display(), binary.display()),
    }
}

/// A path as one argument of a Windows command line. A Windows path has no `"`. A last `\` would
/// escape the closing quote: `D:\` becomes `"D:\."`.
fn windows_argument(path: &Path) -> String {
    let mut text = path.display().to_string();
    if text.ends_with('\\') {
        text.push('.');
    }
    format!("\"{text}\"")
}

/// What [`start`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    /// A new daemon runs, with this process id.
    Spawned(u32),
    /// A daemon already listens on this port: nothing started.
    Running(u16),
}

/// Starts `binary daemon --dir <data>` in the background, apart from this process, with its output
/// appended to the log in `data`. When a program already listens on the port of `config.json`,
/// it starts nothing. The logon of Windows runs it through `inband start`: the `Run` key allows a
/// short command only.
///
/// # Errors
///
/// Returns an error when the log cannot be opened or the binary cannot start.
pub fn start(binary: &Path, data: &Path) -> std::io::Result<Started> {
    let port = configured_port(data);
    if port_in_use(port) {
        return Ok(Started::Running(port));
    }
    platform::create_private_dir(data)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join(DAEMON_LOG))?;
    let mut command = std::process::Command::new(binary);
    command
        .arg("daemon")
        .arg("--dir")
        .arg(data)
        .current_dir(data)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    platform::detach(&mut command);
    Ok(Started::Spawned(command.spawn()?.id()))
}

/// The port of `config.json` in `data`, else the default port.
fn configured_port(data: &Path) -> u16 {
    std::fs::read_to_string(data.join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|config| config["port"].as_u64())
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .unwrap_or(crate::install::DEFAULT_PORT)
}

/// Returns `true` when a program accepts connections on this port of the loopback address.
fn port_in_use(port: u16) -> bool {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(500)).is_ok()
}

/// Puts `$name = 'value'` lines before a script. A value that starts with `$` is a `PowerShell`
/// value, for example `$true`.
fn with_variables(variables: &[(&str, &str)], script: &str) -> String {
    let mut text = String::new();
    for (name, value) in variables {
        let value = if value.starts_with('$') {
            (*value).to_owned()
        } else {
            powershell_quote(value)
        };
        let _ = writeln!(text, "${name} = {value}");
    }
    text.push_str(script);
    text
}

/// A text as one `PowerShell` string, with no expansion in it.
fn powershell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The arguments that run a script: in base64 UTF-16, so no shell or quote changes it.
fn powershell_args(script: &str, hidden: bool) -> Vec<String> {
    let mut args = vec!["-NoProfile".to_owned(), "-NonInteractive".to_owned()];
    if hidden {
        args.extend(["-WindowStyle".to_owned(), "Hidden".to_owned()]);
    }
    args.push("-EncodedCommand".to_owned());
    args.push(encode_command(script));
    args
}

/// A script for `-EncodedCommand`: base64 of its UTF-16LE bytes.
fn encode_command(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                text.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// Reads the install state of `data`: an empty object when there is none.
///
/// # Errors
///
/// Returns an error when the file exists but cannot be read.
pub(crate) fn read_state(data: &Path) -> Result<Value, InstallError> {
    let path = data.join(STATE_FILE);
    Ok(read_optional(&path)?
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({})))
}

/// Writes the state, or removes the file when the state is empty.
pub(crate) fn write_state(data: &Path, state: &Value) -> Result<(), InstallError> {
    let path = data.join(STATE_FILE);
    if state.as_object().is_none_or(serde_json::Map::is_empty) {
        return match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(InstallError::Io {
                path,
                source: error,
            }),
            _ => Ok(()),
        };
    }
    create_dir(data)?;
    write_file(&path, &format!("{state}\n"), Some(Access::Private))
}

/// The binary that `inband install --binary` recorded in `data`, when it kept one in place.
#[must_use]
pub fn recorded_binary(data: &Path) -> Option<PathBuf> {
    read_state(data)
        .ok()?
        .get("binary")
        .and_then(Value::as_str)
        .map(PathBuf::from)
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
