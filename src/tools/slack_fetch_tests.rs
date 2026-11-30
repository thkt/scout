use std::ops::Range;

use super::*;
use crate::envelope::{DegradedReason, ErrorCode};
use crate::test_support::http_fixture::HttpFixture;
use crate::test_support::{mount_get, mount_users_info_resolving, try_spawn_mock_server};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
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

/// The same reason is visible in JSON and Markdown. Only the output cap has
/// its note at the end of the body instead of in the frontmatter preamble.
#[track_caller]
fn assert_degradation(output: &CommandOutput, expected: &[(DegradedReason, &str)]) {
    let (reasons, notes): (Vec<_>, Vec<_>) = expected.iter().copied().unzip();
    assert_eq!(output.degraded_reasons(), reasons);
    let markdown = output.markdown();
    let envelope = serde_json::to_value(output.clone().into_envelope()).unwrap();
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
        ResponseTemplate::new(200)
            .set_body_json(json!({"ok": true, "channel": {"id": "C1", "name": "general"}})),
    )
    .await;
}

async fn fetch_with_response(
    server: &MockServer,
    url: &str,
    endpoint: &str,
    body: Value,
) -> CommandOutput {
    mount_get(
        server,
        endpoint,
        ResponseTemplate::new(200).set_body_json(body),
    )
    .await;
    ScoutBuilder::for_test()
        .with_slack_endpoint(&server.uri())
        .build()
        .fetch(FetchParams::for_test(url))
        .await
        .expect("the permalink resolves through the Slack API")
}

async fn fetch_history(server: &MockServer, message: Value) -> CommandOutput {
    mount_channel_info(server).await;
    fetch_with_response(
        server,
        SINGLE_URL,
        "/conversations.history",
        json!({
            "ok": true, "messages": [message]
        }),
    )
    .await
}

async fn fetch_capped_thread(server: &MockServer, messages: Value) -> CommandOutput {
    mount_users_info_resolving(server).await;
    fetch_with_response(
        server,
        THREAD_URL,
        "/conversations.replies",
        json!({
            "ok": true, "messages": messages, "has_more": true,
            "response_metadata": {"next_cursor": "MORE"}
        }),
    )
    .await
}

/// [T-SK046] [T-SK050] The target is on the first page; every page advertises another.
/// Without a conversations.info mount the channel also falls back to its ID.
#[tokio::test]
#[tracing_test::traced_test]
async fn fetch_slack_thread_page_cap_sets_degraded_reason_and_preamble() {
    let Some(server) = try_spawn_mock_server("tools::slack_thread_cap").await else {
        return;
    };
    let output = fetch_capped_thread(
        &server,
        json!([{"user": "U1", "text": "parent body", "ts": TS}]),
    )
    .await;
    assert_degradation(&output, &[THREAD, LOOKUP]);
    assert!(output.markdown().contains("parent body"));
    assert_eq!(request_count(&server, "/conversations.replies").await, 50);
    assert!(logs_contain("hit the page cap"));
    assert!(logs_contain("WARN"));
    assert!(output.markdown().contains("channel: \"C1\"\n"));
    assert!(output.markdown().contains("author: \"Someone\"\n"));
}

fn mentions(ids: Range<u32>) -> String {
    ids.map(|i| format!("<@U{i}>"))
        .collect::<Vec<_>>()
        .join(" ")
}

async fn request_count(server: &MockServer, path: &str) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == path)
        .count()
}

/// [T-SK043] [T-SK051] Additional mentions exceed the fifty-user lookup budget.
/// [T-SK055] Exactly fifty are all resolved.
#[tokio::test]
async fn fetch_slack_user_cap_and_boundary() {
    for (count, reasons) in [(100, [USERS].as_slice()), (60, &[USERS]), (50, &[])] {
        let Some(server) = try_spawn_mock_server("tools::slack_users_cap").await else {
            return;
        };
        mount_users_info_resolving(&server).await;
        let output = fetch_history(&server, json!({"text": mentions(0..count), "ts": TS})).await;
        assert_degradation(&output, reasons);
        assert_eq!(request_count(&server, "/users.info").await, 50);
    }
}

/// [T-SK075] A failed users.info call retains the raw author and flags lookup failure.
/// [T-SK076] A successful lookup stays undegraded.
#[tokio::test]
async fn fetch_slack_users_info_distinguishes_success_and_failure() {
    for success in [false, true] {
        let Some(server) = try_spawn_mock_server("tools::slack_users_info").await else {
            return;
        };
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

/// [T-SK052] A single line over 100KB produces an inline byte-count note.
#[tokio::test]
async fn fetch_slack_output_truncation_sets_degraded_reason() {
    let Some(server) = try_spawn_mock_server("tools::slack_output_trunc").await else {
        return;
    };
    let output = fetch_history(&server, json!({"text": "x".repeat(150_000), "ts": TS})).await;
    assert_degradation(&output, &[OUTPUT]);
}

/// [T-SK053] Both caps survive a cut inside a code fence; the resulting notes are outside code.
#[tokio::test]
async fn fetch_slack_thread_cap_note_survives_output_truncation() {
    let Some(server) = try_spawn_mock_server("tools::slack_combo_cap").await else {
        return;
    };
    let huge = format!("```rust\n{}\n```", "let x = 1;\n".repeat(15_000));
    mount_channel_info(&server).await;
    let output =
        fetch_capped_thread(&server, json!([{"user": "U1", "text": huge, "ts": TS}])).await;
    assert_degradation(&output, &[THREAD, OUTPUT]);
    assert!(output.markdown().contains("let x = 1;"));
    let mut in_code = false;
    for event in Parser::new(output.markdown()) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => in_code = false,
            Event::Text(text)
                if text.contains("Thread truncated") || text.contains("(truncated:") =>
            {
                assert!(!in_code, "generated notes must remain outside code")
            }
            _ => {}
        }
    }
}

