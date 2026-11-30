use std::time::Duration;

use super::*;
use crate::envelope::ErrorCode;
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::test_support::{
    join_server_thread, mount_get, mount_users_info_resolving, spawn_mid_stream_drop_server,
    try_spawn_mock_server,
};
use crate::test_support::{test_client, test_client_builder};
use crate::tools::ScoutError;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use tracing_test::traced_test;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A permalink in the fixed test workspace, with `raw_url` derived from `ts` the
/// way a real permalink is — so the two cannot be typed out of agreement.
fn slack_url(ts: &str, thread_ts: Option<&str>) -> SlackUrl {
    let p = ts.replace('.', "");
    SlackUrl {
        workspace: "acme".into(),
        channel: "C1".into(),
        ts: ts.into(),
        thread_ts: thread_ts.map(Into::into),
        raw_url: format!("https://acme.slack.com/archives/C1/p{p}"),
    }
}

fn replies_page(messages: &Value, next_cursor: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "ok": true,
        "messages": messages,
        "has_more": !next_cursor.is_empty(),
        "response_metadata": {"next_cursor": next_cursor}
    }))
}

async fn render_complete_thread(server: &MockServer, url: SlackUrl, messages: &Value) -> String {
    mount_get(server, "/conversations.replies", replies_page(messages, "")).await;
    mount_users_info_resolving(server).await;
    SlackClient::with_base_url(test_client(), &server.uri())
        .fetch_message(&url)
        .await
        .expect("complete thread resolves")
        .markdown
}

/// [T-SK001] [T-SK002] [T-SK003] A 429 or a successful HTTP response
/// carrying the ratelimited envelope supplies the same retry hint.
#[traced_test]
#[tokio::test(start_paused = true)]
async fn api_get_preserves_rate_limit_and_retry_after() {
    let Some(server) = try_spawn_mock_server("slack::rate_limit").await else {
        return;
    };
    let mut client = SlackClient::with_base_url(test_client(), &server.uri());
    client.max_retries = 1;
    for (status, hint, expected_delay, attempts) in [
        (429, None, None, 2),
        (429, Some("30"), Some(30), 2),
        (200, None, None, 2),
        (200, Some("4"), Some(4), 2),
        (200, Some("301"), Some(301), 1),
    ] {
        server.reset().await;
        let mut response = ResponseTemplate::new(status);
        if status == 200 {
            response = response.set_body_json(json!({"ok": false, "error": "ratelimited"}));
        }
        if let Some(value) = hint {
            response = response.insert_header("Retry-After", value);
        }
        mount_get(&server, "/test.method", response).await;
        let err = client
            .api_get::<DummyBody>("test.method", &[])
            .await
            .unwrap_err();
        assert!(
            matches!(err, SlackError::RateLimited { retry_after } if retry_after == expected_delay),
            "{err:?}"
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            attempts,
            "{status} {hint:?}"
        );
    }
    assert!(logs_contain("Slack API rate limited"));
    assert!(logs_contain("delay_ms=4000"));
}

