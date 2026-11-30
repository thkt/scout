//! Shared integration-test scaffolding. These binaries cannot use the private
//! `src/test_support.rs` module without exposing test helpers as public API.
//!
//! `mod common` recompiles this file for each binary, so helpers used only by
//! other binaries need the module-level dead-code suppression. Helper contract
//! tests in `common/tests.rs` are registered only by `exit_code_contract`.
#![allow(dead_code)]

use std::env;
use std::io::{Read, Write};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[path = "../../src/test_support/loopback.rs"]
mod loopback;

// Integration binaries install no tracing subscriber.
fn warn_loopback_skip(test_name: &str) {
    eprintln!("[network-guard] {test_name}: loopback bind unavailable, early return");
}

pub(crate) fn scout() -> Command {
    Command::new(env!("CARGO_BIN_EXE_scout"))
}

/// Find the JSON envelope among tracing lines sharing stderr.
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

/// Serve caller-supplied bytes after `delay`, counting each accepted connection.
/// Keep accepting so retries can re-dial; the reason phrase is always OK.
/// Returns None under the shared bind-skip policy. The loop has no normal exit,
/// so joining its handle would hang until process exit.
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

/// One-shot proxy writing response bytes verbatim, including framing or
/// malformed status lines. Returns None under the shared bind-skip policy.
/// Join only after a request; callers must not expect retries to be served.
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

/// Restore PATH for OS proxy lookup and forward coverage; other shell state stays cleared.
pub(crate) fn scout_with_clean_env() -> Command {
    let mut cmd = scout_with_env(&env::var("PATH").unwrap_or_default());
    forward_coverage_profile(&mut cmd);
    cmd
}

/// Forward coverage output across env_clear so instrumented child execution
/// is included. Also used by tests that do not restore PATH.
pub(crate) fn forward_coverage_profile(cmd: &mut Command) {
    set_coverage_profile(cmd, env::var("LLVM_PROFILE_FILE").ok().as_deref());
}

/// Take the value explicitly: unsafe_code forbids process-env mutation in tests.
pub(crate) fn set_coverage_profile(cmd: &mut Command, profile: Option<&str>) {
    if let Some(profile) = profile {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
}

/// Take PATH explicitly so tests need no forbidden process-env mutation.
/// `SCOUT_NO_KEYCHAIN` keeps a secret in the developer's macOS Keychain from
/// standing in for the cleared env var.
pub(crate) fn scout_with_env(path: &str) -> Command {
    let mut cmd = scout();
    cmd.env_clear()
        .env("PATH", path)
        .env("SCOUT_NO_KEYCHAIN", "1");
    cmd
}

/// Require a proxy dial so a DNS/SSRF short-circuit cannot satisfy an assertion
/// that is supposed to exercise HTTP response handling.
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
