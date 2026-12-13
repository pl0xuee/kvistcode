//! The hooks Claude agents run point at the binary that started them, so `kvistcode-server`
//! must answer `filter-output` and `helper-model` like the desktop app does (1.1.0 didn't: every
//! shell command of a server agent ended in a hook error and every helper launch was refused).
//! No data folder, secrets or network: the hooks only read stdin.

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn hook(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kvistcode-server"))
        .args(args)
        .env("KVISTCODE_SECRETS", "memory")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn filter_output_is_a_hook_not_an_unknown_option() {
    let out = hook(
        &["filter-output"],
        r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls"},"tool_response":{"stdout":"a\n"}}"#,
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
}

#[test]
fn helper_model_holds_a_helper_to_the_model() {
    let out = hook(
        &["helper-model", "sonnet", ""],
        r#"{"hook_event_name":"PreToolUse","tool_name":"Agent","tool_input":{"prompt":"x","model":"opus"}}"#,
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let reply = String::from_utf8_lossy(&out.stdout);
    assert!(reply.contains("sonnet"), "{reply}");
}
