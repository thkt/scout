use super::*;
use tracing_test::traced_test;

fn make_msg(user: Option<&str>, text: &str, ts: Option<&str>) -> Message {
    Message {
        user: user.map(String::from),
        text: text.into(),
        ts: ts.map(String::from),
        reply_count: None,
    }
}

#[traced_test]
#[test]
fn message_without_user_renders_no_author_and_logs_debug() {
    let message = make_msg(None, "hello", Some("1000.000"));
    let users = HashMap::new();

    let resolved = message.resolve(&users);

    assert_eq!(resolved.author, "(no author)");
    assert!(logs_contain("msg.user is None"));
    assert!(logs_contain("DEBUG"));
}

#[traced_test]
#[test]
fn message_without_ts_renders_empty_ts_and_logs_warn() {
    let message = make_msg(Some("U1"), "hi", None);
    let users = HashMap::from([("U1".into(), "Alice".into())]);

    let resolved = message.resolve(&users);

    assert_eq!(resolved.ts, "");
    assert!(logs_contain("msg.ts is None"));
    assert!(logs_contain("WARN"));
}

#[traced_test]
#[test]
fn author_and_mentions_render_as_display_names() {
    let message = make_msg(Some("U1"), "cc <@U2>", Some("1000.000"));
    let users = HashMap::from([("U1".into(), "Alice".into()), ("U2".into(), "Bob".into())]);

    let resolved = message.resolve(&users);

    assert_eq!(resolved.author, "Alice");
    assert_eq!(resolved.text, "cc @Bob");
    assert_eq!(resolved.ts, "1000.000");
}

#[test]
fn unresolved_author_renders_as_user_id() {
    let message = make_msg(Some("UXXX"), "text", Some("1000.000"));
    let users = HashMap::new();

    let resolved = message.resolve(&users);

    assert_eq!(resolved.author, "UXXX");
}

#[test]
fn empty_resolved_name_falls_back_to_the_user_id() {
    let message = make_msg(Some("U123"), "text", Some("1000.000"));
    let users = HashMap::from([("U123".to_owned(), String::new())]);

    let resolved = message.resolve(&users);

    assert_eq!(resolved.author, "U123");
}
