use super::*;

fn args(line: &str) -> Vec<String> {
    line.split('|').map(str::to_owned).collect()
}

#[test]
fn only_the_processes_of_an_agent_count() {
    for (agent, line) in [
        (Agent::Claude, r"C:\Users\a\.local\bin\claude.exe"),
        (Agent::Claude, "claude|--resume"),
        (
            Agent::Claude,
            r"C:\nodejs\node.exe|C:\npm\node_modules\@anthropic-ai\claude-code\cli.js",
        ),
        (Agent::Codex, r"C:\Program Files\Codex\Codex.exe"),
        (Agent::Opencode, "/usr/bin/opencode|serve"),
    ] {
        assert!(agent.is_process(&args(line)), "{line}");
    }
    for (agent, line) in [
        // The Claude desktop application.
        (
            Agent::Claude,
            r"C:\Users\a\AppData\Local\AnthropicClaude\app-1\claude.exe",
        ),
        (
            Agent::Claude,
            "/Applications/Claude.app/Contents/MacOS/Claude",
        ),
        (Agent::Claude, "vim|claude"),
        (Agent::Codex, "/bin/claude|codex"),
        (Agent::Codex, ""),
    ] {
        assert!(!agent.is_process(&args(line)), "{line}");
    }
    assert!(!Agent::Claude.is_process(&[]));
}

#[test]
fn the_version_of_opencode_is_read() {
    assert_eq!(opencode_major("opencode v2.4.2\n"), Some(2));
    assert_eq!(opencode_major("1.19.6"), Some(1));
    assert_eq!(opencode_major("no version"), None);
}

/// A hook of Codex that reached the daemon after the last change was accepted by the user.
#[test]
fn codex_is_ready_when_its_hook_ran() {
    let data = std::env::temp_dir().join(format!("inband-codex-ran-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let start = SystemTime::now() - std::time::Duration::from_mins(1);
    assert!(!codex_hook_ran_after(&data, start), "no database");
    {
        let mut db = crate::db::open(&data.join("bridge.db")).unwrap();
        assert!(!codex_hook_ran_after(&data, start), "no session");
        crate::codex_session::register(
            &mut db,
            "019f6767-789c-73b2-bc5c-ac8575f29efd",
            "/x",
            "active",
        )
        .unwrap();
    }
    assert!(codex_hook_ran_after(&data, start));
    // An older session that calls again is not a new hook that was accepted.
    let db = crate::db::open(&data.join("bridge.db")).unwrap();
    let hour_ago = crate::db::iso(SystemTime::now() - std::time::Duration::from_hours(1));
    db.execute("UPDATE codex_sessions SET registered_at = ?1", [hour_ago])
        .unwrap();
    drop(db);
    assert!(!codex_hook_ran_after(&data, start));
    let later = SystemTime::now() + std::time::Duration::from_mins(1);
    assert!(!codex_hook_ran_after(&data, later));
    std::fs::remove_dir_all(&data).unwrap();
}
