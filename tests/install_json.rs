//! The result of `inband install --json`, from the real program, in a temporary home.

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;

fn install(home: &Path, args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_inband"))
        .args(["install", "--json"])
        .args(args)
        .env_clear()
        .env("HOME", home)
        // No systemctl, and none of the real clients.
        .env("PATH", home.join("empty"))
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let result = text.lines().last().unwrap_or_default().to_owned();
    (output.status.code(), result)
}

/// A daemon that does not run is a failed install, unless the user asked for no service.
#[test]
fn a_daemon_that_does_not_run_is_a_failure() {
    let home = std::env::temp_dir().join(format!("inband-json-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("empty")).unwrap();

    let (code, result) = install(&home, &[]);
    assert_eq!(code, Some(1), "{result}");
    assert!(result.contains(r#""ok":false"#) && result.contains(r#""daemon":"stopped""#));
    assert!(result.contains("the daemon does not run"));

    let (code, result) = install(&home, &["--no-service"]);
    assert_eq!(code, Some(0), "{result}");
    assert!(result.contains(r#""ok":true"#) && result.contains(r#""daemon":"skipped""#));
    std::fs::remove_dir_all(&home).unwrap();
}
