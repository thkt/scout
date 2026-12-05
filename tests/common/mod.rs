#![allow(
    dead_code,
    reason = "each test binary recompiles this module and uses only some of its helpers"
)]

use std::env;
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;
use tokio::process::{Child, Command as AsyncCommand};

#[path = "../../src/test_support/loopback.rs"]
pub(crate) mod loopback;
use loopback::CountedServer;
pub(crate) use loopback::join_server_thread;

fn warn_loopback_skip(test_name: &str) {
    eprintln!("[network-guard] {test_name}: loopback bind unavailable, early return");
}

pub(crate) fn scout() -> Command {
    Command::new(env!("CARGO_BIN_EXE_scout"))
}

#[track_caller]
pub(crate) fn run(command: &mut Command, exit: i32) -> Output {
    let output = command.output().expect("run scout");
    assert_eq!(output.status.code(), Some(exit), "{command:?}: {output:?}");
    output
}

pub(crate) fn help_text(command: &mut Command) -> String {
    let output = run(command.arg("--help"), 0);
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).expect("UTF-8 help")
}

pub(crate) fn parse_envelope(stderr: &[u8], context: &str) -> serde_json::Value {
    let mut lines = stderr
        .split(|&byte| byte == b'\n')
        .filter(|line| line.starts_with(b"{"));
    let (Some(line), None) = (lines.next(), lines.next()) else {
        let log = String::from_utf8_lossy(stderr);
        panic!("{context}: expected exactly one JSON envelope: {log}");
    };
    serde_json::from_slice(line).unwrap_or_else(|e| {
        let diagnostic = String::from_utf8_lossy(line);
        panic!("{context} envelope must be valid JSON ({e}): {diagnostic}")
    })
}

#[track_caller]
pub(crate) fn assert_failure_status(output: &Output, exit: i32) {
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[track_caller]
pub(crate) fn assert_cli_failure(
    output: &Output,
    exit: i32,
    code: &str,
    context: &str,
) -> serde_json::Value {
    assert_failure_status(output, exit);
    let error = parse_envelope(&output.stderr, context)["error"].take();
    assert_eq!(error["code"], code, "{context}: {error}");
    error
}

#[track_caller]
pub(crate) fn assert_diagnostic(
    output: &Output,
    json: bool,
    exit: i32,
    code: &str,
    message: &str,
    hint: &str,
) {
    assert_failure_status(output, exit);
    if json {
        assert_eq!(
            parse_envelope(&output.stderr, message),
            serde_json::json!({"error": {
                "code": code, "message": message, "next_step": hint, "retryable": false
            }})
        );
    } else {
        let expected = format!("error: {message} — {hint}\n");
        assert!(output.stderr.ends_with(expected.as_bytes()), "{output:?}");
    }
}

pub(crate) fn spawn_piped(command: Command) -> Child {
    AsyncCommand::from(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn scout with piped I/O")
}

pub(crate) fn spawn_http_proxy(
    status: u16,
    delay: Duration,
    content_type: Option<&[u8]>,
    body: &[u8],
) -> Option<CountedServer> {
    let mut response = format!("HTTP/1.1 {status} OK\r\n").into_bytes();
    if let Some(content_type) = content_type {
        response.extend_from_slice(b"Content-Type: ");
        response.extend_from_slice(content_type);
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    response.extend_from_slice(body);
    serve_proxy("spawn_http_proxy", response, delay)
}

pub(crate) fn fetch(url: &str) -> Command {
    let mut cmd = scout_with_clean_env();
    cmd.args(["fetch", url]);
    cmd
}

#[track_caller]
pub(crate) fn fetch_markdown(
    output: Output,
    json: bool,
    url: &str,
    reason: Option<&str>,
) -> (String, String) {
    assert_eq!(
        output.status.code(),
        Some(i32::from(reason.is_some())),
        "{output:?}"
    );
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostics");
    if !json {
        return (stdout, stderr);
    }
    let envelope: serde_json::Value = serde_json::from_str(&stdout).expect("JSON envelope");
    assert_eq!(envelope["data"]["url"], url);
    assert_eq!(envelope["degraded"], reason.is_some());
    if let Some(reason) = reason {
        assert_eq!(envelope["degraded_reasons"], serde_json::json!([reason]));
    } else {
        assert_eq!(envelope["notes"], serde_json::json!([]));
        assert!(envelope.get("degraded_reasons").is_none(), "{envelope}");
    }
    let body = envelope["data"]["markdown"]
        .as_str()
        .expect("markdown body");
    (body.to_owned(), stderr)
}

pub(crate) fn with_http_response(
    command: &mut Command,
    content_type: Option<&[u8]>,
    body: &[u8],
) -> Option<Output> {
    with_proxy(
        command,
        "HTTP_PROXY",
        spawn_http_proxy(200, Duration::ZERO, content_type, body),
    )
}

pub(crate) fn with_proxy(
    command: &mut Command,
    key: &str,
    server: Option<CountedServer>,
) -> Option<Output> {
    let (proxy, connections, server) = server?;
    let output = command
        .env(key, proxy)
        .output()
        .expect("scout fetch should run");
    assert_eq!(connections.load(Ordering::SeqCst), 1, "{output:?}");
    join_server_thread(server);
    Some(output)
}

pub(crate) fn with_raw_response(command: &mut Command, response: &[u8]) -> Option<Output> {
    let server = serve_proxy("with_raw_response", response.to_vec(), Duration::ZERO);
    with_proxy(command, "HTTP_PROXY", server)
}

fn serve_proxy(name: &str, response: Vec<u8>, delay: Duration) -> Option<CountedServer> {
    loopback::spawn_accept_loop(name, 1, move |stream| {
        thread::sleep(delay);
        // why-not: propagating this write error fails the timeout tests, which close the connection first
        let _ = stream.write_all(&response);
        Ok(())
    })
}

pub(crate) fn scout_with_profile(profile: Option<&str>) -> Command {
    let mut cmd = scout();
    cmd.env_clear();
    if let Some(profile) = profile {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

pub(crate) fn scout_without_env() -> Command {
    scout_with_profile(env::var("LLVM_PROFILE_FILE").ok().as_deref())
}

pub(crate) fn scout_with_clean_env() -> Command {
    let mut cmd = scout_without_env();
    cmd.env("PATH", env::var("PATH").unwrap_or_default())
        .env("SCOUT_NO_KEYCHAIN", "1");
    cmd
}

pub(crate) fn assert_proxy_was_dialed(
    connection_count: &AtomicUsize,
    context: &str,
    consequence: &str,
) {
    assert!(
        connection_count.load(Ordering::SeqCst) >= 1,
        "{context}: no connection reached the mock proxy, so {consequence}"
    );
}
