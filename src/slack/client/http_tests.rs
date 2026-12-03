use crate::classify::Classify;
use std::assert_matches;
use std::time::Duration;

use super::*;
use crate::envelope::ErrorCode;
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::slack::parse_slack_url;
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

fn client_at(server: &MockServer) -> SlackClient {
    SlackClient::with_base_url(test_client(), &server.uri(), Clock::System)
}

fn slack_url(ts: &str, thread_ts: Option<&str>) -> String {
    let p = ts.replace('.', "");
    let mut url = format!("https://acme.slack.com/archives/C1/p{p}");
    if let Some(parent) = thread_ts {
        url.push_str("?thread_ts=");
        url.push_str(parent);
    }
    url
}

fn replies_page(messages: &Value, next_cursor: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "ok": true,
        "messages": messages,
        "has_more": !next_cursor.is_empty(),
        "response_metadata": {"next_cursor": next_cursor}
    }))
}

async fn render_complete_thread(server: &MockServer, url: String, messages: &Value) -> String {
    mount_get(server, "/conversations.replies", replies_page(messages, "")).await;
    mount_users_info_resolving(server).await;
    client_at(server)
        .fetch_message(&parse_slack_url(&url).unwrap())
        .await
        .expect("complete thread resolves")
        .markdown
}

#[traced_test]
#[tokio::test(start_paused = true)]
async fn rate_limit_by_429_or_ratelimited_envelope_carries_the_same_retry_hint() {
    let Some(server) = try_spawn_mock_server("slack::rate_limit").await else {
        return;
    };
    let mut client = client_at(&server);
    client.retry.max_retries = 1;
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
        assert_matches!(
            err,
            SlackError::RateLimited { retry_after } if retry_after == expected_delay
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

#[tokio::test(start_paused = true)]
async fn http_status_decides_whether_the_body_is_read_as_a_slack_error_envelope() {
    let Some(server) = try_spawn_mock_server("slack::http_failures").await else {
        return;
    };
    let mut client = client_at(&server);
    client.retry.max_retries = 1;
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

#[tokio::test]
async fn response_body_over_the_size_cap_fails_as_decode_naming_too_large() {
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

    let client = client_at(&server);
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    match result {
        Err(SlackError::Decode(msg)) => assert!(
            msg.contains("too large"),
            "expected size-cap message, got: {msg}"
        ),
        other => panic!("expected SlackError::Decode for oversized body, got: {other:?}"),
    }
}

#[tokio::test]
#[traced_test]
async fn channel_info_without_a_name_warns_and_falls_back_to_the_channel_id() {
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

    let client = client_at(&server);
    let (name, failed) = client.resolve_name(NameLookup::Channel, "C123").await;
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

#[tokio::test]
#[traced_test]
async fn user_info_without_a_user_warns_and_falls_back_to_the_user_id() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    mount_get(
        &server,
        "/users.info",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})),
    )
    .await;

    let client = client_at(&server);
    let (name, failed) = client.resolve_name(NameLookup::User, "U123").await;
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

#[tokio::test]
async fn present_empty_names_keep_their_endpoint_specific_meaning() {
    let Some(server) = try_spawn_mock_server("slack::empty_names").await else {
        return;
    };
    let client = client_at(&server);
    for (lookup, endpoint, body, expected) in [
        (
            NameLookup::Channel,
            "/conversations.info",
            json!({"channel":{"name":""}}),
            "#",
        ),
        (
            NameLookup::User,
            "/users.info",
            json!({"user":{"profile":{"display_name":""},"real_name":"Full"}}),
            "Full",
        ),
        (
            NameLookup::User,
            "/users.info",
            json!({"user":{"real_name":""}}),
            "",
        ),
        (
            NameLookup::User,
            "/users.info",
            json!({"user":{"profile":{"display_name":"Nick"},"real_name":"Full"}}),
            "Nick",
        ),
    ] {
        server.reset().await;
        let mut payload = body;
        payload["ok"] = true.into();
        mount_get(
            &server,
            endpoint,
            ResponseTemplate::new(200).set_body_json(payload),
        )
        .await;
        assert_eq!(
            client.resolve_name(lookup, "id").await,
            (expected.to_owned(), false)
        );
    }
}

#[tokio::test]
async fn only_the_requested_name_object_is_type_checked() {
    let Some(server) = try_spawn_mock_server("slack::name_schema").await else {
        return;
    };
    let client = client_at(&server);
    let cases = [
        (
            json!({"ok":true,"channel":{"name":"general"},"user":42}),
            ("#general", false),
            ("id", true),
        ),
        (
            json!({"ok":true,"channel":false,"user":{"real_name":"Ada"}}),
            ("id", true),
            ("Ada", false),
        ),
        (
            json!({"ok":true,"channel":null,"user":null}),
            ("id", false),
            ("id", false),
        ),
        (
            json!({"ok":true,"channel":["general"],"user":["Ada"]}),
            ("#general", false),
            ("id", true),
        ),
        (
            json!({"ok":true,"channel":[],"user":["Ada",null]}),
            ("id", true),
            ("Ada", false),
        ),
    ];
    for (body, channel, user) in cases {
        server.reset().await;
        for (lookup, endpoint, (name, failed)) in [
            (NameLookup::Channel, "/conversations.info", channel),
            (NameLookup::User, "/users.info", user),
        ] {
            mount_get(
                &server,
                endpoint,
                ResponseTemplate::new(200).set_body_json(&body),
            )
            .await;
            assert_eq!(
                client.resolve_name(lookup, "id").await,
                (name.to_owned(), failed)
            );
        }
    }
}

#[tokio::test]
async fn target_reply_on_the_second_replies_page_is_found() {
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

    let client = client_at(&server);
    let url = slack_url(target_ts, Some(parent_ts));
    let out = client
        .fetch_message(&parse_slack_url(&url).unwrap())
        .await
        .expect("target message on page 2 is found via pagination")
        .markdown;
    assert!(
        out.contains("the target reply"),
        "expected the page-2 target in output, got: {out}"
    );
}

#[tokio::test]
async fn authors_resolve_ahead_of_mentions_when_ids_exceed_the_lookup_cap() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    let mentions_far_beyond_the_cap = Vec::from_fn(3000, |i| format!("<@U{i}>")).join(" ");
    let out = render_complete_thread(
        &server,
        slack_url(parent_ts, Some(parent_ts)),
        &json!([
            {"user": "UAUTHOR0", "text": "parent", "ts": parent_ts},
            {"user": "UAUTHOR1", "text": mentions_far_beyond_the_cap, "ts": "1000.000002"},
            {"user": "UAUTHOR2", "text": "carol reply", "ts": "1000.000003"}
        ]),
    )
    .await;
    assert!(
        !out.contains("UAUTHOR"),
        "every author should resolve to a name, but a raw author ID leaked: {out}"
    );
}

