use crate::test_support::{
    any_path, bytes_ok, checked_requests, expect_route, expect_sequence, json_ok,
    mock_server_or_skip, rate_limited_after, test_client,
};
use serde_json::json;
use std::assert_matches;

use wiremock::{MockServer, ResponseTemplate};

use super::*;

fn client_at(uri: &str) -> ParallelClient {
    let client = ParallelClient::new(
        test_client(),
        Redacted::new("parallel-test").unwrap(),
        RetryPolicy::DEFAULT,
    );
    assert_eq!(
        client.endpoint.as_str(),
        "https://api.parallel.ai/v1/search"
    );
    client.with_test_endpoint(Some(uri))
}

async fn search(
    client: &ParallelClient,
    queries: &[&str],
    objective: Option<&str>,
    lang: Lang,
) -> Result<Vec<SearchResult>, ParallelError> {
    let queries: Vec<String> = queries.iter().map(|&query| query.to_owned()).collect();
    let request = SearchRequest {
        queries: &queries,
        objective,
        lang,
        include_descriptions: true,
    };
    client.search(&request).await
}

async fn expect_post(server: &MockServer, count: u64, response: ResponseTemplate) {
    expect_route(server, any_path("POST"), count, response).await;
}

#[tokio::test]
async fn rate_limit_preserves_the_hint_when_the_wait_exceeds_budget() {
    let server = mock_server_or_skip!("parallel::rate_limit");
    expect_post(&server, 1, rate_limited_after(301)).await;
    let error = search(&client_at(&server.uri()), &["docs"], None, Lang::Auto)
        .await
        .unwrap_err();
    assert_matches!(error, ParallelError::RateLimited { retry_after } if retry_after == Some(301));
    let classification = error.classify();
    assert_eq!(classification.kind, ErrorCode::TempFailure);
    assert_eq!(classification.retry_after, Some(301));
    server.verify().await;
}

#[tokio::test]
async fn retry_replays_identical_serialized_query_and_headers() {
    let server = mock_server_or_skip!("parallel::wire_requests");
    let client = client_at(&server.uri());
    for (query, quoted, retry) in [
        ("é\t\\\"猫", r#""é\t\\\"猫""#, false),
        ("cat \"猫\"\n", r#""cat \"猫\"\n""#, true),
    ] {
        let goal = Some("Official API pages, not tutorials.");
        for (stated, lang, objective) in [
            (None, Lang::Auto, ""),
            (
                None,
                Lang::En,
                r#","objective":"Prefer sources written in English.""#,
            ),
            (
                None,
                Lang::Ja,
                r#","objective":"Prefer sources written in Japanese.""#,
            ),
            (
                goal,
                Lang::Auto,
                r#","objective":"Official API pages, not tutorials.""#,
            ),
            (
                goal,
                Lang::Ja,
                r#","objective":"Official API pages, not tutorials. Prefer sources written in Japanese.""#,
            ),
        ] {
            let expected = format!(r#"{{"mode":"fast"{objective},"search_queries":[{quoted}]}}"#);
            server.reset().await;
            let success = json_ok(json!({"results":[]}));
            let limited = retry.then(|| rate_limited_after(0));
            expect_sequence(
                &server,
                || any_path("POST"),
                limited.into_iter().chain([success]),
            )
            .await;
            search(&client, &[query], stated, lang).await.unwrap();
            let requests = checked_requests(&server, 1 + usize::from(retry)).await;
            for request in requests {
                assert_eq!(request.body, expected.as_bytes());
                assert_eq!(request.headers["content-type"], "application/json");
                assert_eq!(request.headers["x-api-key"], "parallel-test");
            }
        }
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
        expect_post(&server, 1, bytes_ok(body)).await;
        let error = search(&client, &["docs"], None, Lang::Auto)
            .await
            .unwrap_err();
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

    let results = search(&client_at(&server.uri()), &["docs"], None, Lang::Auto)
        .await
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://one.example/%0A");
    assert!(results[0].title.is_empty());
    assert_eq!(results[0].description, "first excerpt\n\nsecond excerpt");
}

#[tokio::test]
async fn every_keyword_query_is_sent_in_the_given_order() {
    let server = mock_server_or_skip!("parallel::keyword_queries");
    expect_post(&server, 1, json_ok(json!({"results":[]}))).await;
    let queries = ["tokio select cancel", "cancel safety futures", "async drop"];
    search(&client_at(&server.uri()), &queries, None, Lang::Auto)
        .await
        .unwrap();
    let payload: serde_json::Value = checked_requests(&server, 1).await[0].body_json().unwrap();
    assert_eq!(payload["search_queries"], json!(queries));
}

#[tokio::test]
async fn url_only_search_keeps_titles_for_deduplication_without_building_descriptions() {
    let server = mock_server_or_skip!("parallel::url_only");
    let rows =
        json!({"results":[{"url":"https://docs.example/", "title":"Docs", "excerpts":["a","b"]}]});
    expect_post(&server, 1, json_ok(rows)).await;
    let request = SearchRequest {
        queries: &["docs".into()],
        objective: None,
        lang: Lang::Auto,
        include_descriptions: false,
    };
    let results = client_at(&server.uri()).search(&request).await.unwrap();
    assert_eq!(results[0].title, "Docs");
    assert!(results[0].description.is_empty());
}