/// [T-SK004] [T-SK031] [T-SK068] The HTTP status decides whether to read
/// a Slack envelope. Only a well-formed envelope can carry a Slack API error.
#[tokio::test(start_paused = true)]
async fn api_get_distinguishes_error_envelopes_from_gateway_responses() {
    let Some(server) = try_spawn_mock_server("slack::http_failures").await else {
        return;
    };
    let mut client = SlackClient::with_base_url(test_client(), &server.uri());
    client.max_retries = 1;
    let missing = r#"{"ok":false,"error":"channel_not_found"}"#;
    let gateway = "<html><body>502 Bad Gateway</body></html>";
    for (status, body, expected_kind, attempts) in [
        (502, gateway, ErrorCode::TempFailure, 2),
        (401, missing, ErrorCode::TempFailure, 2),
        (200, missing, ErrorCode::NotFound, 1),
        (200, r#"{"ok":false}"#, ErrorCode::Internal, 1),
    ] {
        server.reset().await;
        let mime = if status == 502 {
            "text/plain"
        } else {
            "application/json"
        };
        mount_get(
            &server,
            "/test.method",
            ResponseTemplate::new(status).set_body_raw(body, mime),
        )
        .await;
        let err = client
            .api_get::<DummyBody>("test.method", &[])
            .await
            .unwrap_err();
        assert_eq!(err.classify().kind, expected_kind, "{err:?}");
        match err {
            SlackError::Server(code) => assert_eq!(code, status),
            SlackError::Api { error } => {
                assert_eq!(status, 200);
                assert_eq!(error, "channel_not_found");
            }
            SlackError::Decode(_) => assert_eq!(expected_kind, ErrorCode::Internal),
            other => panic!("unexpected {status} error: {other:?}"),
        }
        assert_eq!(server.received_requests().await.unwrap().len(), attempts);
    }
}

/// [T-SK032]
/// Setup: wiremock returns a 2xx whose body exceeds
/// `MAX_API_RESPONSE_BYTES` (1 MiB), simulating a runaway Slack
/// thread/channel response.
/// Action: `api_get_once::<DummyBody>("test.method", &[])` is invoked.
/// Expected: returns `SlackError::Decode` (terminal — Slack contract
/// violation, retry will not recover). Body message contains
/// "too large" to surface the cap in the user-facing error.
#[tokio::test]
async fn api_get_once_oversized_body_returns_decode() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let body = vec![b'x'; MAX_API_RESPONSE_BYTES + 1];
    Mock::given(method("GET"))
        .and(path("/test.method"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .expect(1)
        .mount(&server)
        .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    match result {
        Err(SlackError::Decode(msg)) => assert!(
            msg.contains("too large"),
            "expected size-cap message, got: {msg}"
        ),
        other => panic!("expected SlackError::Decode for oversized body, got: {other:?}"),
    }
}

/// [T-SK040] conversations.info 200 with a null channel.name emits a WARN
/// before falling back to the raw channel ID. Without it the label-resolution
/// degradation is silent to operators. The Err branch
/// already warns; this covers the Ok-but-null path.
#[tokio::test]
#[traced_test]
async fn resolve_channel_null_name_warns_then_falls_back() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    mount_get(
        &server,
        "/conversations.info",
        ResponseTemplate::new(200)
            .set_body_json(serde_json::json!({"ok": true, "channel": {"id": "C123"}})),
    )
    .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let (name, failed) = client.resolve_channel("C123").await;
    assert_eq!(name, "C123", "falls back to the raw channel ID");
    assert!(
        !failed,
        "a 200 response with a missing name field is not a lookup failure"
    );
    assert!(
        logs_contain("channel name missing"),
        "expected a warn for the null channel name"
    );
    assert!(logs_contain("WARN"));
}

/// [T-SK041] users.info 200 with a null user emits a WARN before falling back
/// to the raw user ID. Mirrors T-SK040 for the user path.
#[tokio::test]
#[traced_test]
async fn fetch_user_name_null_user_warns_then_falls_back() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    mount_get(
        &server,
        "/users.info",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})),
    )
    .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let (name, failed) = client.fetch_user_name("U123").await;
    assert_eq!(name, "U123", "falls back to the raw user ID");
    assert!(
        !failed,
        "a 200 response with a missing name field is not a lookup failure"
    );
    assert!(
        logs_contain("user name missing"),
        "expected a warn for the null user name"
    );
    assert!(logs_contain("WARN"));
}

/// [T-SK042] conversations.replies pagination: a thread whose target message
/// lands on the second page (page 1 returns has_more:true + next_cursor) is
/// still found. Without the pagination loop only page 1 is fetched, so a
/// >200-reply thread loses the target and fetch_message reports "not found".
#[tokio::test]
async fn fetch_replies_paginates_to_find_target_on_page_two() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    let target_ts = "1000.000500";
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param("ts", parent_ts))
        .and(query_param_is_missing("cursor"))
        .respond_with(replies_page(
            &json!([
                {"user": "U1", "text": "parent", "ts": parent_ts},
                {"user": "U1", "text": "filler", "ts": "1000.000002"}
            ]),
            "PAGE2",
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param("ts", parent_ts))
        .and(query_param("cursor", "PAGE2"))
        .respond_with(replies_page(
            &json!([
                {"user": "U1", "text": "the target reply", "ts": target_ts}
            ]),
            "",
        ))
        .mount(&server)
        .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let url = slack_url(target_ts, Some(parent_ts));
    let out = client
        .fetch_message(&url)
        .await
        .expect("target message on page 2 is found via pagination")
        .markdown;
    assert!(
        out.contains("the target reply"),
        "expected the page-2 target in output, got: {out}"
    );
}

