use super::*;

/// [T-F052][T-F053] The first browser URL wins, even after unrelated log lines.
#[tokio::test]
async fn stderr_selects_first_browser_url() {
    for url in [
        "ws://127.0.0.1:54321/devtools/browser/abc-123",
        "ws://localhost:1234/devtools/browser/xyz",
    ] {
        let stderr = format!(
            "[chromium] starting up\nrandom listening on something else\n\
             DevTools listening on {url}\nDevTools listening on ws://127.0.0.1:54321/devtools/browser/def-456\n"
        );
        assert_eq!(
            parse_ws_url_from_lines(stderr.as_bytes()).await.unwrap(),
            url
        );
    }
}

/// [T-F054][T-F055] EOF without a browser URL and a failed stderr read are distinct errors.
#[tokio::test]
async fn stderr_reports_why_discovery_ended() {
    let eof = "chromium exited before announcing DevTools URL";
    let cases: &[(&[u8], &str)] = &[
        (b"chromium crashed before opening port\n", eof),
        (
            b"DevTools listening on ws://127.0.0.1:9999/devtools/page/something\n",
            eof,
        ),
        (b"\xff\n", "stderr read:"),
    ];
    for &(stderr, message) in cases {
        let error = parse_ws_url_from_lines(stderr).await.unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
}
