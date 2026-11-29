use super::*;

const SESSION: &str = "019f6767-789c-73b2-bc5c-ac8575f29efd";

#[test]
fn the_channel_flag_is_found() {
    let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert!(is_channel(&args(
        "claude --dangerously-load-development-channels server:inband"
    )));
    assert!(is_channel(&args(
        "claude --dangerously-load-development-channels=server:inband"
    )));
    assert!(!is_channel(&args("claude --channels plugin:x@y")));
}

/// `/clear` gives the process another session, and the end of the process removes its file.
#[test]
fn a_process_is_alive_while_it_has_its_session() {
    let home = std::env::temp_dir().join(format!("inband-waiter-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let sessions = home.join(".claude").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let env: EnvMap = [("HOME".to_owned(), home.display().to_string())].into();
    assert_eq!(ClaudeProcess::find(&env, SESSION), None);

    let file = sessions.join(format!("{}.json", std::process::id()));
    let write = |session: &str| {
        std::fs::write(&file, format!("{{\"sessionId\": \"{session}\"}}")).unwrap();
    };
    write(SESSION);
    std::fs::write(sessions.join("1.0abc.key"), "x").unwrap();
    let process = ClaudeProcess::find(&env, SESSION).unwrap();
    assert!(process.is_alive() && !process.has_channel());
    write("other");
    assert!(!process.is_alive());
    write(SESSION);
    std::fs::remove_file(&file).unwrap();
    assert!(!process.is_alive());
    // The file of a process that crashed stays.
    std::fs::write(
        sessions.join("4294967294.json"),
        format!("{{\"sessionId\": \"{SESSION}\"}}"),
    )
    .unwrap();
    assert_eq!(ClaudeProcess::find(&env, SESSION), None);
    std::fs::remove_dir_all(&home).unwrap();
}
