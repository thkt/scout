use super::*;

#[test]
fn permalink_preserves_the_original_url_and_decodes_the_first_thread_timestamp() {
    for (origin, workspace, channel) in [
        ("https://myteam.slack.com", "myteam", "C0656BJSFL7"),
        ("https://team.slack.com", "team", "C123"),
        ("https://team.slack.com", "team", "C%2FD"),
        ("HTTPS://TEAM.slack.com:443", "team", "C%2FD"),
    ] {
        for (stamp, ts) in [
            ("1773819598273499", "1773819598.273499"),
            ("1234567890123456", "1234567890.123456"),
            ("1111111111222222", "1111111111.222222"),
            ("0000001", "0.000001"),
        ] {
            for (suffix, thread) in [
                ("", None),
                (
                    "?thread_ts=1234567890.123456&cid=C123",
                    Some("1234567890.123456"),
                ),
                ("?thread_ts=a%2Fb", Some("a/b")),
                ("?x=1&thread_ts=&thread_ts=later", Some("")),
            ] {
                let raw = format!("{origin}/archives/{channel}/p{stamp}{suffix}");
                let link = parse_slack_url(&raw).unwrap();
                assert_eq!(link.workspace(), workspace, "{raw}");
                assert_eq!(link.channel(), channel, "{raw}");
                assert_eq!(link.ts, ts, "{raw}");
                assert_eq!(link.thread_ts.as_deref(), thread, "{raw}");
                assert_eq!(link.raw_url, raw);
                assert_eq!(link.raw_url.as_ptr(), raw.as_ptr());
            }
        }
    }
}

#[test]
fn only_web_permalinks_route_to_slack() {
    for (scheme, expected) in [
        ("http", true),
        ("https", true),
        ("ftp", false),
        ("custom", false),
    ] {
        let url = format!("{scheme}://team.slack.com/archives/C1/p1000001");
        assert_eq!(parse_slack_url(&url).is_some(), expected, "{scheme}");
    }
    assert!(parse_slack_url("https://example.com/page").is_none());
}

#[test]
fn archive_path_requires_one_channel_and_at_least_seven_ascii_digits() {
    for path in [
        "messages/C/p1234567",
        "archives//p1234567",
        "archives/C/p12345",
        "archives/C/p123456",
        "archives/C/1234567",
        "archives/C/pabcdefgh",
        "archives/C/p1234567890abcdef",
        "archives/C/p12345678901234-6",
        "archives/C/p1234567/",
        "archives/C/p1234567/other",
        "archives/C/p１２３４５６７",
    ] {
        assert!(
            parse_slack_url(&format!("https://team.slack.com/{path}")).is_none(),
            "{path}"
        );
    }
}
