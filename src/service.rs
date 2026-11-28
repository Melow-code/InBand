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
    InstallError, OURS_MARKER, Removal, Report, Runner, read_optional, remove_owned, write_file,
};
use crate::platform::{self, Access};

/// The systemd user unit. `@BIN@` becomes the path of the binary.
const SERVICE_UNIT: &str = include_str!("../assets/inband.service");
/// The name of the systemd unit and of the `Run` value.
const NAME: &str = "inband";
/// The label of the launchd agent, and the name of its file.
pub const LAUNCHD_LABEL: &str = "cc.melow.inband";
/// What the installer did that it cannot see later. It is in the data directory.
pub(crate) const STATE_FILE: &str = "install-state.json";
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

/// Finds the processes that run one of the binaries `$bins`, this command (`$own`) excluded.
const WINDOWS_USERS: &str = r"$ErrorActionPreference = 'Stop'
try {
  $ids = @(Get-CimInstance -ClassName Win32_Process |
    Where-Object { $bins -contains $_.ExecutablePath -and $_.ProcessId -ne $own } |
    ForEach-Object { $_.ProcessId })
  'inband:users ' + ($ids -join ', ')
} catch {
  'inband:failed ' + $_
  exit 1
}
";

/// Waits for the end of the process `$own`, then removes the files `$bins` and the directory
/// `$dir` when it is empty.
const WINDOWS_REMOVE_LATER: &str = r"$ErrorActionPreference = 'SilentlyContinue'
[Environment]::CurrentDirectory = $env:SystemRoot
Set-Location -LiteralPath $env:SystemRoot
Wait-Process -Id $own -Timeout 60
for ($i = 0; $i -lt 20; $i++) {
  $left = @($bins | Where-Object { Test-Path -LiteralPath $_ })
  if ($left.Count -eq 0) { break }
  $left | ForEach-Object { Remove-Item -LiteralPath $_ -Force }
  Start-Sleep -Milliseconds 500
}
if (-not (Get-ChildItem -LiteralPath $dir -Force)) { Remove-Item -LiteralPath $dir -Force }
";

