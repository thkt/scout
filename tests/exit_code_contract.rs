mod common;

#[path = "common/tests.rs"]
mod common_tests;

use common::assert_cli_failure;
use std::process::Command;
use std::time::Duration;

fn fetch_command() -> Command {
    let mut cmd = common::scout_with_clean_env();
    cmd.args(["--json", "fetch", "http://example.com/"]);
    cmd
}

#[test]
fn complete_and_partial_results_keep_the_body_on_stdout_in_both_formats() {
    let mislabeled = b"Primary source: It\x92s a fine day, isn\x92t it? \x93Quoted\x94 text.";
    for (body, expected_exit) in [
        (b"Primary source: clean text".as_slice(), 0),
        (mislabeled.as_slice(), 1),
    ] {
        for json in [false, true] {
            let mut cmd = common::scout_with_clean_env();
            cmd.env("RUST_LOG", "off")
                .args(["fetch", "http://example.com/"]);
            if json {
                cmd.arg("--json");
            }
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(b"text/plain; charset=utf-8"),
                body
            ));
            assert_eq!(output.status.code(), Some(expected_exit), "{output:?}");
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
    let empty_path = tempfile::tempdir().unwrap();
    let mut cmd = common::scout_with_clean_env();
    cmd.env("PATH", empty_path.path())
        .args(["--json", "fetch", "http://example.com/guide.pdf"]);
    let output = crate::loopback_or_return!(common::with_http_response(
        &mut cmd,
        Some(b"application/pdf"),
        pdf
    ));
    let envelope = assert_cli_failure(&output, 74, "IO_ERROR", "missing pdftotext");
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("pdftotext")
    );
}

#[test]
fn proxied_status_selects_exit_and_json_code() {
    for (key, timeout, status, exit, code) in [
        ("HTTP_PROXY", None, 404, 66, "NOT_FOUND"),
        ("HTTP_PROXY", None, 403, 64, "USAGE_ERROR"),
        ("HTTP_PROXY", None, 400, 65, "DATA_ERROR"),
        ("HTTP_PROXY", None, 503, 75, "TEMP_FAILURE"),
        ("ALL_PROXY", Some("5"), 404, 66, "NOT_FOUND"),
    ] {
        let mut cmd = fetch_command();
        if let Some(timeout) = timeout {
            cmd.env("SCOUT_FETCH_TIMEOUT_SECS", timeout);
        }
        let server =
            common::spawn_http_proxy(status, Duration::ZERO, None, b"upstream response body");
        let output = crate::loopback_or_return!(common::with_proxy(&mut cmd, key, server));
        assert_cli_failure(&output, exit, code, &format!("{key} status {status}"));
    }
}

#[test]
fn proxy_response_slower_than_fetch_timeout_exits_124_timeout() {
    let server = common::spawn_http_proxy(200, Duration::from_secs(2), None, b"too slow to matter");
    let output = crate::loopback_or_return!(common::with_proxy(
        fetch_command().env("SCOUT_FETCH_TIMEOUT_SECS", "1"),
        "HTTP_PROXY",
        server,
    ));
    let envelope = assert_cli_failure(&output, 124, "TIMEOUT", "slow proxy response");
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
    let server = common::spawn_mock_proxy_raw_response(
        b"not an http response at all, just garbage bytes\r\n\r\n",
    );
    let output = crate::loopback_or_return!(common::with_proxy(
        &mut fetch_command(),
        "HTTP_PROXY",
        server
    ));
    assert_cli_failure(&output, 104, "UNKNOWN", "a non-HTTP proxy response");
}

#[test]
fn unparsable_http_proxy_value_exits_74_io_error() {
    let output = fetch_command()
        .env("HTTP_PROXY", "not a url with spaces")
        .output()
        .unwrap();

    assert_cli_failure(
        &output,
        74,
        "IO_ERROR",
        "an HTTP_PROXY value reqwest::Proxy::all cannot parse",
    );
}

#[cfg(all(unix, feature = "js-rendering"))]
#[path = "exit_code_contract/browser_cleanup.rs"]
mod browser_cleanup;