/// [T-SK044] When distinct IDs exceed SLACK_MAX_USER_LOOKUPS, message authors
/// are kept in the lookup set ahead of mentions. Authors render on every
/// message, so dropping one degrades visible output more than dropping a
/// mention. Taking an arbitrary HashSet slice would evict authors
/// nondeterministically. Here three
/// distinct authors compete with thousands of mentions for a 50-slot cap; with
/// author-first priority every author resolves to a name, so no raw "UAUTHOR"
/// ID leaks into the rendered output.
#[tokio::test]
async fn fetch_message_prioritizes_authors_over_mentions_when_capping() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    // Far more mentions than the cap, so an arbitrary slice would almost
    // certainly evict at least one of the three authors.
    let mentions = (0..3000)
        .map(|i| format!("<@U{i}>"))
        .collect::<Vec<_>>()
        .join(" ");
    // Replies carry three distinct authors; the mass mention lives in one reply.
    let out = render_complete_thread(
        &server,
        slack_url(parent_ts, Some(parent_ts)),
        &json!([
            {"user": "UAUTHOR0", "text": "parent", "ts": parent_ts},
            {"user": "UAUTHOR1", "text": mentions, "ts": "1000.000002"},
            {"user": "UAUTHOR2", "text": "carol reply", "ts": "1000.000003"}
        ]),
    )
    .await;
    assert!(
        !out.contains("UAUTHOR"),
        "every author should resolve to a name, but a raw author ID leaked: {out}"
    );
}

/// [T-SK045] conversations.replies repeats the thread parent as messages[0] on
/// every page. The pagination loop flat-extends pages, so a parent that recurs
/// across pages arrives once per page: target selection removes only the
/// first copy, leaving the rest as duplicate replies that inflate
/// context_messages and re-render the parent body. Dedup by ts so the parent
/// appears once regardless of page count.
#[tokio::test]
async fn fetch_replies_dedups_parent_repeated_across_pages() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    mount_get(
        &server,
        "/conversations.history",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ok": true,
            "messages": [{"user": "U1", "text": "PARENT_BODY", "ts": parent_ts, "reply_count": 2}]
        })),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param_is_missing("cursor"))
        .respond_with(replies_page(
            &json!([
                {"user": "U1", "text": "PARENT_BODY", "ts": parent_ts},
                {"user": "U2", "text": "first reply", "ts": "1000.000002"}
            ]),
            "PAGE2",
        ))
        .mount(&server)
        .await;
    // Slack repeats the parent on each page; only one copy should survive.
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param("cursor", "PAGE2"))
        .respond_with(replies_page(
            &json!([
                {"user": "U1", "text": "PARENT_BODY", "ts": parent_ts},
                {"user": "U3", "text": "second reply", "ts": "1000.000003"}
            ]),
            "",
        ))
        .mount(&server)
        .await;
    mount_users_info_resolving(&server).await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let url = slack_url(parent_ts, Some(parent_ts));
    let outcome = client
        .fetch_message(&url)
        .await
        .expect("thread spanning two pages resolves");
    let (_, reasons) = outcome.degradation.into_parts();
    assert!(
        !reasons.contains(&DegradedReason::SlackThreadTruncated),
        "a thread whose last page advertises no next cursor ends naturally and must not be flagged truncated (page-cap false-positive guard, symmetric to the user-cap boundary in T-SK055)"
    );
    let out = outcome.markdown;
    assert!(
        out.contains("context_messages: 2"),
        "two distinct replies expected, parent duplicate must not inflate the count: {out}"
    );
    assert_eq!(
        out.matches("PARENT_BODY").count(),
        1,
        "the parent body should render once, not once per page: {out}"
    );
}

