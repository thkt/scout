use std::assert_matches;

use super::*;
use crate::test_support::test_client;
use crate::test_support::try_spawn_mock_server;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

fn ok_body() -> serde_json::Value {
    serde_json::json!({
        "web": {
            "results": [
                {"url": "https://example.com", "title": "Example", "description": "snippet"}
            ]
        }
    })
}

/// [T-BC001] [T-BC002] [T-BC003] [T-BC004] [T-BC005] [T-BC-LOG001]
/// [T-SL004] [T-SL005] [T-SL006] Observe the language, endpoint, header
/// and completion metadata on the request that returns the results.
#[tracing_test::traced_test]
#[tokio::test]
async fn search_request_for_each_language() {
    let Some(server) = try_spawn_mock_server("brave::http").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/"))
        .and(header("X-Subscription-Token", "test-key"))
        .and(query_param("q", "foo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ok_body()))
        .expect(3)
        .mount(&server)
        .await;

    let client = BraveClient::with_base_url(test_client(), &server.uri());
    for lang in [Lang::Auto, Lang::Ja, Lang::En] {
        let result = crate::search::engine::SearchResults::lookup(&client, "foo", lang)
            .await
            .unwrap();
        assert_eq!(result.sources.len(), 1);
        assert_eq!(result.sources[0].url, "https://example.com");
        if matches!(lang, Lang::Auto) {
            for expected in [
                "Brave search dispatching",
                "Brave search complete",
                "result_count=1",
                "elapsed_ms",
            ] {
                assert!(logs_contain(expected), "missing log field: {expected}");
            }
        }
    }
    let requests = server.received_requests().await.unwrap();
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

/// [T-BC006] [T-BC027] The first retryable status is followed by actual success.
#[tokio::test]
async fn search_retries_then_reads_the_successful_response() {
    let Some(server) = try_spawn_mock_server("brave::retry_success").await else {
        return;
    };
    let client = BraveClient::with_base_url(test_client(), &server.uri());
    for response in [
        ResponseTemplate::new(429).insert_header("Retry-After", "0"),
        ResponseTemplate::new(408).set_body_string("request timeout"),
    ] {
        server.reset().await;
        Mock::given(method("GET"))
            .respond_with(response)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok_body()))
            .mount(&server)
            .await;
        assert_eq!(client.search("foo", Lang::Auto).await.unwrap().len(), 1);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }
}

/// [T-BC007] [T-BC008] [T-BC023] [T-BC026] [T-BC029] Error payloads and
/// diagnostics survive retries; caller errors stop at the first request.
#[tracing_test::traced_test]
#[tokio::test]
async fn persistent_status_returns_the_expected_error_and_request_count() {
    let Some(server) = try_spawn_mock_server("brave::http_failures").await else {
        return;
    };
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
        Mock::given(method("GET"))
            .respond_with(response)
            .mount(&server)
            .await;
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
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            attempts,
            "{status}"
        );
    }
    assert!(logs_contain("delay_ms=1000"));
}

/// [T-BC-CAP001] An oversized successful payload returns ResponseTooLarge
/// after one request; retry cannot shrink a contract-violating response.
#[tokio::test]
async fn search_oversized_body_returns_too_large() {
    let Some(server) = try_spawn_mock_server("brave::http").await else {
        return;
    };
    // 1 MiB + 1 byte trips the cap regardless of pre-check vs chunk path.
    let body = vec![b'x'; MAX_API_RESPONSE_BYTES + 1];
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .expect(1)
        .mount(&server)
        .await;

    let client = BraveClient::with_base_url(test_client(), &server.uri());
    let result = client.search("foo", Lang::Auto).await;
    assert_matches!(
        result,
        Err(BraveError::ResponseTooLarge),
        "expected ResponseTooLarge, got: {result:?}"
    );
}

/// [T-BC024] [T-BC-LOG002] A malformed response preserves the parse
/// diagnostic and logs the query length.
#[tracing_test::traced_test]
#[tokio::test]
async fn malformed_json_returns_and_logs_the_parse_error() {
    let Some(server) = try_spawn_mock_server("brave::http").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"web\":"))
        .mount(&server)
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
    assert!(
        logs_contain("Brave search response parse failed"),
        "expected the parse-failure WARN event"
    );
    assert!(logs_contain("WARN"), "event level should be WARN");
    assert!(
        logs_contain("query_len=6"),
        "event should carry query_len (length, not the raw query)"
    );
    assert!(
        logs_contain("error="),
        "event should carry the serde error field"
    );
}

/// [T-BC030] `build_url` on the production base appends `q` and then
/// `search_lang` as form-encoded query pairs, and an empty query still sends
/// `q=`.
#[test]
fn build_url_appends_form_encoded_pairs_to_the_production_base() {
    let base = api_base();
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