#[tokio::test]
async fn timestamp_dedup_keeps_first_payload_and_each_untimed_message() {
    let Some(server) = try_spawn_mock_server("slack::timestamp_dedup").await else {
        return;
    };
    let ts = "1000.000001";
    let out = render_complete_thread(
        &server,
        slack_url(ts, Some(ts)),
        &json!([
            {"ts": ts, "text": "first version"},
            {"text": "untimed one"},
            {"ts": ts, "text": "later version"},
            {"text": "untimed two"}
        ]),
    )
    .await;
    assert!(out.contains("context_messages: 2"));
    assert!(!out.contains("later version"));
    let (_, replies) = out.split_once("first version").unwrap();
    let (_, last_reply) = replies.split_once("untimed one").unwrap();
    assert!(last_reply.contains("untimed two"));
}

#[tokio::test]
async fn thread_parent_repeated_on_every_replies_page_renders_once() {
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
                {"user": "U2", "text": "first reply to <@U1> and <@U1>", "ts": "1000.000002"}
            ]),
            "PAGE2",
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .and(query_param("cursor", "PAGE2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "messages": [
                {"user": "U1", "text": "PARENT_BODY", "ts": parent_ts},
                {"user": "U3", "text": "second reply", "ts": "1000.000003"}
            ],
            "has_more": false,
            "response_metadata": {"next_cursor": "stale"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    mount_users_info_resolving(&server).await;

    let client = client_at(&server);
    let url = slack_url(parent_ts, Some(parent_ts));
    let outcome = client
        .fetch_message(&parse_slack_url(&url).unwrap())
        .await
        .expect("thread spanning two pages resolves");
    let requests = server.received_requests().await.unwrap();
    let mut looked_up: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path() == "/users.info")
        .map(|r| {
            r.url
                .query_pairs()
                .find(|(key, _)| key == "user")
                .expect("user lookup specifies a user ID")
                .1
        })
        .collect();
    looked_up.sort_unstable();
    assert_eq!(looked_up, ["U1", "U2", "U3"]);
    let (_, reasons) = outcome.degradation.into_parts();
    assert!(
        !reasons.contains(&DegradedReason::SlackThreadTruncated),
        "has_more=false ends paging even when a stale cursor remains"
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

#[tokio::test]
async fn last_allowed_replies_page_preserves_the_reported_stop_reason() {
    for (more, cursor, reason) in [
        (false, "stale", MessageSource::Replies),
        (
            true,
            "",
            MessageSource::TruncatedReplies(Truncation::MissingCursor),
        ),
        (
            true,
            "another",
            MessageSource::TruncatedReplies(Truncation::PageCap),
        ),
    ] {
        let Some(server) = try_spawn_mock_server("slack::last_replies_page").await else {
            return;
        };
        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .respond_with(move |request: &wiremock::Request| {
                let page = request
                    .url
                    .query_pairs()
                    .find(|(key, _)| key == "cursor")
                    .map_or(1, |(_, value)| value.parse::<usize>().unwrap());
                if page == SLACK_MAX_REPLY_PAGES {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "ok": true, "messages": [{"text": "last"}], "has_more": more,
                        "response_metadata": {"next_cursor": cursor}
                    }));
                }
                replies_page(&json!([{"text": "earlier"}]), &(page + 1).to_string())
            })
            .expect(SLACK_MAX_REPLY_PAGES as u64)
            .mount(&server)
            .await;
        let (messages, source) = client_at(&server).fetch_replies("C1", "1").await.unwrap();
        assert_eq!(messages.len(), SLACK_MAX_REPLY_PAGES);
        assert_eq!(messages.last().unwrap().text, "last");
        assert_eq!(source, reason);
    }
}

