use super::*;

#[tokio::test]
async fn eof_without_a_browser_url_and_a_failed_stderr_read_are_distinct_errors() {
    let eof = "browser exited before announcing DevTools URL";
    let cases: &[(&[u8], &str)] = &[
        (b"lightpanda crashed before opening port\n", eof),
        (b"unknown argument: --block-urls\n", eof),
        (
            b"DevTools listening on ws://127.0.0.1:9999/devtools/page/something\n",
            eof,
        ),
        (b"\xff\n", "stderr read:"),
    ];
    for &(stderr, message) in cases {
        let error = parse_ws_url_from_lines(stderr).await.unwrap_err();
        let diagnostic = error.to_string();
        assert!(diagnostic.contains(message), "{error}");
        for hint in ["lightpanda version", "SCOUT_LIGHTPANDA", "1.0.11"] {
            assert_eq!(diagnostic.contains(hint), message == eof, "{error}");
        }
        assert!(!diagnostic.contains("--block-urls"));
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
