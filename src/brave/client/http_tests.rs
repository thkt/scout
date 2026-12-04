use crate::test_support::{
    expect_get, expect_retry, get_route, json_ok, log_event, mock_server_or_skip, mount_get,
    recorded_requests, test_client,
};
use std::assert_matches;

use super::*;
use wiremock::ResponseTemplate;
use wiremock::matchers::{header, query_param};

fn ok_body() -> serde_json::Value {
    serde_json::json!({
        "web": {
            "results": [
                {"url": "https://example.com", "title": "Example", "description": "snippet"}
            ]
        }
    })
}

#[tracing_test::traced_test]
#[tokio::test]
async fn search_sends_each_language_filter_with_the_key_and_logs_completion() {
    let server = mock_server_or_skip!("brave::http");
    get_route("/")
        .and(header("X-Subscription-Token", "test-key"))
        .and(query_param("q", "foo"))
        .respond_with(json_ok(ok_body()))
        .expect(3)
        .mount(&server)
        .await;

    let client = BraveClient::with_base_url(test_client(), &server.uri());
    for lang in [Lang::Auto, Lang::Ja, Lang::En] {
        let result = client.search("foo", lang).await.unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].url, "https://example.com");
        if matches!(lang, Lang::Auto) {
            assert!(logs_contain("Brave search dispatching"));
            logs_assert(log_event([
                "Brave search complete",
                "result_count=1",
                "elapsed_ms",
            ]));
        }
    }
    let requests = recorded_requests(&server).await;
    let languages: Vec<_> = requests
        .iter()
        .map(|request| {
            request
                .url
                .query_pairs()
                .find(|(key, _)| key == "search_lang")
                .map(|(_, value)| value)
        })
        .collect();
    assert_eq!(languages, [None, Some("ja".into()), Some("en".into())]);
}

#[tokio::test]
async fn search_retries_then_reads_the_successful_response() {
    let server = mock_server_or_skip!("brave::retry_success");
    let client = BraveClient::with_base_url(test_client(), &server.uri());
    for response in [
        ResponseTemplate::new(429).insert_header("Retry-After", "0"),
        ResponseTemplate::new(408).set_body_string("request timeout"),
    ] {
        server.reset().await;
        expect_retry(&server, || get_route("/"), response, json_ok(ok_body())).await;
        assert_eq!(client.search("foo", Lang::Auto).await.unwrap().len(), 1);
        assert_eq!(recorded_requests(&server).await.len(), 2);
    }
}

#[tracing_test::traced_test]
#[tokio::test]
async fn persistent_status_returns_the_expected_error_and_request_count() {
    let server = mock_server_or_skip!("brave::http_failures");
    let client = BraveClient::with_base_url(test_client(), &server.uri());
    for (status, delay, attempts) in [
        (429, Some(0), 3),
        (429, Some(1), 3),
        (429, Some(301), 1),
        (401, None, 1),
        (403, None, 1),
        (503, None, 3),
        (400, None, 1),
    ] {
        server.reset().await;
        let response = ResponseTemplate::new(status);
        let response = match (status, delay) {
            (429, Some(seconds)) => response.insert_header("Retry-After", seconds.to_string()),
            (400, _) => response.set_body_string("bad query"),
            _ => response,
        };
        mount_get(&server, "/", response).await;
        let err = client.search("foo", Lang::Auto).await.unwrap_err();
        let event = match (status, &err) {
            (429, BraveError::RateLimited { retry_after }) if *retry_after == delay => {
                "Brave API rate limited"
            }
            (401 | 403, BraveError::Unauthorized) => "Brave API unauthorized",
            (503, BraveError::Server(503)) => "Brave API server error",
            (400, BraveError::Api { code: 400, message }) => {
                assert_eq!(message, "bad query");
                assert_eq!(err.to_string().matches("400").count(), 1, "{err}");
                "Brave API error"
            }
            _ => panic!("unexpected {status} error: {err:?}"),
        };
        assert!(logs_contain(event), "{event}");
        assert_eq!(recorded_requests(&server).await.len(), attempts, "{status}");
    }
    assert!(logs_contain("delay_ms=1000"));
}

#[tokio::test]
async fn oversized_success_payload_is_rejected_after_one_request() {
    let server = mock_server_or_skip!("brave::http");
    let body = vec![b'x'; MAX_API_RESPONSE_BYTES + 1];
    expect_get(
        &server,
        "/",
        1,
        ResponseTemplate::new(200).set_body_bytes(body),
    )
    .await;

    let client = BraveClient::with_base_url(test_client(), &server.uri());
    let result = client.search("foo", Lang::Auto).await;
    assert_matches!(
        result,
        Err(BraveError::ResponseTooLarge),
        "expected ResponseTooLarge, got: {result:?}"
    );
}

#[tracing_test::traced_test]
#[tokio::test]
async fn malformed_json_returns_and_logs_the_parse_error() {
    let server = mock_server_or_skip!("brave::http");
    mount_get(
        &server,
        "/",
        ResponseTemplate::new(200).set_body_string("{\"web\":"),
    )
    .await;

    let client = BraveClient::with_base_url(test_client(), &server.uri());
    let result = client.search("foobar", Lang::Auto).await;
    match result {
        Err(BraveError::ParseJson(e)) => {
            let msg = e.to_string();
            assert!(!msg.is_empty(), "parse error message should not be empty");
            assert!(
                msg.contains("EOF") || msg.contains("expected"),
                "serde diagnostic expected (EOF/expected token), got: {msg}"
            );
        }
        other => panic!("expected ParseJson, got: {other:?}"),
    }
    logs_assert(log_event([
        "WARN",
        "Brave search response parse failed",
        "query_len=6",
        "error=",
    ]));
}

#[test]
fn request_url_carries_the_form_encoded_query_and_language_on_the_production_base() {
    let base = Url::parse(API_BASE).unwrap();
    assert_eq!(
        build_url(&base, "a b&c/d=é+?#", Lang::Ja).as_str(),
        "https://api.search.brave.com/res/v1/web/search?q=a+b%26c%2Fd%3D%C3%A9%2B%3F%23&search_lang=ja"
    );
    assert_eq!(
        build_url(&base, "foo", Lang::En).as_str(),
        "https://api.search.brave.com/res/v1/web/search?q=foo&search_lang=en"
    );
    assert_eq!(
        build_url(&base, "", Lang::Auto).as_str(),
        "https://api.search.brave.com/res/v1/web/search?q="
    );
}
