use crate::retry::DEFAULT_MAX_RETRIES;
use crate::search::Provider;
use crate::test_support::{
    expect_get, expect_sequence, get_route, json_ok, log_event, mock_server_or_skip, mount_get,
    recorded_requests,
};

use super::*;
use wiremock::ResponseTemplate;
use wiremock::matchers::{header, query_param};

fn client_at(url: &str) -> SearchClient {
    Provider::Brave.test_client(url, "test-key", DEFAULT_MAX_RETRIES)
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
    let client = Provider::Brave.test_client(API_BASE, "real-key", 0);
    let request = client.request([]).build().unwrap();
    assert_eq!(request.url().as_str(), API_BASE);
    assert_eq!(request.url().scheme(), "https");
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
        (
            Provider::Brave.test_client(&server.uri(), "real-key", 0),
            "real-key",
        ),
        (client_at(&server.uri()), "test-key"),
    ] {
        server.reset().await;
        get_route("/")
            .and(header("X-Subscription-Token", key))
            .and(query_param("q", "foo"))
            .respond_with(json_ok(ok_body()))
            .expect(3)
            .mount(&server)
            .await;
        for lang in [Lang::Auto, Lang::Ja, Lang::En] {
            let results = client.search_brave("foo", lang).await.unwrap();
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
        let requests = recorded_requests(&server).await;
        let queries: Vec<_> = requests.iter().map(|r| r.url.query().unwrap()).collect();
        assert_eq!(
            queries,
            ["q=foo", "q=foo&search_lang=ja", "q=foo&search_lang=en"]
        );
        server.verify().await;
    }
}

#[tokio::test]
async fn search_retries_then_reads_the_successful_response() {
    let cases = [
        ("foo", Lang::Auto, "q=foo"),
        (
            "a b&c/d=é+?#",
            Lang::Ja,
            "q=a+b%26c%2Fd%3D%C3%A9%2B%3F%23&search_lang=ja",
        ),
        ("foo", Lang::En, "q=foo&search_lang=en"),
        ("", Lang::Auto, "q="),
    ];
    let base = client_at(API_BASE);
    for (query, lang, expected) in cases {
        assert_eq!(
            base.brave_request(query, lang)
                .build()
                .unwrap()
                .url()
                .as_str(),
            format!("https://api.search.brave.com/res/v1/web/search?{expected}")
        );
    }
    let server = mock_server_or_skip!("brave::retry_success");
    let client = client_at(&server.uri());
    for response in [
        ResponseTemplate::new(429).insert_header("Retry-After", "0"),
        ResponseTemplate::new(408).set_body_string("request timeout"),
    ] {
        for (query, lang, expected) in cases {
            server.reset().await;
            expect_sequence(
                &server,
                || get_route("/"),
                [response.clone(), json_ok(ok_body())],
            )
            .await;
            assert_eq!(client.search_brave(query, lang).await.unwrap().len(), 1);
            let requests = recorded_requests(&server).await;
            assert_eq!(requests.len(), 2);
            for request in requests {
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
    let client = client_at(&server.uri());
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
        let err = client.search_brave("foo", Lang::Auto).await.unwrap_err();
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

#[tracing_test::traced_test]
#[tokio::test]
async fn invalid_success_bodies_fail_once_and_only_malformed_json_logs_a_parse_error() {
    let server = mock_server_or_skip!("brave::invalid_body");
    let client = client_at(&server.uri());
    for (query, body) in [
        ("foo", vec![b'x'; MAX_API_RESPONSE_BYTES + 1]),
        ("foobar", br#"{"web":"#.to_vec()),
    ] {
        server.reset().await;
        expect_get(
            &server,
            "/",
            1,
            ResponseTemplate::new(200).set_body_bytes(body),
        )
        .await;
        let err = client.search_brave(query, Lang::Auto).await.unwrap_err();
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