#[tokio::test]
async fn missing_target_in_a_capped_thread_names_the_page_cap() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    Mock::given(method("GET"))
        .and(path("/conversations.replies"))
        .respond_with(replies_page(
            &json!([{"user": "U1", "text": "parent", "ts": parent_ts}]),
            "MORE",
        ))
        .expect(SLACK_MAX_REPLY_PAGES as u64)
        .mount(&server)
        .await;
    mount_users_info_resolving(&server).await;

    let client = client_at(&server);
    let url = slack_url("9999.999999", Some(parent_ts));
    let Err(err) = client.fetch_message(&parse_slack_url(&url).unwrap()).await else {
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

        let client = client_at(&server);
        let outcome = client
            .fetch_message(&parse_slack_url(&slack_url(parent_ts, Some(parent_ts))).unwrap())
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

#[tokio::test]
async fn missing_target_in_a_thread_without_a_cursor_names_the_missing_cursor() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000001";
    for messages in [
        json!([]),
        json!([{"user": "U1", "text": "parent", "ts": parent_ts}]),
    ] {
        server.reset().await;
        mount_get(
            &server,
            "/conversations.replies",
            ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "messages": messages,
                "has_more": true,
                "response_metadata": {"next_cursor": ""}
            })),
        )
        .await;
        let client = client_at(&server);
        let url = slack_url("9999.999999", Some(parent_ts));
        let Err(err) = client.fetch_message(&parse_slack_url(&url).unwrap()).await else {
            panic!("a target absent from the fetched page cannot resolve");
        };
        assert_eq!(
            err.to_string(),
            "Slack API error: message 9999.999999 not found in thread (paging stopped because Slack reported more replies without a cursor, so later replies were never fetched)"
        );
        assert_eq!(err.classify().kind, ErrorCode::NotFound);
    }
}

