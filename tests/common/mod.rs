#![allow(
    dead_code,
    reason = "each test binary recompiles this module and uses only some of its helpers"
)]

use std::env;
use std::io::Write;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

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

pub(crate) fn parse_envelope(output: &Output, context: &str) -> serde_json::Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut envelopes = stderr.lines().filter(|line| line.starts_with('{'));
    let line = envelopes
        .next()
        .unwrap_or_else(|| panic!("{context}: missing envelope: {stderr}"));
    assert!(
        envelopes.next().is_none(),
        "{context}: multiple envelopes: {stderr}"
    );
    serde_json::from_str(line)
        .unwrap_or_else(|e| panic!("{context} envelope must be valid JSON ({e}): {line}"))
}

#[track_caller]
pub(crate) fn assert_cli_failure(
    output: &Output,
    exit: i32,
    code: &str,
    context: &str,
) -> serde_json::Value {
    assert_eq!(output.status.code(), Some(exit), "{context}: {output:?}");
    assert!(output.stdout.is_empty(), "{context}: {output:?}");
    let envelope = parse_envelope(output, context);
    assert_eq!(envelope["error"]["code"], code, "{context}: {envelope}");
    envelope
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

pub(crate) fn fetch_response(
    url: &str,
    content_type: Option<&[u8]>,
    body: &[u8],
    flags: &[&str],
) -> Option<Output> {
    with_http_response(
        scout_with_clean_env().args(["fetch", url]).args(flags),
        content_type,
        body,
    )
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

pub(crate) fn spawn_mock_proxy_raw_response(raw_response: &[u8]) -> Option<CountedServer> {
    serve_proxy(
        "spawn_mock_proxy_raw_response",
        raw_response.to_vec(),
        Duration::ZERO,
    )
}

fn serve_proxy(name: &str, response: Vec<u8>, delay: Duration) -> Option<CountedServer> {
    loopback::spawn_accept_loop(name, 1, move |stream| {
        thread::sleep(delay);
        // Timeout tests intentionally close the connection before we write.
        let _ = stream.write_all(&response);
        Ok(())
    })
}

pub(crate) fn scout_with_clean_env() -> Command {
    let mut cmd = scout_with_env(&env::var("PATH").unwrap_or_default());
    forward_coverage_profile(&mut cmd);
    cmd
}

pub(crate) fn forward_coverage_profile(cmd: &mut Command) {
    set_coverage_profile(cmd, env::var("LLVM_PROFILE_FILE").ok().as_deref());
}

pub(crate) fn set_coverage_profile(cmd: &mut Command, profile: Option<&str>) {
    if let Some(profile) = profile {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
}

pub(crate) fn scout_with_env(path: &str) -> Command {
    let mut cmd = scout();
    cmd.env_clear()
        .env("PATH", path)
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
