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

pub(crate) fn real_resolver() -> Arc<dyn DnsResolver> {
    Arc::new(TokioDnsResolver)
}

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

pub(crate) fn no_redirect_client() -> Client {
    test_client_builder()
        .redirect(Policy::none())
        .build()
        .unwrap()
}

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

fn spawn_accept_loop<F>(
    test_name: &str,
    accept_count: usize,
    respond: F,
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<io::Result<()>>)>
where
    F: Fn(&mut TcpStream) -> io::Result<()> + Send + 'static,
{
    let listener = bind_loopback(test_name)?;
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
            let mut wait_for_request_bytes_before_replying = [0u8; 4096];
            let _ = stream.read(&mut wait_for_request_bytes_before_replying);
            if let Err(e) = respond(&mut stream) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    });
    Some((format!("http://{addr}"), counter, handle))
}

pub(crate) fn join_server_thread(handle: JoinHandle<io::Result<()>>) {
    join_server_thread_with_deadline(handle, Duration::from_secs(5));
}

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

pub(crate) fn spawn_mid_stream_drop_server(
    accept_count: usize,
) -> Option<(String, Arc<AtomicUsize>, JoinHandle<io::Result<()>>)> {
    spawn_accept_loop("spawn_mid_stream_drop_server", accept_count, |stream| {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nhello")
    })
}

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
    let this_file = crate_root.join("src").join("test_support.rs");
    occurrences.retain(|o| o.file != this_file);
    find_requirement_code_violations(&occurrences)
}

fn find_requirement_code_violations(occurrences: &[ScannedToken]) -> Vec<String> {
    occurrences
        .iter()
        .map(|occurrence| {
            format!(
                "{}: requirement code `{}` should not appear in src/tests; cite it outside src/tests instead",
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
            let not_preceded_by_a_letter = contents[..start]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphabetic());
            if digits_then_boundary && not_preceded_by_a_letter {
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

    #[tokio::test]
    async fn successful_loopback_bind_yields_a_mock_server_on_127_0_0_1() {
        let Some(server) = try_spawn_mock_server("normal_env").await else {
            return;
        };

        let uri = server.uri();
        assert!(
            uri.starts_with("http://127.0.0.1:"),
            "MockServer URI should be on loopback: {uri}"
        );
    }

    #[traced_test]
    #[tokio::test]
    async fn bind_failure_without_scout_network_tests_skips_and_warns_naming_the_test() {
        let bind_err = Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "mock bind failure",
        ));

        let result = loopback::guard_loopback_bind("permission_denied", bind_err, false);

        assert!(result.is_none(), "guard should return None on bind failure");
        assert!(logs_contain("permission_denied"));
    }

    #[tokio::test]
    #[should_panic(
        expected = "forced_panic: bind failed and SCOUT_NETWORK_TESTS is set: mock bind failure"
    )]
    async fn bind_failure_with_scout_network_tests_panics_naming_the_test() {
        let bind_err = Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "mock bind failure",
        ));

        let _result = loopback::guard_loopback_bind("forced_panic", bind_err, true);
    }

    #[test]
    fn accept_loop_keeps_accepting_after_a_failed_response_and_returns_the_first_error() {
        let accept_count = 3;
        let Some((addr, counter, handle)) = spawn_accept_loop(
            "accept_loop_keeps_accepting_after_a_failed_response_and_returns_the_first_error",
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

    #[test]
    fn requirement_codes_need_an_exact_prefix_and_three_digits_and_are_reported_with_their_file() {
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
