use super::*;

#[test]
fn standard_archive_permalink_parses_channel_and_ts() {
    let url = "https://myteam.slack.com/archives/C0656BJSFL7/p1773819598273499";
    let parsed = parse_slack_url(url).unwrap();
    assert_eq!(parsed.workspace, "myteam");
    assert_eq!(parsed.channel, "C0656BJSFL7");
    assert_eq!(parsed.ts, "1773819598.273499");
    assert!(parsed.thread_ts.is_none());
}

#[test]
fn parse_parent_permalink_with_thread_ts() {
    let url = "https://team.slack.com/archives/C123/p1234567890123456?thread_ts=1234567890.123456&cid=C123";
    let parsed = parse_slack_url(url).unwrap();
    assert_eq!(parsed.channel, "C123");
    assert_eq!(parsed.ts, "1234567890.123456");
    assert_eq!(parsed.thread_ts.as_deref(), Some("1234567890.123456"));
}

#[test]
fn parse_reply_permalink_has_different_ts_and_thread_ts() {
    let url = "https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1234567890.123456&cid=C123";
    let parsed = parse_slack_url(url).unwrap();
    assert_eq!(parsed.ts, "1111111111.222222");
    assert_eq!(parsed.thread_ts.as_deref(), Some("1234567890.123456"));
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
    let parsed = parse_slack_url("https://team.slack.com/archives/C%2FD/p0000001").unwrap();
    assert_eq!(
        (parsed.channel.as_str(), parsed.ts.as_str()),
        ("C%2FD", "0.000001")
    );
}

#[test]
fn permalink_keeps_the_original_spelling_for_output() {
    let raw = String::from("HTTPS://TEAM.slack.com:443/archives/C%2FD/p0000001?thread_ts=a%2Fb");
    let link = parse_slack_url(&raw).unwrap();
    assert_eq!(link.workspace(), "team");
    assert_eq!(link.channel(), "C%2FD");
    assert_eq!(link.thread_ts.as_deref(), Some("a/b"));
    assert_eq!(link.raw_url, raw);
    assert_eq!(link.raw_url.as_ptr(), raw.as_ptr());
}