/// Sets the `Run` value of the user, or removes it when `$value` is empty. Only a value of InBand
/// is replaced or removed.
const WINDOWS_RUN_KEY: &str = r"$ErrorActionPreference = 'Stop'
try {
  $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
  $old = $key.GetValue($name)
  if ($value -eq '') {
    if ($null -eq $old) { 'inband:absent' }
    elseif (-not ([string]$old).Contains(' start --dir ')) { 'inband:kept' } else { $key.DeleteValue($name); 'inband:removed' }
  } elseif ($old -ceq $value) {
    'inband:present'
  } elseif ($null -ne $old -and -not ([string]$old).Contains(' start --dir ')) {
    'inband:kept'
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

/// The checks, 100 ms apart, that a daemon stopped. A daemon gives its open requests
/// [`crate::daemon::SHUTDOWN_GRACE`], so the checks last longer.
const STOP_TRIES: u32 = 100;
/// The checks, 100 ms apart, that the port of a daemon that stopped is free.
const PORT_TRIES: u32 = 20;
/// The checks, 100 ms apart, that the daemon of [`start`] listens.
const START_TRIES: u32 = 50;
/// A text of the systemd unit of v1. A unit without it and without [`OURS_MARKER`] is the user's.
const V1_UNIT_MARKER: &str = "Description=inband MCP daemon";
/// The lock of [`start`], in the data directory: one start at a time.
pub(crate) const START_LOCK: &str = "start.lock";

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
            Manager::Systemd => {
                self.uninstall_systemd(report)?;
                self.stop_unix(report);
                Ok(())
            }
            Manager::Launchd => {
                self.uninstall_launchd(report)?;
                self.stop_unix(report);
                Ok(())
            }
            Manager::RunKey => {
                self.uninstall_windows(report);
                Ok(())
            }
        }
    }

    /// Stops the daemon that the user started, then checks that the port is free: the service
    /// cannot listen on it while another program does, and that program would answer as if the
    /// daemon had restarted. Returns `false`, with a failure in the report, when it is not free.
    /// `again` is the command that starts the service later.
    fn make_room(&self, again: &str, report: &mut Report) -> bool {
        if self.manager != Manager::RunKey {
            self.stop_unix(report);
        }
        let port = configured_port(self.data);
        for attempt in 1..=PORT_TRIES {
            if !self.runner.port_in_use(port) {
                return true;
            }
            if attempt < PORT_TRIES {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        report.port_taken = true;
        report.fail(format!(
            "the daemon did NOT restart: another program listens on 127.0.0.1:{port}, for example \
             a daemon that another binary or another user started. Stop it, then run: {again}"
        ));
        false
    }

    /// Tells that the daemon that runs is not the new one, when the installer does not start it.
    /// Returns `false` when no daemon runs.
    pub(crate) fn say_not_restarted(&self, report: &mut Report) -> bool {
        let port = configured_port(self.data);
        let running = self.runner.port_in_use(port);
        if running {
            report.todo.push(format!(
                "A daemon already listens on 127.0.0.1:{port}. It did NOT restart: stop it, then \
                 start it again ({} daemon)",
                self.binary.display()
            ));
        }
        running
    }

    /// Tells the user to start the daemon, without a service manager.
    fn say_start(&self, report: &mut Report) {
        if !self.say_not_restarted(report) {
            report.todo.push(format!(
                "Start the daemon yourself: {} daemon",
                self.binary.display()
            ));
        }
    }

    /// Returns `true`, with a failure in the report, when a file of the user has the name of the
    /// service file.
    fn is_foreign(path: &Path, text: Option<&str>, report: &mut Report) -> bool {
        let foreign =
            text.is_some_and(|text| !text.contains(OURS_MARKER) && !text.contains(V1_UNIT_MARKER));
        if foreign {
            report.fail(format!(
                "{} is yours, left untouched: the service is NOT installed. Move your file, then \
                 run inband install again",
                path.display()
            ));
        }
        foreign
    }

    /// Stops a daemon that the service manager does not own, or could not stop: one that
    /// `inband start` or the user started.
    fn stop_unix(&self, report: &mut Report) {
        let (Some(ps), Some(sh)) = (self.runner.find("ps"), self.runner.find("sh")) else {
            return;
        };
        let daemons = || {
            let (_, output) = self.runner.run(&ps, &["xww", "-o", "pid=,args="]);
            self.daemon_ids(&output)
        };
        let found = daemons();
        if found.is_empty() {
            return;
        }
        self.runner
            .run(&sh, &["-c", &format!("kill -TERM {}", found.join(" "))]);
        for _ in 0..STOP_TRIES {
            if daemons().is_empty() {
                report.say(format!("daemon stopped (process {})", found.join(", ")));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        report.fail(format!(
            "the daemon (process {}) does not stop",
            found.join(", ")
        ));
    }

    /// The ids of the daemons in the output of `ps`: they run the installed binary, on this data
    /// directory. A daemon with another `--dir` is not of this install.
    fn daemon_ids(&self, output: &str) -> Vec<String> {
        let mut programs = vec![self.binary.display().to_string()];
        if self.runner.find(NAME).as_deref() == Some(self.binary) {
            programs.push(NAME.to_owned());
        }
        let data = self.data.display().to_string();
        output
            .lines()
            .filter_map(|line| {
                let (id, command) = line.trim().split_once(' ')?;
                let arguments = programs.iter().find_map(|program| {
                    let rest = command.trim().strip_prefix(program.as_str())?;
                    rest.strip_prefix(" daemon")
                })?;
                let ours = arguments.is_empty()
                    || [" --dir ", " --dir="]
                        .iter()
                        .any(|flag| arguments.strip_prefix(flag) == Some(data.as_str()));
                let number = id.bytes().all(|b| b.is_ascii_digit());
                (ours && number).then(|| id.to_owned())
            })
            .collect()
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
            self.say_start(report);
            return Ok(());
        };
        let path = self.unit();
        let before = read_optional(&path)?;
        if Self::is_foreign(&path, before.as_deref(), report) {
            return Ok(());
        }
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
            &["--user", "stop", NAME],
        ] {
            if !self.systemctl(&systemctl, args, report) {
                return Ok(());
            }
        }
        if self.make_room("systemctl --user restart inband", report)
            && self.systemctl(&systemctl, &["--user", "restart", NAME], report)
        {
            report.say("service inband enabled and restarted");
        }
        self.enable_linger(before.is_none(), report)
    }

    /// Runs `systemctl`. Returns `false` after a failure, which is in the report.
    fn systemctl(&self, systemctl: &Path, args: &[&str], report: &mut Report) -> bool {
        let (ok, output) = self.runner.run(systemctl, args);
        if !ok {
            report.fail(format!(
                "systemctl {} failed: {}",
                args.join(" "),
                output.trim()
            ));
        }
        ok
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
    /// uninstall. An upgrade does not turn it on: the user can have turned it off.
    fn enable_linger(&self, first: bool, report: &mut Report) -> Result<(), InstallError> {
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
        if !first {
            report.say(format!(
                "linger is off, left as it is: {logout}. To change it, run: loginctl enable-linger {user}"
            ));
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
            && read_optional(&path)?.is_some_and(|text| text.contains(OURS_MARKER))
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
        // The link of a unit of the user stays with it.
        let owned = read_optional(&path)?.is_none_or(|text| text.contains(OURS_MARKER));
        if owned && wants.is_symlink() {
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
            let mut done = true;
            match self.runner.find("loginctl") {
                Some(loginctl) => {
                    let (ok, output) = self.runner.run(&loginctl, &["disable-linger", &user]);
                    if ok {
                        report.say("linger disabled, as before the install");
                    } else {
                        done = false;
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
            // After a failure, the next uninstall tries again.
            if done && let Some(object) = state.as_object_mut() {
                object.shift_remove("linger");
                write_state(self.data, &state)?;
            }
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
            self.say_start(report);
            return Ok(());
        };
        let path = self.plist();
        if Self::is_foreign(&path, read_optional(&path)?.as_deref(), report) {
            return Ok(());
        }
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
        if !self.make_room(&format!("launchctl bootstrap {domain} {plist}"), report) {
            return Ok(());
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

    /// The processes that run one of `files`, this command excluded, as Windows sees them.
    pub(crate) fn windows_users(&self, files: &[PathBuf]) -> Result<String, String> {
        let script = format!(
            "{}{WINDOWS_USERS}",
            files_and_own_id(&with_long_names(files))
        );
        let mark = self.powershell(&[], &script)?;
        Ok(mark
            .strip_prefix("users")
            .unwrap_or_default()
            .trim()
            .to_owned())
    }

    /// Starts a hidden script that removes `files`, and `dir` when it is empty, after the end of
    /// this command: Windows does not remove a program that runs. Returns whether it started.
    pub(crate) fn remove_later(&self, files: &[PathBuf], dir: &Path) -> bool {
        let Some(powershell) = self.runner.find("powershell") else {
            return false;
        };
        let script = with_variables(
            &[("dir", &dir.display().to_string())],
            &format!("{}{WINDOWS_REMOVE_LATER}", files_and_own_id(files)),
        );
        let args = powershell_args(&script, true);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.runner.spawn(&powershell, &args)
    }

    /// Stops the running daemons. Returns `false` after a failure, which is in the report.
    fn stop_windows(&self, report: &mut Report) -> bool {
        let bins = files_and_own_id(&with_long_names(&[
            self.binary.to_owned(),
            self.old_binary(),
        ]));
        match self.powershell(&[], &format!("{bins}{WINDOWS_STOP}")) {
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
                    Ok(mark) if mark == "kept" => report.fail(
                        "the Run value inband is not from InBand, left untouched: the daemon does \
                         NOT start at logon. Remove that value, then run inband install again",
                    ),
                    Ok(_) => {
                        report.say("starts at each logon (Run key of the user, no administrator)");
                    }
                    Err(error) => report.fail(format!("cannot set the Run key: {error}")),
                }
            }
            Err(error) => report.fail(format!("cannot set the Run key: {error}")),
        }
        if !self.stop_windows(report)
            || !self.make_room(&format!("\"{}\" start", self.binary.display()), report)
        {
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
            Ok(mark) if mark == "kept" => {
                report.say("the Run value inband is not from InBand, left untouched");
            }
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
                // Only an entry that the installer added goes at the uninstall.
                let recorded = read_state(self.data).and_then(|mut state| {
                    state["path"] = json!(dir);
                    write_state(self.data, &state)
                });
                if let Err(error) = recorded {
                    report.fail(error.to_string());
                }
                report.say(format!("{dir} added to your Path"));
                report
                    .todo
                    .push("Open a new terminal to run inband by its name".to_owned());
            }
            Ok(_) => report.say(format!("{dir} is on your Path")),
            Err(error) => report.fail(format!("cannot add {dir} to your Path: {error}")),
        }
    }

    /// Removes the directory that the installer added to the `Path` of the user, on Windows.
    ///
    /// # Errors
    ///
    /// Returns an error when the install state cannot be read or written.
    pub fn remove_from_path(&self, report: &mut Report) -> Result<(), InstallError> {
        let mut state = read_state(self.data)?;
        let Some(dir) = state["path"].as_str().map(str::to_owned) else {
            return Ok(());
        };
        if self.manager != Manager::RunKey {
            return Ok(());
        }
        match self.powershell(&[("dir", &dir), ("add", "$false")], WINDOWS_PATH) {
            Ok(mark) => {
                if mark == "removed" {
                    report.say(format!("{dir} removed from your Path"));
                }
                if let Some(object) = state.as_object_mut() {
                    object.shift_remove("path");
                }
                write_state(self.data, &state)?;
            }
            Err(error) => report.fail(format!("cannot remove {dir} from your Path: {error}")),
        }
        Ok(())
    }
}

/// These files, and the long form of each path that has another one: a process can run
/// `C:\Users\RUNNER~1\x.exe` as `C:\Users\runneradmin\x.exe`.
fn with_long_names(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut all = files.to_vec();
    for file in files {
        let Ok(long) = std::fs::canonicalize(file) else {
            continue;
        };
        let text = long.display().to_string();
        let long = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
        if !all.contains(&long) {
            all.push(long);
        }
    }
    all
}

/// The variables `$bins` (these files) and `$own` (the id of this process).
fn files_and_own_id(files: &[PathBuf]) -> String {
    let list: Vec<String> = files
        .iter()
        .map(|path| powershell_quote(&path.display().to_string()))
        .collect();
    format!(
        "$bins = @({})\n$own = {}\n",
        list.join(", "),
        std::process::id()
    )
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

/// The version of the daemon in its `/health` answer, when it is not the version of this binary. A
/// daemon before 2.1 gives none.
#[must_use]
pub fn other_version(health: &Value) -> Option<String> {
    match health["version"].as_str() {
        Some(env!("CARGO_PKG_VERSION")) => None,
        Some(version) => Some(version.to_owned()),
        None => Some("older than 2.1".to_owned()),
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
    /// A program already listens on this port, usually the daemon: nothing started.
    Running(u16),
}

/// Starts `binary daemon --dir <data>` in the background, apart from this process, with its output
/// appended to the log in `data`. When a program already listens on the port of `config.json`,
/// it starts nothing. The logon of Windows runs it through `inband start`: the `Run` key allows a
/// short command only.
///
/// It returns when the daemon listens, or after 5 s. A second start at the same time waits for the
/// first one, then finds its daemon.
///
/// # Errors
///
/// Returns an error when the log cannot be opened, or the binary cannot start or ends at once.
pub fn start(binary: &Path, data: &Path) -> std::io::Result<Started> {
    let port = configured_port(data);
    if port_in_use(port) {
        return Ok(Started::Running(port));
    }
    platform::create_private_dir(data)?;
    // The lock goes with the handle, at the end of this function or of the process.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(START_LOCK))?;
    lock.lock()?;
    if port_in_use(port) {
        return Ok(Started::Running(port));
    }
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
    let mut child = command.spawn()?;
    for _ in 0..START_TRIES {
        if let Some(status) = child.try_wait()? {
            return Err(std::io::Error::other(format!(
                "it ended at once ({status}), see {DAEMON_LOG}"
            )));
        }
        if port_in_use(port) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(Started::Spawned(child.id()))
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
pub(crate) fn port_in_use(port: u16) -> bool {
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

/// A text as one `PowerShell` string, with no expansion in it. `PowerShell` ends the string at a
/// curly quote too, and reads two of any of them as one.
fn powershell_quote(text: &str) -> String {
    let mut quoted = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(c);
        }
        quoted.push(c);
    }
    quoted.push('\'');
    quoted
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
