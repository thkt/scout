use crate::test_support::{
    expect_retry, json_ok, mock_server_or_skip, recorded_requests, test_client,
};
use std::assert_matches;

use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

fn client_at(uri: &str) -> ParallelClient {
    ParallelClient::new(
        test_client(),
        Redacted::new("parallel-test").unwrap(),
        RetryPolicy::new(2, Clock::System),
    )
    .at_base_url(uri)
}

async fn expect_post(server: &MockServer, count: u64, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .respond_with(response)
        .expect(count)
        .mount(server)
        .await;
}

#[tokio::test]
async fn refill_objective_skips_an_oversized_url_and_fits_the_next_url_with_its_newline() {
    let server = mock_server_or_skip!("parallel::objective_bytes");
    expect_post(&server, 1, json_ok(json!({"results":[]}))).await;
    let prefix = "Find additional distinct pages relevant to the original search. Prefer pages other than the following URLs:";
    let mut fitting = "https://example.com/猫/".to_owned();
    fitting.push_str(&"x".repeat(5000 - prefix.len() - 1 - fitting.len()));
    let previous = [format!("{fitting}x"), fitting.clone()].map(|url| SearchResult {
        url,
        title: String::new(),
        description: String::new(),
    });
    let refill = SearchRefill {
        previous: &previous,
        session_id: None,
    };
    client_at(&server.uri())
        .search("docs", Lang::Auto, Some(refill))
        .await
        .unwrap();
    let request = &recorded_requests(&server).await[0];
    let payload: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(payload["objective"], format!("{prefix}\n{fitting}"));
}

#[tokio::test]
async fn rate_limit_preserves_the_hint_when_the_wait_exceeds_budget_or_refill_is_single_attempt() {
    let server = mock_server_or_skip!("parallel::rate_limit");
    let client = client_at(&server.uri());
    for (seconds, refill) in [
        (301, None),
        (
            0,
            Some(SearchRefill {
                previous: &[],
                session_id: None,
            }),
        ),
    ] {
        server.reset().await;
        expect_post(
            &server,
            1,
            ResponseTemplate::new(429).insert_header("Retry-After", seconds.to_string()),
        )
        .await;
        let error = client.search("docs", Lang::Auto, refill).await.unwrap_err();
        assert_matches!(error, ParallelError::RateLimited { retry_after } if retry_after == Some(seconds));
        let classification = error.classify();
        assert_eq!(classification.kind, ErrorCode::TempFailure);
        assert_eq!(classification.retry_after, Some(seconds));
        server.verify().await;
    }
}

#[tokio::test]
async fn retry_replays_identical_serialized_query_and_headers() {
    let server = mock_server_or_skip!("parallel::wire_requests");
    let client = client_at(&server.uri());
    let query = "é\t\\\"猫";
    for (query, lang, retry, expected) in [
        (
            query,
            Lang::Auto,
            false,
            r#"{"mode":"fast","search_queries":["é\t\\\"猫"]}"#,
        ),
        (
            query,
            Lang::En,
            false,
            r#"{"mode":"fast","objective":"Prefer sources written in English.","search_queries":["é\t\\\"猫"]}"#,
        ),
        (
            query,
            Lang::Ja,
            false,
            r#"{"mode":"fast","objective":"Prefer sources written in Japanese.","search_queries":["é\t\\\"猫"]}"#,
        ),
        (
            "cat \"猫\"\n",
            Lang::Ja,
            true,
            r#"{"mode":"fast","objective":"Prefer sources written in Japanese.","search_queries":["cat \"猫\"\n"]}"#,
        ),
    ] {
        server.reset().await;
        let success = json_ok(json!({"results":[]}));
        if retry {
            expect_retry(
                &server,
                || Mock::given(method("POST")),
                ResponseTemplate::new(429).insert_header("Retry-After", "0"),
                success,
            )
            .await;
        } else {
            expect_post(&server, 1, success).await;
        }
        client.search(query, lang, None).await.unwrap();
        let requests = recorded_requests(&server).await;
        assert_eq!(requests.len(), 1 + usize::from(retry));
        for request in requests {
            assert_eq!(request.body, expected.as_bytes());
            assert_eq!(request.headers["content-type"], "application/json");
            assert_eq!(request.headers["x-api-key"], "parallel-test");
        }
        server.verify().await;
    }
}

#[tokio::test]
async fn invalid_success_bodies_report_internal_errors_after_one_request() {
    let server = mock_server_or_skip!("parallel::invalid_body");
    let client = client_at(&server.uri());
    for (oversized, body) in [
        (false, b"{".to_vec()),
        (
            false,
            br#"{"results":[{"url":"ok","excerpts":["first"]},{"url":"","excerpts":3}]}"#.to_vec(),
        ),
        (false, br#"{"unknown":[]}"#.to_vec()),
        (true, vec![b'x'; MAX_API_RESPONSE_BYTES + 1]),
    ] {
        server.reset().await;
        expect_post(&server, 1, ResponseTemplate::new(200).set_body_bytes(body)).await;
        let error = client.search("docs", Lang::Auto, None).await.unwrap_err();
        assert_eq!(error.classify().kind, ErrorCode::Internal);
        if oversized {
            assert_matches!(error, ParallelError::ResponseTooLarge);
        } else {
            assert_matches!(error, ParallelError::ParseJson(_));
        }
        server.verify().await;
    }
}

#[tokio::test]
async fn results_preserve_excerpts_and_omit_urls_that_would_split_output_lines() {
    let server = mock_server_or_skip!("parallel::source_output");
    expect_post(&server, 1, json_ok(json!({"results":[
            {"url":"", "title":"Discard", "excerpts":[]},
            {"url":"https://one.example/%0A", "title":null, "excerpts":["first excerpt","second excerpt"]},
            {"url":"https://bad.example/\nsecond", "title":"Discard", "excerpts":[]},
            {"url":"https://bad.example/\rsecond", "title":"Discard", "excerpts":[]}
        ]}))).await;

    let (results, _) = client_at(&server.uri())
        .search("docs", Lang::Auto, None)
        .await
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://one.example/%0A");
    assert!(results[0].title.is_empty());
    assert_eq!(results[0].description, "first excerpt\n\nsecond excerpt");
}
