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

/// A daemon that refuses the wait (another session has the mailbox, an older daemon) is not asked
/// again: the hook ends.
#[tokio::test]
async fn a_refusal_ends_the_wait() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    for (status, ends) in [
        ("403 Forbidden", true),
        ("404 Not Found", true),
        ("500 X", false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buffer = [0; 2048];
                let _ = stream.read(&mut buffer).await;
                let reply = format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\n\r\n{{}}");
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::new(&url, "claude", None).unwrap();
        let waited = tokio::time::timeout(
            Duration::from_secs(3),
            wait(
                &client,
                "claude-x-0001",
                SESSION,
                SETTLE_SECONDS,
                Kind::Used,
                || true,
            ),
        )
        .await;
        assert_eq!(waited.is_ok(), ends, "{status}");
    }
}
