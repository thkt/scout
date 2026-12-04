mod common;

#[path = "common/tests.rs"]
mod common_tests;

use common::parse_envelope;
use std::process::Output;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

fn run_scout_fetch(extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = common::scout_with_clean_env();
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd.args(["--json", "fetch", "http://example.com/"])
        .output()
        .expect("scout --json fetch failed to run")
}

fn assert_exits_with(
    output: &Output,
    expected_exit_code: i32,
    expected_error_code: &str,
    context: &str,
) -> serde_json::Value {
    assert_eq!(
        output.status.code(),
        Some(expected_exit_code),
        "{context} should exit {expected_exit_code}, got:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let value = parse_envelope(output, context);
    assert_eq!(
        value["error"]["code"], expected_error_code,
        "{context} should classify as {expected_error_code}, got: {value}"
    );
    value
}

fn assert_proxy_was_dialed_for_exit_code(connection_count: &AtomicUsize, context: &str) {
    common::assert_proxy_was_dialed(
        connection_count,
        context,
        "the exit code above did not travel through the proxy response path",
    );
}

#[test]
fn complete_and_partial_results_keep_the_body_on_stdout_in_both_formats() {
    let mislabeled = b"Primary source: It\x92s a fine day, isn\x92t it? \x93Quoted\x94 text.";
    for (body, expected_exit) in [
        (b"Primary source: clean text".as_slice(), 0),
        (mislabeled.as_slice(), 1),
    ] {
        for json in [false, true] {
            let Some((proxy, _, server)) =
                common::spawn_content_proxy(Some(b"text/plain; charset=utf-8"), body)
            else {
                return;
            };
            let mut command = common::scout_with_clean_env();
            command
                .env("HTTP_PROXY", proxy)
                .env("RUST_LOG", "off")
                .args(["fetch", "http://example.com/"]);
            if json {
                command.arg("--json");
            }
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(expected_exit), "{output:?}");
            server.join().unwrap();
            assert!(output.stderr.is_empty(), "{output:?}");
            if json {
                let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(envelope["degraded"], expected_exit == 1);
                assert!(
                    envelope["data"]["markdown"]
                        .as_str()
                        .unwrap()
                        .contains("Primary source:")
                );
                if expected_exit == 1 {
                    assert_eq!(
                        envelope["degraded_reasons"],
                        serde_json::json!(["DECODE_UNCERTAIN"])
                    );
                }
            } else {
                let markdown = String::from_utf8(output.stdout).unwrap();
                assert!(markdown.contains("Primary source:"));
                assert_eq!(
                    markdown.contains("> Note: Character encoding"),
                    expected_exit == 1
                );
            }
        }
    }
}

#[test]
fn missing_pdf_extractor_exits_74_with_an_io_error_on_stderr() {
    let pdf = include_bytes!("fixtures/japanese.pdf");
    let Some((proxy, _, server)) = common::spawn_content_proxy(Some(b"application/pdf"), pdf)
    else {
        return;
    };
    let empty_path = tempfile::tempdir().unwrap();
    let output = common::scout_with_clean_env()
        .env("PATH", empty_path.path())
        .env("HTTP_PROXY", proxy)
        .args(["--json", "fetch", "http://example.com/guide.pdf"])
        .output()
        .unwrap();
    let envelope = assert_exits_with(&output, 74, "IO_ERROR", "missing pdftotext");
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("pdftotext")
    );
    assert!(output.stdout.is_empty());
    server.join().unwrap();
}

#[test]
fn proxied_status_selects_exit_and_json_code() {
    for (status, exit, code) in [
        (404, 66, "NOT_FOUND"),
        (403, 64, "USAGE_ERROR"),
        (400, 65, "DATA_ERROR"),
        (503, 75, "TEMP_FAILURE"),
    ] {
        let Some((url, count, _handle)) =
            common::spawn_mock_proxy(status, Duration::ZERO, b"upstream response body")
        else {
            return;
        };
        let output = run_scout_fetch(&[("HTTP_PROXY", &url)]);
        let context = format!("proxy status {status}");
        assert_exits_with(&output, exit, code, &context);
        assert_proxy_was_dialed_for_exit_code(&count, &context);
    }
}

#[test]
fn proxy_response_slower_than_fetch_timeout_exits_124_timeout() {
    let Some((proxy_url, connection_count, _handle)) =
        common::spawn_mock_proxy(200, Duration::from_secs(2), b"too slow to matter")
    else {
        return;
    };

    let output = run_scout_fetch(&[
        ("HTTP_PROXY", &proxy_url),
        ("SCOUT_FETCH_TIMEOUT_SECS", "1"),
    ]);

    let envelope = assert_exits_with(
        &output,
        124,
        "TIMEOUT",
        "a proxy response slower than the fetch timeout",
    );
    assert_proxy_was_dialed_for_exit_code(&connection_count, "slow proxy response");

    let message = envelope["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("error.message should be a string, got: {envelope}"));
    assert_eq!(
        message.matches("timed out").count(),
        1,
        "error.message should state the timeout once, got: {message}"
    );
}

#[test]
fn non_http_proxy_response_exits_104_unknown() {
    let Some((proxy_url, connection_count, _handle)) = common::spawn_mock_proxy_raw_response(
        b"not an http response at all, just garbage bytes\r\n\r\n",
    ) else {
        return;
    };

    let output = run_scout_fetch(&[("HTTP_PROXY", &proxy_url)]);

    assert_exits_with(&output, 104, "UNKNOWN", "a non-HTTP proxy response");
    assert_proxy_was_dialed_for_exit_code(&connection_count, "non-HTTP proxy response");
}

#[test]
fn unparsable_http_proxy_value_exits_74_io_error() {
    let output = run_scout_fetch(&[("HTTP_PROXY", "not a url with spaces")]);

    assert_exits_with(
        &output,
        74,
        "IO_ERROR",
        "an HTTP_PROXY value reqwest::Proxy::all cannot parse",
    );
}

#[cfg(all(unix, feature = "js-rendering"))]
#[path = "exit_code_contract/browser_cleanup.rs"]
mod browser_cleanup;

#[test]
fn all_proxy_alone_routes_fetch_through_the_proxy() {
    let Some((proxy_url, connection_count, _handle)) =
        common::spawn_mock_proxy(404, Duration::ZERO, b"upstream response body")
    else {
        return;
    };

    let output = run_scout_fetch(&[("ALL_PROXY", &proxy_url), ("SCOUT_FETCH_TIMEOUT_SECS", "5")]);

    assert_exits_with(&output, 66, "NOT_FOUND", "ALL_PROXY alone");
    assert_proxy_was_dialed_for_exit_code(&connection_count, "ALL_PROXY alone");
}