/// [T-SK087] When the target message is missing *and* paging stopped at
/// `SLACK_MAX_REPLY_PAGES`, the error says the thread was cut short.
///
/// The two causes of a missing target are indistinguishable in the message
/// otherwise: a permalink to a deleted message and a permalink to reply 10,001
/// both read "message … not found in thread". Only the second is worth acting
/// on, and the page cap is the reason. `SlackError::classify` still routes the
/// longer string to NotFound, since its guard matches the "message … not found"
/// family rather than an exact string.
#[tokio::test]
async fn missing_target_in_a_capped_thread_names_the_page_cap() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    // Every page advertises another, so paging ends at the cap; the target ts
    // appears on none of them.
    mount_get(
        &server,
        "/conversations.replies",
        replies_page(
            &json!([{"user": "U1", "text": "parent", "ts": parent_ts}]),
            "MORE",
        ),
    )
    .await;
    mount_users_info_resolving(&server).await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let url = slack_url("9999.999999", Some(parent_ts));
    let Err(err) = client.fetch_message(&url).await else {
        panic!("a target absent from every fetched page cannot resolve");
    };

    let SlackError::Api { ref error } = err else {
        panic!("expected an Api error naming the missing message, got: {err}");
    };
    assert!(
        error.contains("9999.999999") && error.contains("not found"),
        "the error must still name the missing message, got: {error}"
    );
    assert!(
        error.contains("page cap"),
        "a capped thread must say so, or the caller cannot tell a deleted \
         message from an unfetched one, got: {error}"
    );
    assert_eq!(
        err.classify().kind,
        ErrorCode::NotFound,
        "the longer string must still classify as NotFound"
    );
}

/// [T-SK095] [T-SK096] Slack can answer `has_more: true` with an empty
/// `next_cursor` or with no `response_metadata` at all. The following page
/// cannot be requested, so the replies fetched so far are returned and the
/// thread is flagged truncated with a note naming the missing cursor.
#[tokio::test]
#[traced_test]
async fn more_replies_advertised_without_a_cursor_flag_the_thread_truncated() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    let messages = json!([
        {"user": "U1", "text": "parent", "ts": parent_ts},
        {"user": "U2", "text": "first reply", "ts": "1000.000002"}
    ]);
    let bodies = [
        (
            "empty next_cursor",
            json!({
                "ok": true,
                "messages": messages,
                "has_more": true,
                "response_metadata": {"next_cursor": ""}
            }),
        ),
        (
            "no response_metadata",
            json!({"ok": true, "messages": messages, "has_more": true}),
        ),
    ];
    for (case, body) in bodies {
        server.reset().await;
        mount_get(
            &server,
            "/conversations.replies",
            ResponseTemplate::new(200).set_body_json(body),
        )
        .await;
        mount_users_info_resolving(&server).await;

        let client = SlackClient::with_base_url(test_client(), &server.uri());
        let outcome = client
            .fetch_message(&slack_url(parent_ts, Some(parent_ts)))
            .await
            .unwrap_or_else(|e| panic!("{case}: the fetched replies must resolve, got: {e}"));
        assert!(
            outcome.markdown.contains("first reply"),
            "{case}: replies fetched before the missing cursor must be kept: {}",
            outcome.markdown
        );
        let (notes, reasons) = outcome.degradation.into_parts();
        assert!(
            reasons.contains(&DegradedReason::SlackThreadTruncated),
            "{case}: a thread Slack says continues must be flagged truncated, got: {reasons:?}"
        );
        assert!(
            notes.iter().any(|n| n
                == "Thread truncated: Slack reported more replies without a cursor, some replies are omitted."),
            "{case}: the note must name the missing cursor, got: {notes:?}"
        );
    }
    assert!(logs_contain(
        "conversations.replies advertised more replies without a cursor, thread truncated"
    ));
}

/// [T-SK097] When the target message is missing and paging stopped on a
/// missing cursor, the error names the missing cursor rather than the page cap.
#[tokio::test]
async fn missing_target_in_a_thread_without_a_cursor_names_the_missing_cursor() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    mount_get(
        &server,
        "/conversations.replies",
        ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "messages": [{"user": "U1", "text": "parent", "ts": parent_ts}],
            "has_more": true,
            "response_metadata": {"next_cursor": ""}
        })),
    )
    .await;
    mount_users_info_resolving(&server).await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let url = slack_url("9999.999999", Some(parent_ts));
    let Err(err) = client.fetch_message(&url).await else {
        panic!("a target absent from the fetched page cannot resolve");
    };
    let SlackError::Api { ref error } = err else {
        panic!("expected an Api error naming the missing message, got: {err}");
    };
    assert_eq!(
        error,
        "message 9999.999999 not found in thread (paging stopped because Slack reported more replies without a cursor, so later replies were never fetched)"
    );
    assert_eq!(err.classify().kind, ErrorCode::NotFound);
}

