//! The `inband` command: the daemon, the hooks, the shims, the side of the `OpenCode` plugin, and
//! the installer.

use std::io::{Read, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::{Parser, Subcommand, ValueEnum};
use inband::agents::{AgentReport, EventSink};
use inband::assets::ClientDirs;
use inband::client::Client;
use inband::config::EnvMap;
use inband::hooks::{self, MailcheckState};
use inband::install;
use inband::opencode_cli;
use inband::service::{self, Started};
use inband::uninstall::UninstallOptions;
use inband::waiter::{self, ClaudeProcess};
use serde_json::Value;

/// The largest hook input. A hook JSON is small: a larger input is not one.
const MAX_STDIN: u64 = 1024 * 1024;

#[derive(Parser)]
#[command(
    name = "inband",
    version,
    about = "Local MCP message bus for coding agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum HookClient {
    Claude,
    /// Waits for mail, at the start of a Claude Code session.
    ClaudeWait,
    Codex,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon: the hook routes and the MCP endpoint.
    Daemon {
        #[arg(
            long,
            help = "Directory with config.json, tokens.env and bridge.db \
                    [default: $INBAND_HOME, else ~/.local/share/mcp-servers/inband]"
        )]
        dir: Option<PathBuf>,
    },
    /// Start the daemon in the background, with its output in daemon.log of its directory, and
    /// return. Does nothing when a daemon already listens on its port. The logon of Windows runs
    /// it.
    Start {
        #[arg(long, help = "The directory of the daemon [default: as for daemon]")]
        dir: Option<PathBuf>,
    },
    /// Run one hook of a client, with the hook JSON on stdin.
    Hook {
        #[arg(value_enum)]
        client: HookClient,
    },
    /// Run the stdio MCP server of a Claude Code session, or of a Codex process.
    Shim {
        #[arg(long, help = "Serve Codex: each tool call names its session")]
        codex: bool,
    },
    /// Install the daemon and connect the agent clients of this machine. Safe to run again.
    Install {
        #[arg(
            long,
            help = "This machine runs agents only: the daemon runs on another machine"
        )]
        client: bool,
        #[arg(
            long,
            help = "Do not install the service of the daemon (systemd, launchd or the Run key)"
        )]
        no_service: bool,
        #[arg(
            long,
            value_name = "PATH",
            help = "Use the binary at this absolute path where it is, for a package manager: \
                    no copy, no PATH change. A Homebrew binary is found without it"
        )]
        binary: Option<PathBuf>,
        #[arg(
            long,
            help = "Print one JSON event on each line: the state of each agent as it is done, \
                    then the result"
        )]
        json: bool,
        #[arg(
            long,
            value_name = "PATH",
            help = "Also write the JSON events to this file"
        )]
        events: Option<PathBuf>,
    },
    /// Print the agents that this machine has, as JSON.
    Agents,
    /// Remove what install added: the service, the hooks, the MCP servers, the commands and the
    /// binary. Your own settings stay. Safe to run again.
    Uninstall {
        #[arg(long, help = "Also remove the data: tokens, configuration, mail, logs")]
        purge: bool,
    },
    /// What the OpenCode plugin runs, for one session.
    Opencode {
        #[arg(long, help = "The OpenCode sessionID")]
        session: Option<String>,
        #[command(subcommand)]
        action: OpencodeAction,
    },
}

#[derive(Subcommand)]
enum OpencodeAction {
    /// Print the identity and protocol of the session.
    Context,
    /// Wait until the session must read its mail, and print the text for it. Prints nothing when the
    /// session is in no team. Ends when stdin closes.
    Wait {
        /// Leave the session to another process that waits for it.
        #[arg(long)]
        resumed: bool,
    },
    /// Run a team command: lead <team>, join <team> or solo.
    Team {
        command: String,
        #[arg(default_value = "")]
        arguments: String,
    },
    /// Call one tool, with its JSON arguments on stdin.
    Tool { name: String },
    /// Print the tool list, as JSON.
    Tools,
}

fn read_stdin() -> Result<String, String> {
    let mut text = String::new();
    std::io::stdin()
        .take(MAX_STDIN)
        .read_to_string(&mut text)
        .map_err(|error| format!("cannot read stdin: {error}"))?;
    Ok(text)
}

fn env() -> EnvMap {
    inband::platform::process_env()
}

