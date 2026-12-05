use crate::test_support::{
    bytes_ok, checked_requests, expect_get, expect_retried_get, expect_route, get_route, json_ok,
    log_event, mock_server_or_skip, mount_get, rate_limited_after, test_client,
};

use super::*;
use wiremock::matchers::{header, query_param};
use wiremock::{MockServer, ResponseTemplate};

fn client_at(server: &MockServer) -> BraveClient {
    let key = Redacted::new("test-key").unwrap();
    BraveClient::new(test_client(), key, RetryPolicy::DEFAULT)
        .with_test_endpoint(Some(&server.uri()))
}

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
async fn resolved_keys_and_language_filters_reach_brave_without_exposing_the_key_in_debug() {
    let client = BraveClient::new(
        test_client(),
        Redacted::new("real-key").unwrap(),
        RetryPolicy::new(0),
    );
    assert_eq!(client.base_url.as_str(), API_BASE);
    assert_eq!(client.base_url.scheme(), "https");
    let debug = format!("{client:?}");
    assert!(!debug.contains("real-key"), "{debug}");
    assert_eq!(
        debug,
        format!(
            r#"BraveClient {{ base_url: "{API_BASE}", max_retries: 0, api_key: "<redacted>", .. }}"#
        )
    );

    let server = mock_server_or_skip!("brave::http");
    for (client, key) in [
        (client.with_test_endpoint(Some(&server.uri())), "real-key"),
        (client_at(&server), "test-key"),
    ] {
        server.reset().await;
        let route = get_route("/")
            .and(header("X-Subscription-Token", key))
            .and(query_param("q", "foo"));
        expect_route(&server, route, 3, json_ok(ok_body())).await;
        for lang in [Lang::Auto, Lang::Ja, Lang::En] {
            let results = client.search("foo", lang).await.unwrap();
            assert_eq!(
                serde_json::to_value(results).unwrap(),
                ok_body()["web"]["results"]
            );
            if matches!(lang, Lang::Auto) {
                assert!(logs_contain("Brave search dispatching"));
                logs_assert(log_event([
                    "Brave search complete",
                    "result_count=1",
                    "elapsed_ms",
                ]));
            }
        }
        let requests = checked_requests(&server, 3).await;
        let queries: Vec<_> = requests.iter().map(|r| r.url.query().unwrap()).collect();
        assert_eq!(
            queries,
            ["q=foo", "q=foo&search_lang=ja", "q=foo&search_lang=en"]
        );
    }
}

const SEARCH_QUERIES: [(&str, Lang, &str); 4] = [
    ("foo", Lang::Auto, "q=foo"),
    (
        "a b&c/d=é+?#",
        Lang::Ja,
        "q=a+b%26c%2Fd%3D%C3%A9%2B%3F%23&search_lang=ja",
    ),
    ("foo", Lang::En, "q=foo&search_lang=en"),
    ("", Lang::Auto, "q="),
];

#[test]
fn brave_search_urls_encode_query_and_language() {
    let base = Url::parse(API_BASE).unwrap();
    for (query, lang, expected) in SEARCH_QUERIES {
        assert_eq!(
            build_url(&base, query, lang).as_str(),
            format!("https://api.search.brave.com/res/v1/web/search?{expected}")
        );
    }
}

#[tokio::test]
async fn search_retries_then_reads_the_successful_response() {
    let server = mock_server_or_skip!("brave::retry_success");
    let client = client_at(&server);
    for (query, lang, expected) in SEARCH_QUERIES {
        for retry in [
            rate_limited_after(0),
            ResponseTemplate::new(408).set_body_string("request timeout"),
        ] {
            server.reset().await;
            expect_retried_get(&server, "/", retry, ok_body()).await;
            assert_eq!(client.search(query, lang).await.unwrap().len(), 1);
            for request in checked_requests(&server, 2).await {
                assert_eq!(request.url.query(), Some(expected));
                assert_eq!(request.headers["accept"], "application/json");
                assert_eq!(request.headers["x-subscription-token"], "test-key");
            }
        }
    }
}

#[tracing_test::traced_test]
#[tokio::test]
async fn persistent_status_returns_the_expected_error_and_request_count() {
    let server = mock_server_or_skip!("brave::http_failures");
    let client = client_at(&server);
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
        checked_requests(&server, attempts).await;
    }
    assert!(logs_contain("delay_ms=1000"));
}

#[tracing_test::traced_test]
#[tokio::test]
async fn invalid_success_bodies_fail_once_and_only_malformed_json_logs_a_parse_error() {
    let server = mock_server_or_skip!("brave::invalid_body");
    let client = client_at(&server);
    for (query, body) in [
        ("foo", vec![b'x'; MAX_API_RESPONSE_BYTES + 1]),
        ("foobar", br#"{"web":"#.to_vec()),
    ] {
        server.reset().await;
        expect_get(&server, "/", 1, bytes_ok(body)).await;
        let err = client.search(query, Lang::Auto).await.unwrap_err();
        match err {
            BraveError::ResponseTooLarge if query == "foo" => {
                assert!(!logs_contain("response parse failed"))
            }
            BraveError::ParseJson(e) if query == "foobar" => {
                let msg = e.to_string();
                assert!(msg.contains("EOF") || msg.contains("expected"), "{msg}");
                logs_assert(log_event([
                    "WARN",
                    "Brave search response parse failed",
                    "query_len=6",
                    "error=",
                ]));
            }
            other => panic!("unexpected error for {query}: {other:?}"),
        }
        server.verify().await;
    }
}