/// [T-SK047] A message-permalink URL (no thread_ts) whose target has replies
/// triggers the conversations.history reply_count probe; when reply_count > 0
/// fetch_thread re-fetches the full thread via conversations.replies and marks
/// the result as a thread, so the replies render. Covers the has_replies
/// branch in fetch_thread. Without it a permalink
/// to a thread root would show only the root with no replies.
#[tokio::test]
async fn fetch_message_link_with_replies_fetches_thread() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    mount_get(
        &server,
        "/conversations.history",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ok": true,
            "messages": [{"user": "U1", "text": "parent", "ts": parent_ts, "reply_count": 1}]
        })),
    )
    .await;
    let out = render_complete_thread(
        &server,
        slack_url(parent_ts, None),
        &json!([
            {"user": "U1", "text": "parent", "ts": parent_ts},
            {"user": "U2", "text": "a reply", "ts": "1000.000002"}
        ]),
    )
    .await;
    assert!(
        out.contains("a reply"),
        "expected the probed thread's reply in output, got: {out}"
    );
}

/// [T-SK048] When distinct authors exceed SLACK_MAX_USER_LOOKUPS, the keep set
/// is fixed to first-occurrence (thread chronological) order rather than
/// HashSet iteration order, so which authors resolve to names is reproducible
/// across runs. A thread carrying SLACK_MAX_USER_LOOKUPS + 10 distinct authors
/// keeps exactly the first 50 by message order; authors 50..59 are evicted and
/// render as raw IDs. T-SK044 has only 3 authors « cap, so it never exercises
/// this path.
#[tokio::test]
async fn fetch_message_keeps_first_occurrence_authors_when_capping() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000000";
    let total = SLACK_MAX_USER_LOOKUPS + 10; // 60 distinct authors
    // Author i authors message i, in a fixed order. Zero-padded IDs (U000..U059)
    // avoid the substring trap where contains("U5") would match "U50".
    let messages = (0..total)
        .map(|i| {
            serde_json::json!({
                "user": format!("U{i:03}"),
                "text": "reply",
                "ts": format!("1000.{i:06}"),
            })
        })
        .collect::<Vec<_>>();
    let out = render_complete_thread(
        &server,
        slack_url(parent_ts, Some(parent_ts)),
        &Value::Array(messages),
    )
    .await;
    for i in 0..SLACK_MAX_USER_LOOKUPS {
        let raw = format!("U{i:03}");
        assert!(
            !out.contains(&raw),
            "author {raw} is within the first 50 by order and must resolve, but its raw ID leaked: {out}"
        );
    }
    for i in SLACK_MAX_USER_LOOKUPS..total {
        let raw = format!("U{i:03}");
        assert!(
            out.contains(&raw),
            "evicted author {raw} must render as a raw ID, but it was absent: {out}"
        );
    }
}

/// [T-SK049] A user mentioned in an early message who authors a later message is
/// kept as an author, not demoted to an evictable mention. The keep set is built
/// in two passes — all authors first, then mentions — sharing one `seen` set, so
/// the author role wins a dual-role ID's single slot. A single interleaved pass
/// would record the early mention first and evict the late author, shrinking
/// effective author coverage.
#[tokio::test]
async fn fetch_message_keeps_dual_role_id_as_author_not_mention() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000000";
    // The parent mentions UMENT01 then UDUAL (in-text order). UDUAL authors a
    // later message, so under two-pass author-first priority it keeps a slot;
    // the pure mention UMENT01 loses the (zero) remaining slots and renders raw.
    let mut messages = vec![serde_json::json!({
        "user": "UA00",
        "text": "<@UMENT01> <@UDUAL>",
        "ts": parent_ts,
    })];
    // UA00 plus UA01.. give SLACK_MAX_USER_LOOKUPS - 1 distinct pure authors;
    // UDUAL as a late author makes exactly the cap, leaving no top-up slot for
    // mentions. Derived from the cap so the boundary holds if the cap changes.
    for i in 1..(SLACK_MAX_USER_LOOKUPS - 1) {
        messages.push(serde_json::json!({
            "user": format!("UA{i:02}"),
            "text": "reply",
            "ts": format!("1000.{i:06}"),
        }));
    }
    messages.push(serde_json::json!({
        "user": "UDUAL",
        "text": "dual-role author",
        "ts": "1000.000049",
    }));
    let out = render_complete_thread(
        &server,
        slack_url(parent_ts, Some(parent_ts)),
        &Value::Array(messages),
    )
    .await;
    assert!(
        !out.contains("UDUAL"),
        "the dual-role ID must stay kept as an author, but its raw ID leaked: {out}"
    );
    assert!(
        out.contains("UMENT01"),
        "the pure mention must be evicted past the full cap and render raw: {out}"
    );
}