/// Runs one hook with the hook JSON on stdin.
///
/// A hook never fails, because a broken InBand must never stop a session. Without output, a Claude
/// Code hook prints nothing and a Codex hook prints `{}`.
///
/// The `Stop` hook of Claude Code runs in the background and waits for mail, see [`claude_wait`].
async fn hook(client: HookClient) -> Result<ExitCode, String> {
    let payload: Value = serde_json::from_str(&read_stdin()?)
        .map_err(|error| format!("the hook input is not JSON: {error}"))?;
    if matches!(client, HookClient::ClaudeWait) {
        // The other starts have a wait, or are in no team yet.
        return if payload["source"] == "resume" {
            claude_wait(&payload, waiter::Kind::Resumed).await
        } else {
            Ok(ExitCode::SUCCESS)
        };
    }
    if matches!(client, HookClient::Claude) && payload["hook_event_name"] == "Stop" {
        return claude_wait(&payload, waiter::Kind::Used).await;
    }
    let (id, empty) = match client {
        HookClient::Claude | HookClient::ClaudeWait => ("claude", ""),
        HookClient::Codex => ("codex", "{}"),
    };
    let files = ClientDirs::from_env(&env());
    let output = match Client::from_env(id, env()) {
        Ok(daemon) => match client {
            HookClient::Claude | HookClient::ClaudeWait => {
                hooks::claude_hook(
                    &daemon,
                    &payload,
                    &MailcheckState::from_env(&env()),
                    files.as_ref(),
                    env().get("CLAUDE_PROJECT_DIR").map(String::as_str),
                )
                .await
            }
            HookClient::Codex => hooks::codex_hook(&daemon, &payload, files.as_ref()).await,
        },
        Err(error) => {
            eprintln!("inband: {error}");
            None
        }
    };
    match output {
        Some(output) => println!("{output}"),
        None if !empty.is_empty() => println!("{empty}"),
        None => {}
    }
    Ok(ExitCode::SUCCESS)
}

/// Waits for the mail of a Claude Code session. Claude Code wakes the session when a hook with
/// `asyncRewake` ends with code 2, and gives it the text of stderr.
async fn claude_wait(payload: &Value, kind: waiter::Kind) -> Result<ExitCode, String> {
    let env = env();
    let session = payload["session_id"].as_str().unwrap_or_default();
    let Some(process) = ClaudeProcess::find_soon(&env, session).await else {
        return Ok(ExitCode::SUCCESS);
    };
    let settle = if process.has_channel() {
        waiter::CHANNEL_SETTLE_SECONDS
    } else {
        waiter::SETTLE_SECONDS
    };
    let directory = hooks::mailbox_directory(
        env.get("CLAUDE_PROJECT_DIR").map(String::as_str),
        payload["cwd"].as_str().unwrap_or_default(),
    );
    let mailbox = hooks::claude_mailbox(directory, session);
    let daemon = Client::from_env("claude", env.clone()).map_err(|error| error.to_string())?;
    let wake = waiter::wait(&daemon, &mailbox, session, settle, kind, || {
        process.is_alive()
    })
    .await;
    let Some(wake) = wake else {
        return Ok(ExitCode::SUCCESS);
    };
    eprintln!("{}", wake.text);
    wake.delivered(&daemon, &mailbox, session).await;
    Ok(ExitCode::from(2))
}

/// Waits for the mail of an `OpenCode` session. The plugin keeps stdin open: it closes when
/// `OpenCode` ends.
async fn opencode_wait(daemon: &Client, session: &str, resumed: bool) -> Result<(), String> {
    let mailbox = opencode_cli::mailbox(session)?;
    let open = Arc::new(AtomicBool::new(true));
    let watched = Arc::clone(&open);
    // Not a task of the runtime: it would keep the process until stdin closes.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        watched.store(false, Ordering::Relaxed);
    });
    let kind = if resumed {
        waiter::Kind::Reserve
    } else {
        waiter::Kind::Used
    };
    let settle = waiter::SETTLE_SECONDS;
    let wake = waiter::wait(daemon, &mailbox, session, settle, kind, || {
        open.load(Ordering::Relaxed)
    })
    .await;
    if let Some(wake) = wake {
        println!("{}", wake.text);
        wake.delivered(daemon, &mailbox, session).await;
    }
    Ok(())
}

