//! Shared test scaffolding and test-id conventions.
//!
//! Each test doc starts with `[T-<PREFIX><NNN>]`. Prefixes identify subjects;
//! numbers are unique within each prefix across files. DRs cite these IDs.
//! Cite other tests without brackets: brackets define an ID.
//!
//! Test docs name actual detection conditions and necessary fixture premises,
//! without repeating implementation rationale.
//!
//! A test whose prerequisite is a fixed property of the host, such as a
//! chromium binary, carries `#[ignore = "requires <prerequisite>"]`, so a host
//! without it counts the test as ignored instead of passing it silently. CI runs
//! these in the `Test (js-rendering)` step with `--run-ignored all` and in the
//! `Generate coverage` step with `-- --include-ignored`; without the latter the
//! chromium path drops out of the diff-cover gate.
//!
//! A prerequisite that depends on runtime host state, such as a loopback bind,
//! goes through `guard_loopback_bind` instead: it skips locally and panics when
//! `SCOUT_NETWORK_TESTS` is set, which CI does. Read those skips locally with
//! `cargo nextest run --success-output immediate`.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder};
use wiremock::{MockServer, ResponseTemplate};

use crate::fetch::{DnsResolver, TokioDnsResolver};

pub(crate) mod http_fixture;

/// System DNS resolver for tests that never reach a lookup, such as an
/// IP-literal host, a failure before the fetch, or proxied egress.
pub(crate) fn real_resolver() -> Arc<dyn DnsResolver> {
    Arc::new(TokioDnsResolver)
}

/// Ignores HTTP_PROXY / HTTPS_PROXY / ALL_PROXY so a request aimed at a local
/// mock never leaves for a proxy set in the environment running the suite.
#[expect(
    clippy::disallowed_methods,
    reason = "the one test-side constructor every other test client is built from"
)]
pub(crate) fn test_client_builder() -> ClientBuilder {
    Client::builder().no_proxy()
}

pub(crate) fn test_client() -> Client {
    test_client_builder()
        .build()
        .expect("a test client without a proxy builds")
}

/// Redirects are disabled; callers must bound requests that need a timeout.
pub(crate) fn no_redirect_client() -> Client {
    test_client_builder()
        .redirect(Policy::none())
        .build()
        .unwrap()
}

/// Reserve and synchronously close a loopback port before requesting it.
/// Returns None if the bind guard permits skipping; the closed port is not reserved.
pub(crate) async fn connection_refused_error(test_name: &str) -> Option<reqwest::Error> {
    let listener = bind_loopback(test_name)?;
    let addr = listener.local_addr().expect("local_addr");
    drop(listener);

    Some(
        test_client()
            .get(format!("http://{addr}/should-refuse"))
            .send()
            .await
            .expect_err("request to dead port should fail"),
    )
}

/// Mounts the minimal users.info response accepted by UserBody/UserDetail.
pub(crate) async fn mount_users_info_resolving(server: &MockServer) {
    mount_get(
        server,
        "/users.info",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ok": true,
            "user": {"real_name": "Someone"}
        })),
    )
    .await;
}

/// GET/path responder; keep query matching and call-count assertions at call sites.
pub(crate) async fn mount_get(server: &MockServer, path: &str, template: ResponseTemplate) {
    use wiremock::Mock;
    use wiremock::matchers::{method, path as path_matcher};

    Mock::given(method("GET"))
        .and(path_matcher(path))
        .respond_with(template)
        .mount(server)
        .await;
}

mod loopback;
use loopback::bind_loopback;

fn warn_loopback_skip(test_name: &str) {
    tracing::warn!("[network-guard] {test_name}: loopback bind unavailable, early return");
}

pub(crate) async fn try_spawn_mock_server(test_name: &str) -> Option<MockServer> {
    let listener = bind_loopback(test_name)?;
    Some(MockServer::builder().listener(listener).start().await)
}

