use super::test_helpers::{fetch_slack_with_names, mount_slack_history, scout_with_slack};
use crate::test_support::{
    expect_get, json_ok, log_event, mock_server_or_skip, mount_get, mount_users_info_resolving,
    ok_after_secs, recorded_requests,
};
use std::ops::Range;
use std::time::Duration;

use super::*;
use crate::envelope::{DegradedReason, ErrorCode};
use crate::test_support::markdown_prose_and_blocks;
use serde_json::{Value, json};
use wiremock::{MockServer, ResponseTemplate};

const TS: &str = "1000.000001";
const SINGLE_URL: &str = "https://acme.slack.com/archives/C1/p1000000001";
const THREAD_URL: &str = "https://acme.slack.com/archives/C1/p1000000001?thread_ts=1000.000001";

const THREAD: (DegradedReason, &str) = (
    DegradedReason::SlackThreadTruncated,
    "Thread truncated: reply page cap reached, some replies are omitted.",
);
const USERS: (DegradedReason, &str) = (
    DegradedReason::SlackUsersCapped,
    "User lookups were capped, so some authors and mentions show raw IDs.",
);
const LOOKUP: (DegradedReason, &str) = (
    DegradedReason::SlackLookupFailed,
    "Some user or channel lookups failed, so those authors and mentions show raw IDs.",
);
const OUTPUT: (DegradedReason, &str) = (
    DegradedReason::SlackOutputTruncated,
    "Output truncated at the size cap; trailing content is omitted.",
);

#[track_caller]
fn assert_degradation(output: &CommandOutput, expected: &[(DegradedReason, &str)]) {
    let (reasons, notes): (Vec<_>, Vec<_>) = expected.iter().copied().unzip();
    assert_eq!(output.degraded_reasons(), reasons);
    let markdown = output.markdown();
    let envelope = serde_json::to_value(output).unwrap();
    assert_eq!(envelope["data"]["markdown"], markdown);
    assert_eq!(envelope["notes"], json!(notes));
    assert_eq!(envelope["degraded"], !expected.is_empty());

    let preamble: Vec<_> = expected
        .iter()
        .filter(|(reason, _)| *reason != DegradedReason::SlackOutputTruncated)
        .map(|(_, note)| *note)
        .collect();
    if preamble.is_empty() {
        assert!(!markdown.contains("> Note:"));
    } else {
        let (_, body) = markdown
            .split_once("---\n\n")
            .expect("frontmatter terminator");
        assert!(body.starts_with(&format!("> Note: {}\n\n", preamble.join(" "))));
    }
    assert_eq!(
        markdown.contains("(truncated: showing"),
        reasons.contains(&DegradedReason::SlackOutputTruncated)
    );
}

async fn mount_channel_info(server: &MockServer) {
    mount_get(
        server,
        "/conversations.info",
        json_ok(json!({"ok": true, "channel": {"id": "C1", "name": "general"}})),
    )
    .await;
}

async fn fetch_permalink(server: &MockServer, url: &str) -> CommandOutput {
    scout_with_slack(&server.uri())
        .run_cli(["fetch", url])
        .await
        .unwrap()
}

async fn fetch_history(server: &MockServer, message: Value) -> CommandOutput {
    mount_channel_info(server).await;
    mount_slack_history(server, message).await;
    fetch_permalink(server, SINGLE_URL).await
}