/// [T-SK054] A short healthy message gets neither a reason nor a Markdown note.
#[tokio::test]
async fn fetch_slack_without_caps_stays_undegraded() {
    let Some(server) = try_spawn_mock_server("tools::slack_no_cap").await else {
        return;
    };
    let output = fetch_history(
        &server,
        json!({"text": "a short healthy message", "ts": TS}),
    )
    .await;
    assert_degradation(&output, &[]);
}

/// [T-SK056] A surviving reply introduces a second delimiter. Both cap notes
/// belong between frontmatter and the parent, before that reply separator.
#[tokio::test]
async fn fetch_slack_thread_and_users_caps_place_joined_preamble_after_frontmatter() {
    let Some(server) = try_spawn_mock_server("tools::slack_thread_users_cap").await else {
        return;
    };
    mount_channel_info(&server).await;
    let output = fetch_capped_thread(
        &server,
        json!([
            {"user": "U1", "text": mentions(100..160), "ts": TS},
            {"user": "U2", "text": "a surviving reply", "ts": "1000.000002"}
        ]),
    )
    .await;
    assert_degradation(&output, &[THREAD, USERS]);
    let md = output.markdown();
    let note = md.find("> Note:").unwrap();
    let separator = md.find("\n\n---\n\n").expect("surviving reply separator");
    assert!(note < separator);
}

/// [T-SK072] A real delayed response reaches the Slack timeout; the error states it once.
#[tokio::test]
async fn fetch_slack_timeout_message_states_the_timeout_once() {
    let Some(server) = try_spawn_mock_server("tools::slack_timeout").await else {
        return;
    };
    mount_get(
        &server,
        "/conversations.history",
        ResponseTemplate::new(200)
            .set_delay(Duration::from_secs(2))
            .set_body_json(json!({
                "ok": true, "messages": [{"text": "too slow to matter", "ts": TS}]
            })),
    )
    .await;

    let scout = ScoutBuilder::for_test()
        .with_slack_endpoint(&server.uri())
        .with_slack_timeout(Duration::from_secs(1))
        .build();

    let err = scout
        .fetch(FetchParams::for_test(SINGLE_URL))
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
}

/// [T-SK092] `--js`, `--raw` and `--output` on a Slack permalink are usage
/// errors, reported before the Slack token is read.
#[tokio::test]
async fn fetch_slack_rejects_page_rendering_flags() {
    let scout = ScoutBuilder::for_test().build();
    for (js, raw, output, flag) in [
        (true, false, None, "--js"),
        (false, true, None, "--raw"),
        (false, false, Some("saved.png"), "--output"),
    ] {
        let err = scout
            .fetch(FetchParams {
                url: Some(SINGLE_URL.into()),
                js,
                raw,
                output: output.map(str::to_owned),
            })
            .await
            .expect_err("a page or image flag has no meaning for a Slack permalink");
        assert_eq!(err.error_kind(), ErrorCode::UsageError, "{flag}");
        assert!(err.message().contains(flag), "{flag}: {}", err.message());
    }
}

/// [T-SK057] Without a frontmatter terminator, the note opens the output
/// and the fixture body remains present.
#[test]
fn insert_preamble_notes_prepends_when_frontmatter_absent() {
    let out = super::query::insert_preamble_notes(
        "a body with no frontmatter".to_owned(),
        &["a cap note".into()],
    );
    assert_eq!(out, "> Note: a cap note\n\na body with no frontmatter");
}

/// [T-HP005] A reply permalink promotes its target and keeps context in source order.
#[tokio::test]
async fn slack_reply_permalink_preserves_target_and_context() {
    let server = HttpFixture::start(&[
        (
            "/conversations.replies",
            json!({"ok": true, "messages": [
                {"user": "U1", "text": "Parent body", "ts": "1111111111.000000"},
                {"user": "U1", "text": "Target body", "ts": "1111111111.222222"},
                {"user": "U1", "text": "Last body", "ts": "1111111111.333333"}
            ]}),
            &[],
        ),
        (
            "/conversations.info",
            json!({"ok": true, "channel": {"name": "general"}}),
            &[],
        ),
        (
            "/users.info",
            json!({"ok": true, "user": {"real_name": "Alice"}}),
            &[],
        ),
    ])
    .await;
    let scout = ScoutBuilder::for_test()
        .with_slack_endpoint(&server.uri)
        .build();
    let result = scout
        .run(Command::Fetch(FetchParams::for_test(
            "https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1111111111.000000",
        )))
        .await
        .unwrap();
    assert_eq!(
        result.markdown(),
        "---\nworkspace: \"team\"\nchannel: \"#general\"\nauthor: \"Alice\"\nts: \"1111111111.222222\"\ncontext_messages: 2\nurl: \"https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1111111111.000000\"\n---\n\nTarget body\n\n---\n\nAlice (1111111111.000000):\nParent body\n\n---\n\nAlice (1111111111.333333):\nLast body\n"
    );
}