#[tokio::test]
async fn message_permalink_to_a_thread_root_with_replies_renders_the_replies() {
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

#[tokio::test]
async fn authors_beyond_the_lookup_cap_keep_the_first_in_message_order() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000000";
    let total = SLACK_MAX_USER_LOOKUPS + 10;
    let messages = Vec::from_fn(total, |i| {
        serde_json::json!({
            "user": format!("U{i:03}"),
            "text": "reply",
            "ts": format!("1000.{i:06}"),
        })
    });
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

#[tokio::test]
async fn id_mentioned_early_and_authoring_later_is_kept_as_an_author() {
    let Some(server) = try_spawn_mock_server("slack::http").await else {
        return;
    };
    let parent_ts = "1000.000000";
    let mut messages = vec![serde_json::json!({
        "user": "UA00",
        "text": "<@UMENT01> <@UDUAL>",
        "ts": parent_ts,
    })];
    let pure_author_count_leaving_one_slot_for_the_dual_role_id = SLACK_MAX_USER_LOOKUPS - 1;
    for i in 1..pure_author_count_leaving_one_slot_for_the_dual_role_id {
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

#[tokio::test(start_paused = true)]
async fn slack_internal_error_is_retried_and_the_following_success_is_returned() {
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

    let client = client_at(&server);
    let result: Result<DummyBody, _> = client.api_get("test.method", &[]).await;
    assert!(
        result.is_ok(),
        "internal_error should retry once and return the second call's success, got: {result:?}"
    );
}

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

    let client = client_at(&server);
    let url = slack_url(parent_ts, Some(parent_ts));
    let result = client.fetch_message(&parse_slack_url(&url).unwrap()).await;

    assert!(
        result.is_err(),
        "an unrecoverable invalid_cursor on page 2 must discard the whole thread \
         instead of returning the page-1 messages as a partial thread, got: {:?}",
        result.err()
    );
}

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
    let client = SlackClient::with_base_url(redirect_limit_1, &server.uri(), Clock::System);
    let result: Result<DummyBody, _> = client.api_get("test.method", &[]).await;
    let err = result.expect_err("a redirect loop must not resolve to a body");
    assert_matches!(
        err,
        SlackError::Network(ref e) if e.is_redirect(),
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

#[tokio::test]
async fn mid_stream_body_drop_classifies_as_temp_failure() {
    let Some((url, _counter, handle)) = spawn_mid_stream_drop_server(1) else {
        return;
    };
    let client = SlackClient::with_base_url(test_client(), &url, Clock::System);
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    let err = result.expect_err("a mid-stream drop must not resolve to a body");
    assert_matches!(
        err,
        SlackError::Network(_),
        "expected SlackError::Network for mid-stream drop, got: {err:?}"
    );
    assert_eq!(
        err.classify().kind,
        ErrorCode::TempFailure,
        "a transport-IO drop is retriable, not a scout-side schema bug"
    );
    join_server_thread(handle);
}

#[tokio::test]
async fn slack_request_timeout_maps_to_exit_code_124() {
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
    let client = SlackClient::with_base_url(http, &server.uri(), Clock::System);
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    let err = result.expect_err("a response slower than the client timeout must fail");
    assert_matches!(
        err,
        SlackError::Network(ref e) if e.is_timeout(),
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

#[tokio::test(start_paused = true)]
async fn optional_name_lookups_do_not_retry_a_500() {
    for (lookup, endpoint, param, id) in [
        (NameLookup::User, "/users.info", "user", "U123"),
        (
            NameLookup::Channel,
            "/conversations.info",
            "channel",
            "C123",
        ),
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
        let client = client_at(&server);
        let (name, failed) = client.resolve_name(lookup, id).await;
        assert_eq!(name, id, "{endpoint} must fall back to the raw ID");
        assert!(failed, "{endpoint} must report the 500 as a failed lookup");
    }
}

#[test]
fn method_url_appends_method_and_params_to_the_base() {
    let base = Url::parse(API_BASE).unwrap();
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

#[test]
fn method_query_retains_base_query_fragment_and_pair_order() {
    for base in [
        "https://host/api///",
        "https://host/api///?#f",
        "https://host/api///?old=a%2Fb#f",
    ] {
        let base = Url::parse(base).unwrap();
        let pairs = [("a", "雪 +/%2F"), ("a", ""), ("", "#")];
        for count in 0..=pairs.len() {
            let params = &pairs[..count];
            let mut expected = base.clone();
            expected.set_path("/api/users.info");
            for (key, value) in params {
                expected.query_pairs_mut().append_pair(key, value);
            }
            assert_eq!(
                method_url(&base, "users.info", params).as_str(),
                expected.as_str()
            );
        }
    }
}

#[tokio::test]
async fn envelope_precedes_payload_validation_and_uses_the_last_key() {
    let Some(server) = try_spawn_mock_server("slack::envelope_precedence").await else {
        return;
    };
    let client = client_at(&server);
    for (body, expected) in [
        (r#"{"ok":false,"ok":true,"error":[],"messages":[]}"#, Ok(0)),
        (r#"{"ok":true,"messages":7,"messages":[]}"#, Ok(0)),
        (
            r#"{"ok":true,"ok":false,"messages":7,"error":"old","error":"invalid_auth"}"#,
            Err("Slack API error: invalid_auth"),
        ),
        (
            r#"[true,[]]"#,
            Err(
                "Slack response decode error: Slack response had `ok: false` without an `error` field",
            ),
        ),
    ] {
        server.reset().await;
        mount_get(
            &server,
            "/payload",
            ResponseTemplate::new(200).set_body_string(body),
        )
        .await;
        let result = client
            .api_get_once::<MessagesBody>("payload", &[])
            .await
            .map(|page| page.messages.len())
            .map_err(|e| e.to_string());
        assert_eq!(
            result.as_ref().copied().map_err(String::as_str),
            expected,
            "{body}"
        );
    }
}