#[tokio::test]
#[tracing_test::traced_test]
async fn capped_thread_reports_each_omission_in_order_and_keeps_notes_outside_code() {
    let server = mock_server_or_skip!("tools::slack_thread_cap");
    let code = format!("```rust\n{}```", "let x = 1;\n".repeat(15_000));
    let mentions = mentions(100..160);
    let mentioned_code = format!("{mentions}\n{code}");
    for (text, has_reply, reasons) in [
        ("parent body", false, &[THREAD, LOOKUP][..]),
        ("parent body", false, &[THREAD]),
        (&mentions, true, &[THREAD, USERS]),
        (&mentions, true, &[THREAD, USERS, LOOKUP]),
        (&code, false, &[THREAD, OUTPUT]),
        (&code, false, &[THREAD, LOOKUP, OUTPUT]),
        (&mentioned_code, true, &[THREAD, USERS, OUTPUT]),
        (&mentioned_code, true, &[THREAD, USERS, LOOKUP, OUTPUT]),
        (&mentioned_code, false, &[THREAD, USERS, LOOKUP, OUTPUT]),
    ] {
        server.reset().await;
        let channel = if reasons.contains(&LOOKUP) {
            "C1"
        } else {
            mount_channel_info(&server).await;
            "#general"
        };
        mount_users_info_resolving(&server).await;
        let mut messages = vec![json!({"user":"U1","text":text,"ts":TS})];
        if has_reply {
            messages.push(json!({"user":"U2","text":"a surviving reply","ts":"1000.000002"}));
        }
        let body = json!({"ok":true,"messages":messages,"has_more":true,"response_metadata":{"next_cursor":"MORE"}});
        mount_get(&server, "/conversations.replies", json_ok(body)).await;
        let output = fetch_permalink(&server, THREAD_URL).await;
        assert_eq!(request_count(&server, "/conversations.replies").await, 50);
        assert_degradation(&output, reasons);
        let md = output.markdown();
        assert!(md.contains(&format!("channel: \"{channel}\"\n")));
        assert!(md.contains("author: \"Someone\"\n"));
        if reasons.contains(&OUTPUT) {
            assert!(md.contains("let x = 1;"));
            let (prose, blocks) = markdown_prose_and_blocks(md);
            let code = blocks.concat();
            for note in ["Thread truncated", "(truncated:"] {
                assert!(prose.contains(note) && !code.contains(note), "{note}");
            }
        } else if has_reply {
            assert!(md.find("> Note:").unwrap() < md.find("\n\n---\n\n").unwrap());
        } else {
            assert!(md.contains("parent body"));
        }
        logs_assert(log_event(["WARN", "hit the page cap"]));
    }
}

fn mentions(ids: Range<u32>) -> String {
    ids.map(|i| format!("<@U{i}>"))
        .collect::<Vec<_>>()
        .join(" ")
}

async fn request_count(server: &MockServer, path: &str) -> usize {
    recorded_requests(server)
        .await
        .iter()
        .filter(|r| r.url.path() == path)
        .count()
}

#[tokio::test]
async fn mentions_beyond_fifty_users_are_flagged_capped_and_exactly_fifty_are_not() {
    for (count, reasons) in [(100, [USERS].as_slice()), (60, &[USERS]), (50, &[])] {
        let server = mock_server_or_skip!("tools::slack_users_cap");
        mount_users_info_resolving(&server).await;
        let output = fetch_history(&server, json!({"text": mentions(0..count), "ts": TS})).await;
        assert_degradation(&output, reasons);
        assert_eq!(request_count(&server, "/users.info").await, 50);
    }
}

#[tokio::test]
async fn failed_user_lookup_keeps_the_raw_author_id_and_flags_lookup_failure() {
    for success in [false, true] {
        let server = mock_server_or_skip!("tools::slack_users_info");
        if success {
            mount_users_info_resolving(&server).await;
        } else {
            mount_get(&server, "/users.info", ResponseTemplate::new(500)).await;
        }
        let output = fetch_history(&server, json!({"user": "U1", "text": "hello", "ts": TS})).await;
        let (reasons, author) = if success {
            (&[][..], "Someone")
        } else {
            ([LOOKUP].as_slice(), "U1")
        };
        assert_degradation(&output, reasons);
        assert!(
            output
                .markdown()
                .contains(&format!("author: \"{author}\"\n"))
        );
    }
}

#[tokio::test]
async fn slack_output_truncation_distinguishes_long_and_short_messages() {
    for (text, reasons) in [
        ("x".repeat(150_000), &[OUTPUT][..]),
        ("a short healthy message".into(), &[]),
    ] {
        let server = mock_server_or_skip!("tools::slack_output_trunc");
        let output = fetch_history(&server, json!({"text": text, "ts": TS})).await;
        assert_degradation(&output, reasons);
    }
}