/// [T-SK077] The api error internal_error is retried once and the second, successful
/// response returns
///
/// `internal_error` classifies as TempFailure (per `SlackError::classify`'s
/// `Api` string table), so retry eligibility must derive from `classify().kind`
/// rather than a second, independently-maintained table that never listed the
/// `Api` variant at all.
#[tokio::test(start_paused = true)]
async fn api_error_internal_error_retries_once_then_succeeds() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/test.method"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"ok": false, "error": "internal_error"})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/test.method",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})),
    )
    .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let result: Result<DummyBody, _> = client.api_get("test.method", &[]).await;
    assert!(
        result.is_ok(),
        "internal_error should retry once and return the second call's success, got: {result:?}"
    );
}

/// [T-SK078] When the second page of conversations.replies answers invalid_cursor, the
/// same cursor is retried and no partial thread returns
///
/// `api_get`'s retry closure recaptures the same `params`, so a retry resends
/// page 2's own cursor and never restarts from page 1, which is the recovery
/// this error needs.
#[tokio::test(start_paused = true)]
async fn replies_second_page_invalid_cursor_retries_same_cursor_and_discards_partial_thread() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param_is_missing("cursor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ok": true,
            "messages": [
                {"user": "U1", "text": "parent", "ts": parent_ts}
            ],
            "has_more": true,
            "response_metadata": {"next_cursor": "PAGE2"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let expected_attempts = u64::from(DEFAULT_MAX_RETRIES) + 1;
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param("cursor", "PAGE2"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"ok": false, "error": "invalid_cursor"})),
        )
        .expect(expected_attempts)
        .mount(&server)
        .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
    let url = slack_url(parent_ts, Some(parent_ts));
    let result = client.fetch_message(&url).await;

    // `SlackFetchOutcome` has no `Debug` impl, so the failure message reports
    // the error side only rather than interpolating the whole `Result`.
    assert!(
        result.is_err(),
        "an unrecoverable invalid_cursor on page 2 must discard the whole thread \
         instead of returning the page-1 messages as a partial thread, got: {:?}",
        result.err()
    );
}

/// [T-SK079] A transport error that is neither timeout nor transient is not retried and
/// returns after one attempt
///
/// A redirect loop is neither `is_timeout()` nor `is_transient_network()`,
/// so it classifies as Unknown — `Classification::from_reqwest`'s escape
/// hatch — and must not retry. The request count proves the retry loop
/// made exactly one attempt.
#[tokio::test]
async fn transport_error_neither_timeout_nor_transient_is_not_retried() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    mount_get(
        &server,
        "/test.method",
        ResponseTemplate::new(302).insert_header("Location", "/test.method"),
    )
    .await;

    let redirect_limit_1 = test_client_builder()
        .redirect(Policy::limited(1))
        .build()
        .expect("client builds");
    let client = SlackClient::with_base_url(redirect_limit_1, &server.uri());
    let result: Result<DummyBody, _> = client.api_get("test.method", &[]).await;
    let err = result.expect_err("a redirect loop must not resolve to a body");
    assert!(
        matches!(err, SlackError::Network(ref e) if e.is_redirect()),
        "expected a redirect-loop Network error, got: {err:?}"
    );
    assert_eq!(
        err.classify().kind,
        ErrorCode::Unknown,
        "a redirect loop is neither timeout nor transient"
    );
    let requests = server
        .received_requests()
        .await
        .expect("request recording is on by default");
    assert_eq!(
        requests.len(),
        2,
        "one attempt is initial + 1 followed redirect; a retry would raise this to 4"
    );
}

