use crate::test_support::{expect_retry, json_ok, mock_server_or_skip, test_client};
use std::assert_matches;

use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use super::*;

fn client_at(uri: &str) -> ParallelClient {
    ParallelClient::new(
        test_client(),
        Redacted::new("parallel-test").unwrap(),
        RetryPolicy::new(2, Clock::System),
    )
    .at_base_url(uri)
}

#[tokio::test]
async fn refill_objective_skips_an_oversized_url_and_fits_the_next_url_with_its_newline() {
    let server = mock_server_or_skip!("parallel::objective_bytes");
    Mock::given(method("POST"))
        .respond_with(json_ok(json!({"results":[]})))
        .expect(1)
        .mount(&server)
        .await;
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
    let request = &server.received_requests().await.unwrap()[0];
    let payload: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(payload["objective"], format!("{prefix}\n{fitting}"));
}

#[tokio::test]
async fn rate_limit_preserves_retry_after_and_skips_an_excessive_wait() {
    let server = mock_server_or_skip!("parallel::rate_limit");
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "301"))
        .expect(1)
        .mount(&server)
        .await;

    let error = client_at(&server.uri())
        .search("docs", Lang::Auto, None)
        .await
        .unwrap_err();
    let classification = error.classify();
    assert_eq!(classification.kind, ErrorCode::TempFailure);
    assert_eq!(classification.retry_after, Some(301));
}

#[tokio::test]
async fn retry_replays_identical_serialized_query_and_headers() {
    let server = mock_server_or_skip!("parallel::replay");
    expect_retry(
        &server,
        || Mock::given(method("POST")),
        ResponseTemplate::new(429).insert_header("Retry-After", "0"),
        json_ok(json!({"results":[]})),
    )
    .await;
    client_at(&server.uri())
        .search("cat \"猫\"\n", Lang::Ja, None)
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let expected = r#"{"mode":"fast","objective":"Prefer sources written in Japanese.","search_queries":["cat \"猫\"\n"]}"#;
    for request in requests {
        assert_eq!(request.body, expected.as_bytes());
        assert_eq!(request.headers["content-type"], "application/json");
        assert_eq!(request.headers["x-api-key"], "parallel-test");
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
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .expect(1)
            .mount(&server)
            .await;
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
    Mock::given(method("POST"))
        .respond_with(json_ok(json!({"results":[
            {"url":"", "title":"Discard", "excerpts":[]},
            {"url":"https://one.example/%0A", "title":null, "excerpts":["first excerpt","second excerpt"]},
            {"url":"https://bad.example/\nsecond", "title":"Discard", "excerpts":[]},
            {"url":"https://bad.example/\rsecond", "title":"Discard", "excerpts":[]}
        ]})))
        .expect(1).mount(&server).await;

    let (results, _) = client_at(&server.uri())
        .search("docs", Lang::Auto, None)
        .await
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://one.example/%0A");
    assert!(results[0].title.is_empty());
    assert_eq!(results[0].description, "first excerpt\n\nsecond excerpt");
}

#[tokio::test]
async fn objective_and_query_bytes_follow_the_selected_language() {
    let server = mock_server_or_skip!("parallel::wire_language");
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"results":[]}"#))
        .expect(3)
        .mount(&server)
        .await;
    let client = client_at(&server.uri());
    for lang in [Lang::Auto, Lang::En, Lang::Ja] {
        client.search("é\t\\\"猫", lang, None).await.unwrap();
    }
    let requests = server.received_requests().await.unwrap();
    for (request, expected) in requests.iter().zip([
        r#"{"mode":"fast","search_queries":["é\t\\\"猫"]}"#,
        r#"{"mode":"fast","objective":"Prefer sources written in English.","search_queries":["é\t\\\"猫"]}"#,
        r#"{"mode":"fast","objective":"Prefer sources written in Japanese.","search_queries":["é\t\\\"猫"]}"#,
    ]) {
        assert_eq!(request.body, expected.as_bytes());
    }
}
