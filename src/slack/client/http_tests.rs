use crate::classify::Classify;
use crate::test_support::{
    expect_get, expect_retry, get_route, join_server_thread, json_ok, log_event,
    mock_server_or_skip, mount_get, mount_users_info_resolving, recorded_requests,
    spawn_mid_stream_drop_server, test_client, test_client_builder,
};
use std::assert_matches;
use std::time::Duration;

use super::*;
use crate::envelope::ErrorCode;
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::slack::parse_slack_url;
use crate::tools::ScoutError;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use tracing_test::traced_test;
use wiremock::matchers::{query_param, query_param_is_missing};
use wiremock::{MockServer, ResponseTemplate};

fn client_at(server: &MockServer) -> SlackClient {
    SlackClient::with_base_url(test_client(), &server.uri(), Clock::System)
}

fn replies_page(messages: &Value, more: bool, cursor: Option<&str>) -> ResponseTemplate {
    let mut body = json!({"ok": true, "messages": messages, "has_more": more});
    if let Some(cursor) = cursor {
        body["response_metadata"] = json!({"next_cursor": cursor});
    }
    json_ok(body)
}

async fn expect_history(server: &MockServer, latest: &str, message: Value) {
    get_route("/conversations.history")
        .and(query_param("channel", "C1"))
        .and(query_param("latest", latest))
        .and(query_param("inclusive", "true"))
        .and(query_param("limit", "1"))
        .respond_with(json_ok(json!({"ok":true, "messages":[message]})))
        .expect(1)
        .mount(server)
        .await;
}

async fn expect_two_reply_pages(
    server: &MockServer,
    parent_ts: &str,
    first: Value,
    second: ResponseTemplate,
    second_attempts: u64,
) {
    let route = || get_route("/conversations.replies").and(query_param("ts", parent_ts));
    route()
        .and(query_param_is_missing("cursor"))
        .respond_with(replies_page(&first, true, Some("PAGE2")))
        .expect(1)
        .mount(server)
        .await;
    route()
        .and(query_param("cursor", "PAGE2"))
        .respond_with(second)
        .expect(second_attempts)
        .mount(server)
        .await;
}

async fn fetch_permalink(
    server: &MockServer,
    ts: &str,
    thread: Option<&str>,
) -> Result<SlackFetchOutcome, SlackError> {
    let stamp = ts.replace('.', "");
    let mut url = format!("https://acme.slack.com/archives/C1/p{stamp}");
    if let Some(parent) = thread {
        url.push_str("?thread_ts=");
        url.push_str(parent);
    }
    client_at(server)
        .fetch_message(&parse_slack_url(&url).unwrap())
        .await
}

fn looked_up_users(requests: &[wiremock::Request]) -> Vec<String> {
    let mut ids: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path() == "/users.info")
        .map(|r| {
            r.url
                .query_pairs()
                .find(|(key, _)| key == "user")
                .expect("user lookup specifies a user ID")
                .1
                .into_owned()
        })
        .collect();
    ids.sort_unstable();
    ids
}

async fn render_complete_thread(
    server: &MockServer,
    ts: &str,
    thread: Option<&str>,
    messages: &Value,
) -> String {
    expect_get(
        server,
        "/conversations.replies",
        1,
        replies_page(messages, false, Some("")),
    )
    .await;
    mount_users_info_resolving(server).await;
    fetch_permalink(server, ts, thread)
        .await
        .expect("complete thread resolves")
        .markdown
}

#[traced_test]
#[tokio::test(start_paused = true)]
async fn rate_limit_by_429_or_ratelimited_envelope_carries_the_same_retry_hint() {
    let server = mock_server_or_skip!("slack::rate_limit");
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
            .api_get::<Value>("test.method", &[])
            .await
            .unwrap_err();
        assert_matches!(
            err,
            SlackError::RateLimited { retry_after } if retry_after == expected_delay
        );
        assert_eq!(
            recorded_requests(&server).await.len(),
            attempts,
            "{status} {hint:?}"
        );
    }
    assert!(logs_contain("Slack API rate limited"));
    assert!(logs_contain("delay_ms=4000"));
}

