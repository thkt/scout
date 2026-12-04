use super::*;

#[tokio::test]
async fn first_browser_url_in_stderr_wins_even_after_unrelated_lines() {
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

#[tokio::test]
async fn eof_without_a_browser_url_and_a_failed_stderr_read_are_distinct_errors() {
    let eof = "browser exited before announcing DevTools URL";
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

#[tokio::test]
async fn rightmost_announcement_and_first_terminal_line_determine_the_result() {
    let candidate = "ws://local/devtools/browser/x";
    let accepted = format!("noise listening on bad listening on {candidate}  \r\n");
    let rejected = format!("listening on {candidate} listening on bad\n");
    let leading_space = format!("listening on  {candidate}\n");
    let final_line = format!("listening on {candidate}");
    for (stderr, expected) in [
        ([accepted.as_bytes(), b"\xff"].concat(), Some(candidate)),
        (
            [rejected.as_bytes(), final_line.as_bytes()].concat(),
            Some(candidate),
        ),
        (rejected.into_bytes(), None),
        (leading_space.into_bytes(), None),
    ] {
        let result = parse_ws_url_from_lines(stderr.as_slice()).await;
        match expected {
            Some(url) => assert_eq!(result.unwrap(), url),
            None => assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("exited before announcing")
            ),
        }
    }
}

#[tokio::test]
async fn lightpanda_uses_the_announced_loopback_port_for_the_root_socket() {
    let log = |address: &str| {
        format!(
            r#"$time=1 $scope=note $level=note $msg="server running" address={address} max_connections=100"#
        )
    };
    for invalid in ["192.0.2.1:4321", "127.0.0.1:0", "127.0.0.1:broken"] {
        let lines = format!("{}\n{}\n", log(invalid), log("127.0.0.1:54321"));
        assert_eq!(
            parse_ws_url_from_lines(lines.as_bytes()).await.unwrap(),
            "ws://127.0.0.1:54321/"
        );
    }
}