/// [T-SK080] A mid-stream body drop on a 2xx lands on Network and classifies as TempFailure
///
/// A transport-IO drop must land in TempFailure (retriable), not Decode
/// (schema drift, terminal). T-R004 covers the transient check that
/// recognizes reqwest's io::Error source.
#[tokio::test]
async fn mid_stream_body_drop_classifies_as_temp_failure() {
    let Some((url, _counter, handle)) = spawn_mid_stream_drop_server(1) else {
        return;
    };
    let client = SlackClient::with_base_url(test_client(), &url);
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    let err = result.expect_err("a mid-stream drop must not resolve to a body");
    assert!(
        matches!(err, SlackError::Network(_)),
        "expected SlackError::Network for mid-stream drop, got: {err:?}"
    );
    assert_eq!(
        err.classify().kind,
        ErrorCode::TempFailure,
        "a transport-IO drop is retriable, not a scout-side schema bug"
    );
    join_server_thread(handle);
}

/// [T-SK081] A SlackClient read timeout becomes exit code 124 through ScoutError
///
/// The seam from a real HTTP timeout through to the process exit code:
/// a `SlackClient::api_get_once` call whose request timeout fires must reach
/// `ScoutError` as exit 124 (GNU coreutils `timeout` convention, ADR-0002),
/// not TempFailure(75).
#[tokio::test]
async fn slack_client_read_timeout_reaches_exit_code_124_via_scout_error() {
    let Some(server) = try_spawn_mock_server("slack::http::read_timeout").await else {
        return;
    };
    mount_get(
        &server,
        "/test.method",
        ResponseTemplate::new(200).set_delay(Duration::from_secs(2)),
    )
    .await;

    let http = test_client_builder()
        .timeout(Duration::from_millis(50))
        .build()
        .expect("client build");
    let client = SlackClient::with_base_url(http, &server.uri());
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    let err = result.expect_err("a response slower than the client timeout must fail");
    assert!(
        matches!(err, SlackError::Network(ref e) if e.is_timeout()),
        "expected a timeout Network error, got: {err:?}"
    );

    let scout_err = ScoutError::from(err);
    assert_eq!(
        scout_err.exit_code(),
        124,
        "expected 124 (GNU timeout): {scout_err}"
    );
    assert!(
        scout_err.retryable(),
        "Timeout must be retryable: {scout_err}"
    );
}

/// [T-SK073] User and [T-SK074] channel enrichment each fall back after a
/// single failed lookup. Required message requests have their own retry policy.
#[tokio::test(start_paused = true)]
async fn optional_name_lookups_do_not_retry_a_500() {
    for (endpoint, param, id) in [
        ("/users.info", "user", "U123"),
        ("/conversations.info", "channel", "C123"),
    ] {
        let Some(server) = try_spawn_mock_server("slack::http_name_lookup_500").await else {
            return;
        };
        Mock::given(method("GET"))
            .and(path(endpoint))
            .and(query_param(param, id))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;
        let client = SlackClient::with_base_url(test_client(), &server.uri());
        let (name, failed) = if param == "user" {
            client.fetch_user_name(id).await
        } else {
            client.resolve_channel(id).await
        };
        assert_eq!(name, id, "{endpoint} must fall back to the raw ID");
        assert!(failed, "{endpoint} must report the 500 as a failed lookup");
    }
}

/// [T-SK094] `method_url` appends `/{method}` under the base path and each
/// param as a form-encoded pair, leaves no `?` without params, and does not
/// double the `/` on a test base.
#[test]
fn method_url_appends_method_and_params_to_the_base() {
    let base = api_base();
    assert_eq!(
        method_url(&base, "x.method", &[("x", "a=b+c d&é/?#")]).as_str(),
        "https://slack.com/api/x.method?x=a%3Db%2Bc+d%26%C3%A9%2F%3F%23"
    );
    assert_eq!(
        method_url(
            &base,
            "conversations.replies",
            &[("channel", "C1"), ("cursor", "dXNlcjpVMEc5V0ZYTlo=")]
        )
        .as_str(),
        "https://slack.com/api/conversations.replies?channel=C1&cursor=dXNlcjpVMEc5V0ZYTlo%3D"
    );
    assert_eq!(
        method_url(&base, "test.method", &[]).as_str(),
        "https://slack.com/api/test.method"
    );
    let test_base = Url::parse("http://127.0.0.1:1234").expect("literal parses");
    assert_eq!(
        method_url(&test_base, "users.info", &[("user", "U1")]).as_str(),
        "http://127.0.0.1:1234/users.info?user=U1"
    );
}