/// Accepts and counts every requested connection even if responses fail,
/// then returns the first response error.
fn spawn_accept_loop<F>(
    test_name: &str,
    accept_count: usize,
    respond: F,
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<io::Result<()>>)>
where
    F: Fn(&mut TcpStream) -> io::Result<()> + Send + 'static,
{
    let listener = bind_loopback(test_name)?;
    // Address lookup failure must not skip a scenario after a successful bind.
    let addr = listener
        .local_addr()
        .expect("a bound listener reports its address");
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = Arc::clone(&counter);
    let handle = thread::spawn(move || -> io::Result<()> {
        let mut first_err = None;
        for _ in 0..accept_count {
            let (mut stream, _) = listener.accept()?;
            counter_clone.fetch_add(1, Ordering::SeqCst);
            // Read once to wait for request data before replying; unread bytes may remain.
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            if let Err(e) = respond(&mut stream) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    });
    Some((format!("http://{addr}"), counter, handle))
}

/// Joins within 5s and surfaces thread/response failures before nextest
/// reaches its 120s slow timeout.
pub(crate) fn join_server_thread(handle: JoinHandle<io::Result<()>>) {
    join_server_thread_with_deadline(handle, Duration::from_secs(5));
}

/// Drops an unfinished handle at the deadline; joining it would block again.
fn join_server_thread_with_deadline(handle: JoinHandle<io::Result<()>>, deadline: Duration) {
    let started = Instant::now();
    while !handle.is_finished() {
        if started.elapsed() >= deadline {
            drop(handle);
            panic!(
                "server thread did not finish within {deadline:?}; likely cause: \
                 accept_count exceeds the number of client connections, so the \
                 thread blocks in listener.accept()"
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
    handle
        .join()
        .expect("server thread should not panic")
        .expect("server thread should not fail while writing the response");
}

/// Sends only `hello` despite Content-Length: 1000, producing a truncated body.
/// `accept_count` must match client connections or accept blocks until the
/// bounded join fails. Bind failure uses the SCOUT_NETWORK_TESTS guard.
pub(crate) fn spawn_mid_stream_drop_server(
    accept_count: usize,
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<io::Result<()>>)> {
    spawn_accept_loop("spawn_mid_stream_drop_server", accept_count, |stream| {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nhello")
    })
}

/// Sends a close-delimited body without Content-Length or Transfer-Encoding,
/// exercising the streaming body cap. Bind failure uses the network guard.
pub(crate) fn spawn_close_delimited_body_server(
    body_size: usize,
) -> Option<(String, JoinHandle<io::Result<()>>)> {
    let (addr, _counter, handle) =
        spawn_accept_loop("spawn_close_delimited_body_server", 1, move |stream| {
            stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")?;
            stream.write_all(&vec![b'x'; body_size])
        })?;
    Some((addr, handle))
}

/// Declares `declared_len` then closes without body bytes, distinguishing
/// oversized-header rejection from a body decode error. Uses the network guard.
pub(crate) fn spawn_declared_length_no_body_server(
    declared_len: usize,
) -> Option<(String, JoinHandle<io::Result<()>>)> {
    let (addr, _counter, handle) =
        spawn_accept_loop("spawn_declared_length_no_body_server", 1, move |stream| {
            stream.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Length: {declared_len}\r\n\r\n").as_bytes(),
            )
        })?;
    Some((addr, handle))
}

/// Returns the supplied HTML with Content-Length for one forward-proxy request.
/// Bind failure uses the SCOUT_NETWORK_TESTS guard.
pub(crate) fn spawn_forward_proxy(body: &str) -> Option<(String, JoinHandle<io::Result<()>>)> {
    let body = body.to_owned();
    let (addr, _counter, handle) = spawn_accept_loop("spawn_forward_proxy", 1, move |stream| {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes())
    })?;
    Some((addr, handle))
}

struct ScannedToken {
    file: PathBuf,
    token: String,
}

/// Preserve cited legacy T-201 IDs (DR-0021/DR-0012). This closed allowlist
/// does not admit new digit-leading IDs.
const DIGIT_LEADING_ALLOWLIST: &[&str] = &[
    "201-1", "201-2", "201-3", "201-4", "201-5", "201-6", "201-8", "201-9", "201-10", "201-11",
    "201-12", "201-13", "201-14", "201-15", "201-16",
];

fn scan_test_id_violations() -> Vec<String> {
    let crate_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut occurrences = Vec::new();
    for dir in ["src", "tests"] {
        collect_occurrences(
            &crate_root.join(dir),
            extract_bracketed_test_ids,
            &mut occurrences,
        );
    }
    find_test_id_violations(&occurrences)
}

/// Scans src/tests only; requirement citations remain allowed in docs (DR-0013).
fn scan_requirement_code_violations() -> Vec<String> {
    let crate_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut occurrences = Vec::new();
    for dir in ["src", "tests"] {
        collect_occurrences(
            &crate_root.join(dir),
            extract_requirement_codes,
            &mut occurrences,
        );
    }
    // Exempt only this exact file, which supplies requirement-code fixtures.
    // A suffix match would also exempt unrelated nested test_support.rs files.
    let this_file = crate_root.join("src").join("test_support.rs");
    occurrences.retain(|o| o.file != this_file);
    find_requirement_code_violations(&occurrences)
}

fn find_test_id_violations(occurrences: &[ScannedToken]) -> Vec<String> {
    let mut violations = Vec::new();
    let mut first_seen: HashMap<&str, &Path> = HashMap::new();

    for occurrence in occurrences {
        let id = occurrence.token.as_str();
        let file = occurrence.file.display();

        if id.starts_with(|c: char| c.is_ascii_digit()) && !DIGIT_LEADING_ALLOWLIST.contains(&id) {
            violations.push(format!("{file}: test id [T-{id}] starts with a digit"));
        }

        match first_seen.get(id) {
            Some(first_file) => violations.push(format!(
                "{file}: duplicate test id [T-{id}], already defined in {}",
                first_file.display()
            )),
            None => {
                first_seen.insert(id, &occurrence.file);
            }
        }
    }

    violations
}

fn find_requirement_code_violations(occurrences: &[ScannedToken]) -> Vec<String> {
    occurrences
        .iter()
        .map(|occurrence| {
            format!(
                "{}: requirement code `{}` should not appear in src/tests; cite it from docs/ instead (see ADR-0013)",
                occurrence.file.display(),
                occurrence.token
            )
        })
        .collect()
}

fn collect_occurrences(
    dir: &Path,
    extract: fn(&str) -> Vec<String>,
    occurrences: &mut Vec<ScannedToken>,
) {
    let entries = fs::read_dir(dir).expect("the scan must read every directory it visits");

    for entry in entries {
        let path = entry
            .expect("the scan must read every directory entry")
            .path();
        if path.is_dir() {
            collect_occurrences(&path, extract, occurrences);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let contents =
                fs::read_to_string(&path).expect("the scan must read every .rs file it finds");
            for token in extract(&contents) {
                occurrences.push(ScannedToken {
                    file: path.clone(),
                    token,
                });
            }
        }
    }
}

/// Extracts bracketed IDs containing ASCII letters, digits or hyphens.
/// The convention placeholder is not an ID.
fn extract_bracketed_test_ids(contents: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut offset = 0;

    while let Some(rel_open) = contents[offset..].find("[T-") {
        let after_prefix = &contents[offset + rel_open + "[T-".len()..];
        let id_len = after_prefix
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(after_prefix.len());
        if id_len > 0 && after_prefix[id_len..].starts_with(']') {
            ids.push(after_prefix[..id_len].to_owned());
        }
        offset += rel_open + "[T-".len();
    }

    ids
}

/// Match bare FR/BR/NFR prefixes with exactly three ASCII digits, with no
/// preceding ASCII letter or following digit; backticks are not required.
fn extract_requirement_codes(contents: &str) -> Vec<String> {
    const PREFIXES: [&str; 3] = ["NFR-", "FR-", "BR-"];
    let mut codes = Vec::new();

    for prefix in PREFIXES {
        let mut offset = 0;
        while let Some(rel) = contents[offset..].find(prefix) {
            let start = offset + rel;
            let after = &contents[start + prefix.len()..];
            let digits_then_boundary = after.len() >= 3
                && after.as_bytes()[..3].iter().all(u8::is_ascii_digit)
                && after[3..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_digit());
            // Reject letter-preceded hits, including FR inside NFR.
            let standalone = contents[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphabetic());
            if digits_then_boundary && standalone {
                codes.push(format!("{prefix}{}", &after[..3]));
            }
            offset = start + prefix.len();
        }
    }

    codes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use tracing_test::traced_test;

    /// [T-SUP017] A loopback bind that succeeds yields a MockServer whose URI
    /// is on 127.0.0.1.
    #[tokio::test]
    async fn try_spawn_mock_server_returns_some_in_normal_env() {
        let Some(server) = try_spawn_mock_server("normal_env").await else {
            return;
        };

        let uri = server.uri();
        assert!(
            uri.starts_with("http://127.0.0.1:"),
            "MockServer URI should be on loopback: {uri}"
        );
    }

    /// [T-C028] [T-SUP018] A bind failure without SCOUT_NETWORK_TESTS returns None and
    /// logs a warning naming the test.
    #[traced_test]
    #[tokio::test]
    async fn bind_failure_without_force_returns_none_and_warns() {
        let bind_err = Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "mock bind failure",
        ));

        let result = loopback::guard_loopback_bind("permission_denied", bind_err, false);

        assert!(result.is_none(), "guard should return None on bind failure");
        assert!(logs_contain("permission_denied"));
    }

    /// [T-C047] [T-SUP019] A bind failure with SCOUT_NETWORK_TESTS set panics with a
    /// message naming the test.
    #[tokio::test]
    #[should_panic(
        expected = "forced_panic: bind failed and SCOUT_NETWORK_TESTS is set: mock bind failure"
    )]
    async fn bind_failure_with_force_panics() {
        let bind_err = Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "mock bind failure",
        ));

        let _result = loopback::guard_loopback_bind("forced_panic", bind_err, true);
    }

    /// [T-SUP001] [T-SUP002] The accept loop continues past a connection whose respond closure
    /// returned Err, and the counter reaches accept_count
    #[test]
    fn accept_loop_continues_past_respond_err_until_accept_count() {
        let accept_count = 3;
        let Some((addr, counter, handle)) = spawn_accept_loop(
            "accept_loop_continues_past_respond_err_until_accept_count",
            accept_count,
            |_stream: &mut TcpStream| -> io::Result<()> { Err(io::Error::other("respond failed")) },
        ) else {
            return;
        };

        let host = addr
            .strip_prefix("http://")
            .expect("spawn_accept_loop should return an http:// URL");
        for _ in 0..accept_count {
            let _ = TcpStream::connect(host);
        }

        let error = handle
            .join()
            .expect("server thread should not panic")
            .unwrap_err();
        assert_eq!(error.to_string(), "respond failed");
        assert_eq!(
            counter.load(Ordering::SeqCst),
            accept_count,
            "accept loop should keep accepting connections after a respond error"
        );
    }

    /// [T-SUP003] Too few client connections cause a bounded join panic naming accept_count.
    /// The blocked thread is detached and may be reported as leaky by nextest.
    #[test]
    #[should_panic(expected = "accept_count")]
    fn accept_count_exceeding_client_connections_panics_naming_accept_count_after_deadline() {
        let Some((addr, _counter, handle)) = spawn_accept_loop(
            "accept_count_exceeding_client_connections_panics_naming_accept_count_after_deadline",
            2,
            |_stream: &mut TcpStream| -> io::Result<()> { Ok(()) },
        ) else {
            return;
        };

        let host = addr
            .strip_prefix("http://")
            .expect("spawn_accept_loop should return an http:// URL");
        let _ = TcpStream::connect(host);

        join_server_thread_with_deadline(handle, Duration::from_millis(200));
    }

    /// [T-SUP004] A successful thread joins within 500ms against a 5s deadline.
    /// Direct thread creation avoids an unrelated loopback dependency.
    #[test]
    fn finished_server_thread_returns_before_deadline_elapses() {
        let handle = thread::spawn(|| -> io::Result<()> { Ok(()) });

        let deadline = Duration::from_secs(5);
        let started = Instant::now();
        join_server_thread_with_deadline(handle, deadline);

        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "a finished server thread should join immediately, not wait out the {deadline:?} deadline; took {elapsed:?}"
        );
    }

    /// [T-SUP005] Thread error retains its diagnostic and panics within 500ms.
    #[test]
    fn server_thread_err_panics_with_existing_message_before_deadline() {
        let handle =
            thread::spawn(|| -> io::Result<()> { Err(io::Error::other("respond failed")) });

        let deadline = Duration::from_secs(5);
        let started = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            join_server_thread_with_deadline(handle, deadline);
        }));
        let elapsed = started.elapsed();

        let panic_payload = result.expect_err("respond Err should panic, not return Ok");
        // Result::expect produces a formatted String panic payload.
        let message = panic_payload
            .downcast_ref::<String>()
            .expect("expect's panic payload is a formatted String");
        assert!(
            message.contains("server thread should not fail while writing the response"),
            "panic message should keep the existing respond-Err diagnostic, got: {message}"
        );
        assert!(
            elapsed < Duration::from_millis(500),
            "respond-Err panic should fire immediately, not wait out the {deadline:?} deadline; took {elapsed:?}"
        );
    }

    /// [T-SUP006] [T-SUP007] [T-SUP008] [T-SUP010] [T-SUP011] [T-SUP012]
    #[test]
    fn test_id_diagnostics() {
        let launch = "src/fetch/cdp/launch/cdp_launch_tests.rs";
        let proxy = "src/fetch/cdp/proxy/proxy_tests.rs";
        for (id, files, message) in [
            (
                "042ABC",
                &["fake/digit_leading_tests.rs"][..],
                Some("fake/digit_leading_tests.rs: test id [T-{id}] starts with a digit"),
            ),
            ("201-8", &[launch], None),
            (
                "FS022",
                &["fake/a_tests.rs", "fake/b_tests.rs"],
                Some(
                    "fake/b_tests.rs: duplicate test id [T-{id}], already defined in fake/a_tests.rs",
                ),
            ),
            (
                "SLC016",
                &["fake/a_tests.rs", "fake/a_tests.rs"],
                Some(
                    "fake/a_tests.rs: duplicate test id [T-{id}], already defined in fake/a_tests.rs",
                ),
            ),
            ("201-1", &[proxy], None),
            (
                "201-17",
                &[proxy],
                Some("src/fetch/cdp/proxy/proxy_tests.rs: test id [T-{id}] starts with a digit"),
            ),
        ] {
            let occurrences: Vec<_> = files
                .iter()
                .map(|file| ScannedToken {
                    file: PathBuf::from(file),
                    token: id.to_owned(),
                })
                .collect();
            assert_eq!(
                find_test_id_violations(&occurrences),
                message.map(|text| text.replace("{id}", id)).as_slice(),
                "{id}"
            );
        }
    }

    /// [T-SUP009] Scanning the real `src/` and `tests/` finds no test-id
    /// violations. The scan of `src/` must find this test's own ID, so a
    /// scanner that reads nothing cannot pass.
    #[test]
    fn scanning_src_and_tests_finds_no_violations() {
        let mut occurrences = Vec::new();
        collect_occurrences(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
            extract_bracketed_test_ids,
            &mut occurrences,
        );
        assert!(
            occurrences.iter().any(|o| o.token == "SUP009"),
            "the scan of src/ must find T-SUP009 in this file"
        );

        let violations = scan_test_id_violations();

        assert!(
            violations.is_empty(),
            "src/ and tests/ should carry no test-id violations, got: {violations:?}"
        );
    }

    /// [T-SUP013] Real extraction respects prefix/digit boundaries and reports file + code.
    #[test]
    fn requirement_code_boundaries_and_diagnostics() {
        for (input, expected) in [
            (
                "// FR-018, BR-001; NFR-123",
                vec!["BR-001", "FR-018", "NFR-123"],
            ),
            ("FR-018", vec!["FR-018"]),
            ("BR-001", vec!["BR-001"]),
            ("NFR-123", vec!["NFR-123"]),
            ("// XFR-018 XBR-001 XNFR-123", vec![]),
            ("// FR-01 BR-00 NFR-12", vec![]),
            ("// FR-0180 BR-0012 NFR-1234", vec![]),
            ("// no requirement code", vec![]),
            ("", vec![]),
        ] {
            let mut codes = extract_requirement_codes(input);
            codes.sort();
            assert_eq!(codes, expected, "extraction boundary for {input:?}");
            let occurrences: Vec<_> = codes
                .into_iter()
                .map(|token| ScannedToken {
                    file: PathBuf::from("fake/req_code_tests.rs"),
                    token,
                })
                .collect();
            let violations = find_requirement_code_violations(&occurrences);
            assert_eq!(violations.len(), expected.len(), "{input:?}");
            for (violation, code) in violations.iter().zip(expected) {
                assert!(
                    violation.contains("fake/req_code_tests.rs") && violation.contains(code),
                    "violation must identify file and code: {violation}"
                );
            }
        }
    }

    /// [T-SUP016] Scanning the real `src/` and `tests/` finds no requirement-code violations
    #[test]
    fn scanning_src_and_tests_finds_no_requirement_code_violations() {
        let violations = scan_requirement_code_violations();

        assert!(
            violations.is_empty(),
            "src/ and tests/ should carry no requirement-code violations, got: {violations:?}"
        );
    }
}

#[cfg(feature = "js-rendering")]
pub(crate) mod browser_fixture;

#[cfg(feature = "js-rendering")]
mod browser_fixture_tests;
