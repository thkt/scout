use super::*;
use std::time::Duration;

#[test]
fn proxied_status_selects_exit_and_json_code() {
    let statuses = [
        (404, 66, "NOT_FOUND"),
        (403, 64, "USAGE_ERROR"),
        (400, 65, "DATA_ERROR"),
        (503, 75, "TEMP_FAILURE"),
    ];
    for (key, timeout, cases) in [
        ("HTTP_PROXY", None, statuses.as_slice()),
        ("ALL_PROXY", Some("5"), &[(404, 66, "NOT_FOUND")]),
    ] {
        for &(status, exit, code) in cases {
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
}

#[test]
fn proxy_response_slower_than_fetch_timeout_exits_124_timeout() {
    let server = common::spawn_http_proxy(200, Duration::from_secs(2), None, b"too slow to matter");
    let output = crate::loopback_or_return!(common::with_proxy(
        fetch_command().env("SCOUT_FETCH_TIMEOUT_SECS", "1"),
        "HTTP_PROXY",
        server,
    ));
    let error = assert_cli_failure(&output, 124, "TIMEOUT", "slow proxy response");
    let message = error["message"]
        .as_str()
        .unwrap_or_else(|| panic!("error.message should be a string, got: {error}"));
    assert_eq!(
        message.matches("timed out").count(),
        1,
        "error.message should state the timeout once, got: {message}"
    );
}

#[test]
fn non_http_proxy_response_exits_104_unknown() {
    let output = crate::loopback_or_return!(common::with_raw_response(
        &mut fetch_command(),
        b"not an http response at all, just garbage bytes\r\n\r\n",
    ));
    assert_cli_failure(&output, 104, "UNKNOWN", "a non-HTTP proxy response");
}

#[test]
fn invalid_proxy_configuration_exits_74_io_error() {
    for proxy in ["not a url with spaces", "ftp://proxy.example"] {
        let output = fetch_command().env("HTTP_PROXY", proxy).output().unwrap();
        assert_cli_failure(&output, 74, "IO_ERROR", proxy);
    }
}

#[test]
fn refused_proxy_connection_reports_proxy_hint_without_credentials() {
    let listener = crate::loopback_or_return!(common::loopback::bind_loopback("refused_proxy"));
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let output = fetch_command()
        .env("HTTP_PROXY", format!("http://user:proxy-secret@{addr}"))
        .output()
        .unwrap();
    let error = assert_cli_failure(&output, 75, "TEMP_FAILURE", "refused proxy");
    assert_eq!(
        error["next_step"],
        "Check your proxy settings and connectivity"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("proxy-secret"));
}

#[test]
fn fetch_reports_server_retry_delays_with_or_without_evidence() {
    for (status, header, expected) in [
        (429, "60", Some(60)),
        (503, "120", Some(120)),
        (503, "Sun, 06 Nov 1994 08:49:37 GMT", Some(0)),
        (429, "invalid", None),
        (502, "60", None),
    ] {
        let raw =
            format!("HTTP/1.1 {status} Busy\r\nRetry-After: {header}\r\nContent-Length: 0\r\n\r\n");
        let hint = match expected {
            Some(seconds) => format!("Retry after {seconds} seconds"),
            None => "Retry after a short delay".to_owned(),
        };
        for evidence in [false, true] {
            let out = crate::loopback_or_return!(common::with_raw_response(
                fetch_command().args(evidence.then_some("--evidence")),
                raw.as_bytes()
            ));
            let err = assert_cli_failure(&out, 75, "TEMP_FAILURE", "retry");
            assert_eq!(err["next_step"], hint);
            if evidence {
                let attempt = &err["attempts"][0];
                assert_eq!(attempt["outcome"], "http_error");
                assert_eq!(
                    attempt
                        .get("retry_after_secs")
                        .and_then(serde_json::Value::as_u64),
                    expected
                );
            } else {
                assert!(err.get("attempts").is_none());
            }
        }
    }
}