/// Runs one `inband opencode` action. A failed team command exits with code 1, so the plugin can
/// show the error.
async fn opencode(session: Option<&str>, action: OpencodeAction) -> Result<ExitCode, String> {
    if let OpencodeAction::Tools = action {
        let tools =
            serde_json::to_string(&inband::mcp::tool_list()).map_err(|error| error.to_string())?;
        println!("{tools}");
        return Ok(ExitCode::SUCCESS);
    }
    let daemon = Client::from_env("opencode", env()).map_err(|error| error.to_string())?;
    let session = session.ok_or("--session is required")?;
    let (text, failed) = match action {
        OpencodeAction::Tools => unreachable!("handled above"),
        OpencodeAction::Context => {
            let files = ClientDirs::from_env(&env());
            (
                opencode_cli::context(&daemon, session, files.as_ref()).await?,
                false,
            )
        }
        OpencodeAction::Wait { resumed } => {
            opencode_wait(&daemon, session, resumed).await?;
            return Ok(ExitCode::SUCCESS);
        }
        OpencodeAction::Team { command, arguments } => {
            match opencode_cli::team(&daemon, session, &command, &arguments).await {
                Ok(text) => (text, false),
                Err(error) => (format!("inband: {error}"), true),
            }
        }
        OpencodeAction::Tool { name } => {
            let arguments: Value = serde_json::from_str(&read_stdin()?)
                .map_err(|error| format!("the tool arguments are not JSON: {error}"))?;
            opencode_cli::tool(&daemon, session, &name, &arguments)
                .await
                .map_err(|error| error.to_string())?
        }
    };
    println!("{text}");
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// The options of `inband install`.
struct InstallArgs {
    client: bool,
    no_service: bool,
    binary: Option<PathBuf>,
    json: bool,
    events: Option<PathBuf>,
}

/// Returns what receives the events: stdout, the file, or both.
fn event_sink(json: bool, events: Option<&PathBuf>) -> Result<Option<EventSink>, String> {
    let file = events
        .map(std::fs::File::create)
        .transpose()
        .map_err(|error| format!("cannot write the events: {error}"))?;
    if !json && file.is_none() {
        return Ok(None);
    }
    Ok(Some(Box::new(move |event: &Value| {
        if json {
            println!("{event}");
        }
        if let Some(mut file) = file.as_ref() {
            // The install matters more than its events.
            let _ = writeln!(file, "{event}");
        }
    })))
}

/// Runs the installer, then prints what it did and what the user must still do.
async fn install(args: InstallArgs) -> Result<(), String> {
    let mut report = install::Report {
        events: event_sink(args.json, args.events.as_ref())?,
        ..install::Report::default()
    };
    let mut daemon = "skipped";
    let error = run_install(&args, &mut report, &mut daemon).await.err();
    if let Some(error) = &error {
        report.failures.push(error.clone());
    }
    let agents: Vec<Value> = report.agents.iter().map(AgentReport::json).collect();
    let result = serde_json::json!({
        "event": "result",
        "ok": report.failures.is_empty(),
        "version": env!("CARGO_PKG_VERSION"),
        "daemon": daemon,
        "agents": agents,
        "failures": report.failures,
    });
    if let Some(sink) = &report.events {
        sink(&result);
    }
    if !args.json {
        for line in &report.lines {
            println!("{line}");
        }
        if !report.todo.is_empty() {
            println!("\n== Still to do");
            for item in &report.todo {
                println!("  - {item}");
            }
        }
    }
    match (error, report.failures.len()) {
        (Some(error), _) => Err(error),
        (None, 0) => {
            if !args.json {
                println!("\nRestart your agents so they load InBand.");
            }
            Ok(())
        }
        (None, count) => Err(format!(
            "{count} step(s) failed: {}",
            report.failures.join("; ")
        )),
    }
}

async fn run_install(
    args: &InstallArgs,
    report: &mut install::Report,
    daemon: &mut &'static str,
) -> Result<(), String> {
    let env = env();
    let home = env
        .get("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or("no home directory: set HOME")?;
    let source_binary =
        std::env::current_exe().map_err(|error| format!("cannot find this binary: {error}"))?;
    let options = install::InstallOptions {
        home: home.clone(),
        source_binary,
        client_only: args.client,
        service: !args.no_service,
        env: env.clone(),
        manager: service::MANAGER,
        binary: args.binary.clone(),
    };
    let runner = install::SystemRunner::from_env(&env);
    install::install_into(&options, &runner, report).map_err(|error| error.to_string())?;
    if report.port.is_none() || args.no_service {
        return Ok(());
    }
    *daemon = "stopped";
    if report.port_taken || report.no_manager {
        // Another program holds the port, or nothing here starts the daemon: no answer to ask for.
        let line = format!(
            "the daemon does not run: start it with {} start",
            report.binary.display()
        );
        report
            .lines
            .push(format!("\n== Health check\n  FAILED: {line}"));
        report.failures.push(line);
        return Ok(());
    }
    let data = install::data_dir(&home, &env);
    let hint = service::health_hint(service::MANAGER, &report.binary, &data);
    report.lines.push("\n== Health check".to_owned());
    match health(&hint).await {
        Ok(line) => {
            *daemon = "running";
            report.lines.push(format!("  {line}"));
        }
        Err(line) => {
            report.lines.push(format!("  FAILED: {line}"));
            report.failures.push(line);
        }
    }
    Ok(())
}

/// Prints the agents of this machine.
fn agents() -> Result<(), String> {
    let env = env();
    let home = env
        .get("HOME")
        .filter(|home| !home.is_empty())
        .ok_or("no home directory: set HOME")?;
    let runner = install::SystemRunner::from_env(&env);
    println!(
        "{}",
        inband::agents::found(std::path::Path::new(home), &env, &runner)
    );
    Ok(())
}

/// Runs the uninstaller, then prints what it did.
fn uninstall(purge: bool) -> Result<(), String> {
    let env = env();
    let home = env
        .get("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or("no home directory: set HOME")?;
    let runner = install::SystemRunner::from_env(&env);
    let options = UninstallOptions {
        home,
        env,
        purge,
        current_exe: std::env::current_exe().ok(),
        manager: service::MANAGER,
    };
    let report = inband::uninstall::uninstall(&options, &runner);
    for line in &report.lines {
        println!("{line}");
    }
    if !report.todo.is_empty() {
        println!("\n== Still to do");
        for item in &report.todo {
            println!("  - {item}");
        }
    }
    match report.failures.len() {
        0 => {
            println!("\nInBand is removed. Restart your agents.");
            Ok(())
        }
        count => Err(format!(
            "{count} step(s) failed: {}",
            report.failures.join("; ")
        )),
    }
}

/// Starts the daemon in the background, see [`service::start`].
fn start(dir: Option<PathBuf>) -> Result<(), String> {
    let data = dir
        .or_else(|| inband::daemon::default_directory(&env()))
        .ok_or("no home directory: set HOME")?;
    let binary =
        std::env::current_exe().map_err(|error| format!("cannot find this binary: {error}"))?;
    match service::start(&binary, &data)
        .map_err(|error| format!("cannot start the daemon in {}: {error}", data.display()))?
    {
        Started::Spawned(id) => println!(
            "daemon started ({id}), its log is {}",
            data.join(service::DAEMON_LOG).display()
        ),
        Started::Running(port) => {
            println!(
                "a program already listens on 127.0.0.1:{port}, usually the daemon: nothing started"
            );
        }
    }
    Ok(())
}

/// Asks the new daemon for its health: 10 tries, 0.5 s apart. `hint` says where to look when it
/// does not answer. An answer of another version is an error: the daemon did not restart.
async fn health(hint: &str) -> Result<String, String> {
    let daemon = match Client::from_env("admin", env()) {
        Ok(daemon) => daemon,
        Err(error) => return Err(format!("cannot check the daemon: {error}")),
    };
    let mut other = None;
    for _ in 0..10 {
        if let Ok(reply) = daemon
            .request(
                reqwest::Method::GET,
                "/health",
                None,
                None,
                std::time::Duration::from_secs(2),
            )
            .await
            && reply["ok"] == true
        {
            match service::other_version(&reply) {
                None => return Ok("the daemon answers".to_owned()),
                Some(version) => other = Some(version),
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    match other {
        Some(version) => Err(format!(
            "the daemon that answers has another version ({version}): it did NOT restart. Look at: \
             {hint}"
        )),
        None => Err(format!("the daemon does not answer. Look at: {hint}")),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("inband: cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = match cli.command {
        Command::Daemon { dir } => runtime
            .block_on(inband::daemon::run(dir))
            .map(|()| ExitCode::SUCCESS)
            .map_err(|error| error.to_string()),
        Command::Hook { client } => runtime.block_on(hook(client)),
        Command::Start { dir } => start(dir).map(|()| ExitCode::SUCCESS),
        Command::Install {
            client,
            no_service,
            binary,
            json,
            events,
        } => runtime
            .block_on(install(InstallArgs {
                client,
                no_service,
                binary,
                json,
                events,
            }))
            .map(|()| ExitCode::SUCCESS),
        Command::Agents => agents().map(|()| ExitCode::SUCCESS),
        Command::Uninstall { purge } => uninstall(purge).map(|()| ExitCode::SUCCESS),
        Command::Shim { codex } => runtime
            .block_on(inband::shim::run(codex))
            .map(|()| ExitCode::SUCCESS),
        Command::Opencode { session, action } => {
            runtime.block_on(opencode(session.as_deref(), action))
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("inband: {error}");
            ExitCode::FAILURE
        }
    }
}