#[tracing_test::traced_test]
#[tokio::test]
async fn fetch_slack_timeout_message_states_the_timeout_once() {
    let server = mock_server_or_skip!("tools::slack_timeout");
    mount_get(
        &server,
        "/conversations.history",
        ok_after_secs(2).set_body_json(json!({
            "ok": true, "messages": [{"text": "too slow to matter", "ts": TS}]
        })),
    )
    .await;

    let mut scout = scout_with_slack(&server.uri());
    scout.config.slack_timeout = Duration::from_secs(1);

    let err = scout
        .run_cli(["fetch", SINGLE_URL])
        .await
        .expect_err("a Slack response slower than the timeout must fail");

    let message = err.message();
    assert_eq!(
        err.error_kind(),
        ErrorCode::Timeout,
        "a slow Slack response must classify as Timeout, got: {message}"
    );
    assert_eq!(
        message.matches("timed out").count(),
        1,
        "error.message should state the timeout once, got: {message}"
    );
    logs_assert(|lines| {
        let expected = ["slack fetch timed out", "slack fetch failed"];
        let mut events = Vec::new();
        for line in lines {
            if let Some(message) = expected.iter().find(|message| line.contains(**message)) {
                assert!(
                    line.contains("workspace=acme") && line.contains("channel=C1"),
                    "{line}"
                );
                events.push(*message);
            }
        }
        assert_eq!(events, expected);
        Ok(())
    });
}

#[tracing_test::traced_test]
#[tokio::test]
async fn slack_fetch_failure_warning_starts_after_client_initialization() {
    let scout = ScoutBuilder::with_secrets(&[]).build();
    let err = scout.run_cli(["fetch", SINGLE_URL]).await.unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::UsageError);
    assert!(!logs_contain("slack fetch failed"));

    let server = mock_server_or_skip!("tools::slack_failed_fetch");
    mount_channel_info(&server).await;
    mount_get(
        &server,
        "/conversations.history",
        json_ok(json!({"ok": false, "error":"channel_not_found"})),
    )
    .await;
    let scout = scout_with_slack(&server.uri());
    let err = scout.run_cli(["fetch", SINGLE_URL]).await.unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::NotFound);
    assert!(logs_contain("slack fetch failed"));
    assert!(!logs_contain("slack fetch timed out"));
}

#[tokio::test]
async fn slack_http_401_exits_64_with_a_nonretryable_diagnostic() {
    let server = mock_server_or_skip!("tools::slack_unauthorized");
    mount_channel_info(&server).await;
    expect_get(
        &server,
        "/conversations.history",
        1,
        ResponseTemplate::new(401),
    )
    .await;
    let err = scout_with_slack(&server.uri())
        .run_cli(["--json", "fetch", SINGLE_URL])
        .await
        .unwrap_err();
    err.assert_diagnostic(
        ErrorCode::UsageError,
        "Slack API returned HTTP 401",
        None,
        &[],
    );
}

#[tokio::test]
async fn page_and_image_flags_on_a_slack_permalink_are_usage_errors() {
    let scout = ScoutBuilder::default().build();
    for flags in [&["--js"][..], &["--raw"], &["--output", "saved.png"]] {
        let flag = flags[0];
        let args = ["fetch", SINGLE_URL]
            .into_iter()
            .chain(flags.iter().copied());
        let err = scout
            .run_cli(args)
            .await
            .expect_err("a page or image flag has no meaning for a Slack permalink");
        assert_eq!(err.error_kind(), ErrorCode::UsageError, "{flag}");
        assert!(err.message().contains(flag), "{flag}: {}", err.message());
    }
}

#[test]
fn note_opens_output_that_has_no_frontmatter() {
    let out = super::query::insert_preamble_notes(
        "a body with no frontmatter".to_owned(),
        &["a cap note".into()],
    );
    assert_eq!(out, "> Note: a cap note\n\na body with no frontmatter");
}

#[tokio::test]
async fn slack_reply_permalink_preserves_target_and_context() {
    let fetch = fetch_slack_with_names(
        "https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1111111111.000000",
        (
            "/conversations.replies",
            json!({"ok": true, "messages": [
                {"user": "U1", "text": "Parent body", "ts": "1111111111.000000"},
                {"user": "U1", "text": "Target body", "ts": "1111111111.222222"},
                {"user": "U1", "text": "Last body", "ts": "1111111111.333333"}
            ]}),
            &[],
        ),
        &[],
    );
    let result = fetch.await.unwrap();
    assert_eq!(
        result.markdown(),
        "---\nworkspace: \"team\"\nchannel: \"#general\"\nauthor: \"Alice\"\nts: \"1111111111.222222\"\ncontext_messages: 2\nurl: \"https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1111111111.000000\"\n---\n\nTarget body\n\n---\n\nAlice (1111111111.000000):\nParent body\n\n---\n\nAlice (1111111111.333333):\nLast body\n"
    );
}
