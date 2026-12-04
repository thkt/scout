#![allow(
    dead_code,
    reason = "each test binary recompiles this module and uses only some of its helpers"
)]

use std::env;
use std::io::{Read, Write};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[path = "../../src/test_support/loopback.rs"]
mod loopback;

fn warn_loopback_skip(test_name: &str) {
    eprintln!("[network-guard] {test_name}: loopback bind unavailable, early return");
}

pub(crate) fn scout() -> Command {
    Command::new(env!("CARGO_BIN_EXE_scout"))
}

pub(crate) fn parse_envelope(output: &Output, context: &str) -> serde_json::Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stderr
        .lines()
        .find(|l| l.starts_with('{'))
        .unwrap_or_else(|| {
            panic!("{context} stderr should contain a JSON envelope line, got:\n{stderr}")
        });
    serde_json::from_str(line)
        .unwrap_or_else(|e| panic!("{context} envelope must be valid JSON ({e}): {line}"))
}

// why-not: joining the returned handle hangs, because the accept loop keeps serving retries until the process exits
pub(crate) fn spawn_mock_proxy(
    status: u16,
    delay: Duration,
    body: &[u8],
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<()>)> {
    let mut response = format!(
        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    serve_proxy("spawn_mock_proxy", response, delay, true)
}

pub(crate) fn spawn_content_proxy(
    content_type: Option<&[u8]>,
    body: &[u8],
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<()>)> {
    let mut response = b"HTTP/1.1 200 OK\r\n".to_vec();
    if let Some(content_type) = content_type {
        response.extend_from_slice(b"Content-Type: ");
        response.extend_from_slice(content_type);
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    response.extend_from_slice(body);
    serve_proxy("spawn_content_proxy", response, Duration::ZERO, false)
}

pub(crate) fn fetch_response(
    url: &str,
    content_type: Option<&[u8]>,
    body: &[u8],
    flags: &[&str],
) -> Option<Output> {
    let (proxy, connections, server) = spawn_content_proxy(content_type, body)?;
    let output = scout_with_clean_env()
        .env("HTTP_PROXY", proxy)
        .args(["fetch", url])
        .args(flags)
        .output()
        .expect("scout fetch should run");
    assert_eq!(connections.load(Ordering::SeqCst), 1, "{output:?}");
    server.join().expect("proxy should finish");
    Some(output)
}

pub(crate) fn spawn_mock_proxy_raw_response(
    raw_response: &[u8],
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<()>)> {
    serve_proxy(
        "spawn_mock_proxy_raw_response",
        raw_response.to_vec(),
        Duration::ZERO,
        false,
    )
}

fn serve_proxy(
    name: &str,
    response: Vec<u8>,
    delay: Duration,
    repeat: bool,
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<()>)> {
    let listener = loopback::bind_loopback(name)?;
    let addr = listener
        .local_addr()
        .expect("a bound listener reports its address");
    let count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&count);
    let handle = thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            counter.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0; 4096];
            let _ = stream.read(&mut buf);
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            let _ = stream.write_all(&response);
            if !repeat {
                break;
            }
        }
    });
    Some((format!("http://{addr}"), count, handle))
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
