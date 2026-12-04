use super::*;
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
    for (user, text, ts, author, rendered) in [
        (None, "hello", timestamp, "(no author)", "hello"),
        (Some("U1"), "hi", None, "Alice", "hi"),
        (Some("U1"), "cc <@U2>", timestamp, "Alice", "cc @Bob"),
        (Some("UXXX"), "text", timestamp, "UXXX", "text"),
        (Some("U123"), "text", timestamp, "U123", "text"),
    ] {
        let message = Message {
            user: user.map(String::from),
            text: text.into(),
            ts: ts.map(String::from),
            reply_count: None,
        };
        let resolved = message.resolve(&users);
        assert_eq!(resolved.author, author);
        assert_eq!(resolved.text, rendered);
        assert_eq!(resolved.ts, ts.unwrap_or_default());
    }
    logs_assert(|lines| {
        for (level, message) in [("DEBUG", "msg.user is None"), ("WARN", "msg.ts is None")] {
            assert_eq!(
                lines
                    .iter()
                    .filter(|l| l.contains(level) && l.contains(message))
                    .count(),
                1
            );
        }
        Ok(())
    });
}
