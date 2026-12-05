use super::*;
use crate::test_support::log_events;
use tracing_test::traced_test;

#[traced_test]
#[test]
fn message_resolution_preserves_text_and_timestamp_and_reports_missing_metadata() {
    let users = HashMap::from([
        ("U1".into(), "Alice".into()),
        ("U2".into(), "Bob".into()),
        ("U123".into(), String::new()),
    ]);
    let timestamp = Some("1000.000");
    let message = |user: Option<&str>, text: &str, ts: Option<&str>| Message {
        user: user.map(String::from),
        text: text.into(),
        ts: ts.map(String::from),
        reply_count: None,
    };
    for (message, author, rendered) in [
        (message(None, "hello", timestamp), "(no author)", "hello"),
        (message(Some("U1"), "hi", None), "Alice", "hi"),
        (
            message(Some("U1"), "cc <@U2>", timestamp),
            "Alice",
            "cc @Bob",
        ),
        (message(Some("UXXX"), "text", timestamp), "UXXX", "text"),
        (message(Some("U123"), "text", timestamp), "U123", "text"),
    ] {
        let ts = message.ts.clone().unwrap_or_default();
        let resolved = message.resolve(&users);
        assert_eq!(resolved.author, author);
        assert_eq!(resolved.text, rendered);
        assert_eq!(resolved.ts, ts);
    }
    for fields in [["DEBUG", "msg.user is None"], ["WARN", "msg.ts is None"]] {
        logs_assert(log_events(fields, 1..=1));
    }
}