#[tokio::test(start_paused = true)]
async fn http_status_decides_whether_the_body_is_read_as_a_slack_error_envelope() {
    let server = mock_server_or_skip!("slack::http_failures");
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
            .api_get::<Value>("test.method", &[])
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
        assert_eq!(recorded_requests(&server).await.len(), attempts);
    }
}

#[tokio::test]
async fn response_body_over_the_size_cap_fails_as_decode_naming_too_large() {
    let server = mock_server_or_skip!("slack::http");
    let body = vec![b'x'; MAX_API_RESPONSE_BYTES + 1];
    expect_get(
        &server,
        "/test.method",
        1,
        ResponseTemplate::new(200).set_body_bytes(body),
    )
    .await;

    let client = client_at(&server);
    let result: Result<Value, _> = client.api_get_once("test.method", &[]).await;
    match result {
        Err(SlackError::Decode(msg)) => assert!(
            msg.contains("too large"),
            "expected size-cap message, got: {msg}"
        ),
        other => panic!("expected SlackError::Decode for oversized body, got: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
#[traced_test]
async fn name_lookup_fallback_distinguishes_missing_names_from_http_failures() {
    for failed in [false, true] {
        let server = mock_server_or_skip!("slack::name_fallback");
        let client = client_at(&server);
        for (lookup, endpoint, param, id, missing, warning) in [
            (
                NameLookup::Channel,
                "/conversations.info",
                "channel",
                "C123",
                json!({"ok":true,"channel":{"id":"C123"}}),
                "channel name missing",
            ),
            (
                NameLookup::User,
                "/users.info",
                "user",
                "U123",
                json!({"ok":true}),
                "user name missing",
            ),
        ] {
            let response = if failed {
                ResponseTemplate::new(500)
            } else {
                json_ok(missing)
            };
            get_route(endpoint)
                .and(query_param(param, id))
                .respond_with(response)
                .expect(1)
                .mount(&server)
                .await;
            assert_eq!(
                client.resolve_name(lookup, id).await,
                (id.to_owned(), failed)
            );
            if !failed {
                logs_assert(log_event(["WARN", warning]));
            }
        }
    }
}

#[tokio::test]
async fn name_lookups_decode_only_the_requested_object_and_keep_valid_empty_names() {
    let server = mock_server_or_skip!("slack::name_schema");
    let client = client_at(&server);
    let id = Some("id");
    for (mut body, channel, user) in [
        (json!({"channel":{"name":""}}), Some("#"), id),
        (
            json!({"user":{"profile":{"display_name":""},"real_name":"Full"}}),
            id,
            Some("Full"),
        ),
        (json!({"user":{"real_name":""}}), id, Some("")),
        (
            json!({"user":{"profile":{"display_name":"Nick"},"real_name":"Full"}}),
            id,
            Some("Nick"),
        ),
        (
            json!({"channel":{"name":"general"},"user":42}),
            Some("#general"),
            None,
        ),
        (
            json!({"channel":false,"user":{"real_name":"Ada"}}),
            None,
            Some("Ada"),
        ),
        (json!({"channel":null,"user":null}), id, id),
        (
            json!({"channel":["general"],"user":["Ada"]}),
            Some("#general"),
            None,
        ),
        (json!({"channel":[],"user":["Ada",null]}), None, Some("Ada")),
    ] {
        body["ok"] = true.into();
        server.reset().await;
        for (lookup, endpoint, expected) in [
            (NameLookup::Channel, "/conversations.info", channel),
            (NameLookup::User, "/users.info", user),
        ] {
            expect_get(&server, endpoint, 1, json_ok(&body)).await;
            let (name, failed) = client.resolve_name(lookup, "id").await;
            assert_eq!(name, expected.unwrap_or("id"), "{endpoint} {body}");
            assert_eq!(failed, expected.is_none(), "{endpoint} {body}");
        }
        server.verify().await;
    }
}

#[tokio::test]
async fn target_reply_on_the_second_replies_page_is_found() {
    let server = mock_server_or_skip!("slack::http");
    let parent_ts = "1000.000001";
    let target_ts = "1000.000500";
    expect_two_reply_pages(
        &server,
        parent_ts,
        json!([
            {"user": "U1", "text": "parent", "ts": parent_ts},
            {"user": "U1", "text": "filler", "ts": "1000.000002"}
        ]),
        replies_page(
            &json!([{"user": "U1", "text": "the target reply", "ts": target_ts}]),
            false,
            Some(""),
        ),
        1,
    )
    .await;

    let out = fetch_permalink(&server, target_ts, Some(parent_ts))
        .await
        .expect("target message on page 2 is found via pagination")
        .markdown;
    assert!(
        out.contains("the target reply"),
        "expected the page-2 target in output, got: {out}"
    );
}

#[tokio::test]
async fn timestamp_dedup_keeps_first_payload_and_each_untimed_message() {
    let server = mock_server_or_skip!("slack::timestamp_dedup");
    let ts = "1000.000001";
    let out = render_complete_thread(
        &server,
        ts,
        Some(ts),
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
    let server = mock_server_or_skip!("slack::http");
    let parent_ts = "1000.000001";
    expect_two_reply_pages(
        &server,
        parent_ts,
        json!([
            {"user": "U1", "text": "PARENT_BODY", "ts": parent_ts},
            {"user": "U2", "text": "first reply to <@U1> and <@U1>", "ts": "1000.000002"}
        ]),
        replies_page(
            &json!([
                {"user": "U1", "text": "PARENT_BODY", "ts": parent_ts},
                {"user": "U3", "text": "second reply", "ts": "1000.000003"}
            ]),
            false,
            Some("stale"),
        ),
        1,
    )
    .await;
    mount_users_info_resolving(&server).await;

    let outcome = fetch_permalink(&server, parent_ts, Some(parent_ts))
        .await
        .expect("thread spanning two pages resolves");
    let requests = recorded_requests(&server).await;
    assert!(
        requests
            .iter()
            .all(|r| r.url.path() != "/conversations.history")
    );
    assert_eq!(looked_up_users(&requests), ["U1", "U2", "U3"]);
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
    for (more, cursor, expected) in [
        (false, None, Ok(None)),
        (false, Some(""), Ok(None)),
        (false, Some("stale"), Ok(None)),
        (true, None, Ok(Some(Truncation::MissingCursor))),
        (true, Some(""), Ok(Some(Truncation::MissingCursor))),
        (true, Some(" "), Ok(Some(Truncation::PageCap))),
        (true, Some("another"), Ok(Some(Truncation::PageCap))),
        (true, Some("another"), Err("channel_not_found")),
    ] {
        let server = mock_server_or_skip!("slack::last_replies_page");
        let last = match expected {
            Ok(_) => replies_page(&json!([{"text": "last"}]), more, cursor),
            Err(code) => json_ok(json!({"ok": false, "error": code})),
        };
        expect_get(
            &server,
            "/conversations.replies",
            SLACK_MAX_REPLY_PAGES as u64,
            move |request: &wiremock::Request| {
                let page = request
                    .url
                    .query_pairs()
                    .find(|(key, _)| key == "cursor")
                    .map_or(1, |(_, value)| value.parse::<usize>().unwrap());
                if page == SLACK_MAX_REPLY_PAGES {
                    return last.clone();
                }
                replies_page(
                    &json!([{"text": "earlier"}]),
                    true,
                    Some(&(page + 1).to_string()),
                )
            },
        )
        .await;
        let result = client_at(&server).fetch_replies("C1", "1").await;
        match expected {
            Ok(reason) => {
                let (messages, stop) = result.unwrap();
                assert_eq!(messages.len(), SLACK_MAX_REPLY_PAGES);
                assert_eq!(messages.last().unwrap().text, "last");
                assert_eq!(stop, reason);
            }
            Err(code) => {
                assert_matches!(result.err(), Some(SlackError::Api { error }) if error == code)
            }
        }
    }
}

#[tokio::test]
#[traced_test]
async fn more_replies_advertised_without_a_cursor_flag_the_thread_truncated() {
    let server = mock_server_or_skip!("slack::http");
    let parent_ts = "1000.000001";
    let messages = json!([
        {"user": "U1", "text": "parent", "ts": parent_ts},
        {"user": "U2", "text": "first reply", "ts": "1000.000002"}
    ]);
    for cursor in [Some(""), None] {
        server.reset().await;
        let page = replies_page(&messages, true, cursor);
        mount_get(&server, "/conversations.replies", page).await;
        mount_users_info_resolving(&server).await;

        let outcome = fetch_permalink(&server, parent_ts, Some(parent_ts))
            .await
            .unwrap_or_else(|e| panic!("{cursor:?}: the fetched replies must resolve, got: {e}"));
        assert!(
            outcome.markdown.contains("first reply"),
            "{cursor:?}: replies fetched before the missing cursor must be kept: {}",
            outcome.markdown
        );
        let (notes, reasons) = outcome.degradation.into_parts();
        assert!(
            reasons.contains(&DegradedReason::SlackThreadTruncated),
            "{cursor:?}: a thread Slack says continues must be flagged truncated, got: {reasons:?}"
        );
        assert!(
            notes.iter().any(|n| n
                == "Thread truncated: Slack reported more replies without a cursor, some replies are omitted."),
            "{cursor:?}: the note must name the missing cursor, got: {notes:?}"
        );
    }
    assert!(logs_contain(
        "conversations.replies advertised more replies without a cursor, thread truncated"
    ));
}

#[tokio::test]
async fn missing_target_reports_where_paging_stopped() {
    let parent_ts = "1000.000001";
    let missing_ts = "9999.999999";
    let parent = json!([{"user": "U1", "text": "parent", "ts": parent_ts}]);
    let missing_cursor = "because Slack reported more replies without a cursor";
    for (messages, cursor, pages, stop) in [
        (&parent, "MORE", 50, "at the 50-page cap"),
        (&parent, "", 1, missing_cursor),
        (&json!([]), "", 1, missing_cursor),
    ] {
        let server = mock_server_or_skip!("slack::missing_target");
        let page = replies_page(messages, true, Some(cursor));
        expect_get(&server, "/conversations.replies", pages, page).await;
        mount_users_info_resolving(&server).await;
        let Err(err) = fetch_permalink(&server, missing_ts, Some(parent_ts)).await else {
            panic!("unexpected match for {missing_ts}");
        };
        assert_matches!(err, SlackError::Api { .. });
        assert_eq!(err.classify().kind, ErrorCode::NotFound);
        assert_eq!(
            err.to_string(),
            format!(
                "Slack API error: message 9999.999999 not found in thread (paging stopped {stop}, so later replies were never fetched)"
            )
        );
    }
}

#[tokio::test]
async fn history_answering_with_an_earlier_thread_root_stops_before_replies_or_user_lookups() {
    let server = mock_server_or_skip!("slack::history_earlier_message");
    let target = "1000.000002";
    expect_history(
        &server,
        target,
        json!({"user":"U1", "text":"earlier", "ts":"1000.000001", "reply_count":2}),
    )
    .await;
    let Err(err) = fetch_permalink(&server, target, None).await else {
        panic!("an earlier message must not stand in for the target");
    };
    assert_eq!(err.classify().kind, ErrorCode::NotFound);
    assert!(err.to_string().contains(target), "{err}");
    let requests = recorded_requests(&server).await;
    let thread_paths: Vec<_> = requests
        .iter()
        .map(|r| r.url.path())
        .filter(|p| *p != "/conversations.info")
        .collect();
    assert_eq!(thread_paths, ["/conversations.history"]);
}

#[tokio::test]
async fn message_permalink_to_a_thread_root_with_replies_renders_the_replies() {
    let server = mock_server_or_skip!("slack::http");
    let parent_ts = "1000.000001";
    expect_history(
        &server,
        parent_ts,
        json!({"user":"U1", "text":"parent", "ts":parent_ts, "reply_count":1}),
    )
    .await;
    let out = render_complete_thread(
        &server,
        parent_ts,
        None,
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
async fn user_lookups_keep_authors_in_message_order_before_mentions() {
    let server = mock_server_or_skip!("slack::user_lookup_order");
    let crowded = Vec::from_fn(3000, |i| format!("U{i}"));
    let authors = Vec::from_fn(SLACK_MAX_USER_LOOKUPS + 10, |i| format!("U{i:03}"));
    let mut dual = Vec::from_fn(SLACK_MAX_USER_LOOKUPS - 1, |i| format!("UA{i:02}"));
    dual.push("UDUAL".into());
    for (authors, mention_row, mentions) in [
        (Vec::from_fn(3, |i| format!("UAUTHOR{i}")), 1, crowded),
        (authors, 0, Vec::new()),
        (dual, 0, vec!["UMENT01".into(), "UDUAL".into()]),
    ] {
        server.reset().await;
        let mut messages = Vec::from_fn(authors.len(), |i| {
            json!({
                "ts": format!("1000.{i:06}"), "user": authors[i], "text": "reply"
            })
        });
        messages[mention_row]["text"] = json!(
            mentions
                .iter()
                .map(|id| format!("<@{id}>"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let ts = "1000.000000";
        let out = render_complete_thread(&server, ts, Some(ts), &Value::Array(messages)).await;
        let mut expected: Vec<_> = authors.iter().chain(&mentions).take(50).cloned().collect();
        expected.sort_unstable();
        assert_eq!(looked_up_users(&recorded_requests(&server).await), expected);
        assert!(!out.contains("UAUTHOR"));
        for id in &authors {
            assert_eq!(out.contains(id), !expected.contains(id), "{id}");
        }
        let words: HashSet<_> = out.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        for id in authors.iter().chain(&mentions) {
            assert_eq!(words.contains(id.as_str()), !expected.contains(id), "{id}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn slack_internal_error_is_retried_and_the_following_success_is_returned() {
    let server = mock_server_or_skip!("slack::http");
    expect_retry(
        &server,
        || get_route("/test.method"),
        json_ok(json!({"ok": false, "error": "internal_error"})),
        json_ok(json!({"ok": true})),
    )
    .await;
    let client = client_at(&server);
    let reply: Value = client.api_get("test.method", &[]).await.unwrap();
    assert_eq!(reply, json!({"ok":true}));
}

#[tokio::test(start_paused = true)]
async fn replies_second_page_invalid_cursor_retries_same_cursor_and_discards_partial_thread() {
    let server = mock_server_or_skip!("slack::http");
    let parent_ts = "1000.000001";
    expect_two_reply_pages(
        &server,
        parent_ts,
        json!([{"user": "U1", "text": "parent", "ts": parent_ts}]),
        json_ok(json!({"ok": false, "error": "invalid_cursor"})),
        u64::from(DEFAULT_MAX_RETRIES) + 1,
    )
    .await;

    let result = fetch_permalink(&server, parent_ts, Some(parent_ts)).await;

    assert_matches!(result.err(), Some(SlackError::Api { error }) if error == "invalid_cursor");
}

#[tokio::test]
async fn transport_error_neither_timeout_nor_transient_is_not_retried() {
    let server = mock_server_or_skip!("slack::http");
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
    let result: Result<Value, _> = client.api_get("test.method", &[]).await;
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
    let requests = recorded_requests(&server).await;
    assert_eq!(
        requests.len(),
        2,
        "one attempt is initial + 1 followed redirect; a retry would raise this to 4"
    );
}

#[tokio::test]
async fn mid_stream_body_drop_classifies_as_temp_failure() {
    let (url, _counter, handle) = crate::loopback_or_return!(spawn_mid_stream_drop_server(1));
    let client = SlackClient::with_base_url(test_client(), &url, Clock::System);
    let result: Result<Value, _> = client.api_get_once("test.method", &[]).await;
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
    let server = mock_server_or_skip!("slack::http::read_timeout");
    for path in ["/", "/test.method"] {
        mount_get(
            &server,
            path,
            ResponseTemplate::new(200).set_delay(Duration::from_secs(2)),
        )
        .await;
    }

    let http = test_client_builder()
        .timeout(Duration::from_millis(50))
        .build()
        .expect("client build");
    let direct = http.get(server.uri()).send().await.unwrap_err();
    assert!(direct.is_timeout(), "{direct}");
    assert_eq!(
        SlackError::Network(direct).classify().kind,
        ErrorCode::Timeout
    );
    let client = SlackClient::with_base_url(http, &server.uri(), Clock::System);
    let result: Result<Value, _> = client.api_get_once("test.method", &[]).await;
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
    let server = mock_server_or_skip!("slack::envelope_precedence");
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
