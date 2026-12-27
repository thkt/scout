use super::ScoutBuilder;
use crate::envelope::ErrorCode;
use crate::secret_source::SecretLookupError;
use crate::test_support::{
    any_path, body_ok, checked_requests, expect_get, expect_route, https_fixture_client, json_ok,
    mock_server_or_skip, recorded_requests,
};
use serde_json::{Value, json};
use std::iter;
use wiremock::ResponseTemplate;
use wiremock::matchers::path;

const QUERY: &str = "library release notes";
const ARTICLE: &str = "https://articles.example/first";
const SECOND_ARTICLE: &str = "https://articles.example/second";

#[tokio::test]
async fn parallel_preserves_source_data_and_language_preferences() {
    let server = mock_server_or_skip!("parallel_search");
    let pages = mock_server_or_skip!("parallel_pages");
    let client = https_fixture_client(&pages, &["articles.example"]).await;
    let scout = ScoutBuilder::with_parallel_endpoint(server.uri())
        .with_page_client(client)
        .build();
    for (language, objective) in [
        (None, None),
        (Some("ja"), Some("Prefer sources written in Japanese.")),
        (Some("en"), Some("Prefer sources written in English.")),
    ] {
        server.reset().await;
        expect_route(
            &server,
            any_path("POST"),
            1,
            json_ok(json!({"results":[
                {"url": ARTICLE, "title": "Notes", "excerpts": ["Parallel snippet"]},
                {"url": SECOND_ARTICLE, "title": null, "excerpts": ["Previous release"]}
            ]})),
        )
        .await;
        let mut args = vec!["search", QUERY];
        if let Some(lang) = language {
            args.extend(["--lang", lang]);
        }
        let output = scout.run_cli(args).await.unwrap();
        assert_eq!(
            output.data()["sources"],
            json!([
                {"url": ARTICLE, "title": "Notes", "description": "Parallel snippet"},
                {"url": SECOND_ARTICLE, "title": "", "description": "Previous release"}
            ])
        );
        assert_eq!(output.markdown(), format!("{ARTICLE}\n{SECOND_ARTICLE}"));
        checked_requests(&pages, 0).await;

        let req = &checked_requests(&server, 1).await[0];
        assert_eq!(req.headers["x-api-key"], "test-key");
        let body: Value = req.body_json().unwrap();
        assert_eq!(body["mode"], "fast");
        assert_eq!(body["search_queries"], json!([QUERY]));
        assert_eq!(body.get("objective"), objective.map(Value::from).as_ref());
    }
}

fn parallel_page(route: &str) -> Value {
    json!({"url": format!("https://articles.example/{route}"), "title": route, "excerpts": []})
}

#[tokio::test]
async fn parallel_merges_query_variants_only_when_page_identity_matches() {
    let server = mock_server_or_skip!("parallel_search");
    let pages = mock_server_or_skip!("search_tests::duplicates");
    let fixture = https_fixture_client(&pages, &["articles.example"]).await;
    let variant = parallel_page("repo?from_theconsensus=1");
    let others: Vec<_> = (2..=9)
        .map(|n| parallel_page(&format!("page-{n}")))
        .collect();
    for (head, merged) in [
        ("<link rel='canonical' href='/repo'>", true),
        (
            "<meta property='og:url' content='https://articles.example/repo'>",
            true,
        ),
        (
            "<meta property='og:url' content='https://articles.example/'>",
            false,
        ),
        ("", false),
    ] {
        server.reset().await;
        pages.reset().await;
        let mut first = vec![parallel_page("repo"), variant.clone()];
        first.extend(others.iter().cloned());
        expect_route(
            &server,
            any_path("POST"),
            1,
            json_ok(json!({"results":first})),
        )
        .await;
        expect_get(
            &pages,
            "/repo",
            2,
            body_ok(format!("<html><head>{head}</head></html>"), "text/html"),
        )
        .await;
        let scout = ScoutBuilder::with_parallel_endpoint(server.uri())
            .with_page_client(fixture.clone())
            .build();
        let result = scout.run_cli(["search", QUERY]).await.unwrap();
        let expected: Vec<_> = iter::once(parallel_page("repo"))
            .chain((!merged).then(|| variant.clone()))
            .chain(others.iter().cloned())
            .map(|source| source["url"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(result.markdown(), expected.join("\n"), "{head}");
        let urls: Vec<_> = result.data()["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["url"].as_str().unwrap())
            .collect();
        assert_eq!(urls, expected, "{head}");
        checked_requests(&server, 1).await;
        checked_requests(&pages, 2).await;
    }
}

#[tokio::test]
async fn failed_searches_retry_only_temporary_errors() {
    let server = mock_server_or_skip!("parallel_errors");
    let mut scout = ScoutBuilder::with_parallel_endpoint(server.uri()).build();
    scout.config.retry.skip_backoff = true;
    for (status, attempts, kind) in [
        (401, 1, ErrorCode::UsageError),
        (503, 3, ErrorCode::TempFailure),
    ] {
        server.reset().await;
        expect_route(
            &server,
            any_path("POST"),
            attempts,
            ResponseTemplate::new(status),
        )
        .await;
        let err = scout.run_cli(["search", QUERY]).await.unwrap_err();
        err.assert_kind(kind);
        assert!(err.message().contains("Parallel"));
        server.verify().await;
    }
}

#[tokio::test]
async fn failed_credential_lookup_stops_before_search() {
    let server = mock_server_or_skip!("parallel_lookup");
    let scout = ScoutBuilder {
        source: Some(Box::new(|| {
            Box::pin(async { Err(SecretLookupError::new("test lookup denied")) })
        })),
        ..ScoutBuilder::with_parallel_endpoint(server.uri())
    }
    .build();
    let err = scout.run_cli(["search", QUERY]).await.unwrap_err();
    err.assert_kind(ErrorCode::IoError);
    assert!(err.message().contains("PARALLEL_API_KEY"));
    checked_requests(&server, 0).await;
}

#[tokio::test]
async fn search_follows_only_same_origin_redirects() {
    let server = &mock_server_or_skip!("parallel_redirect");
    let other = mock_server_or_skip!("parallel_other");
    for local in [true, false] {
        server.reset().await;
        let next = if local {
            "/same-origin".to_owned()
        } else {
            other.uri()
        };
        let redirect = ResponseTemplate::new(307).insert_header("Location", next);
        for (route, count, response) in [
            ("/", 1, redirect),
            (
                "/same-origin",
                u64::from(local),
                json_ok(json!({"results":[]})),
            ),
        ] {
            let route = any_path("POST").and(path(route));
            expect_route(server, route, count, response).await;
        }
        let scout = ScoutBuilder::with_parallel_endpoint(server.uri()).build();
        let result = scout.run_cli(["search", QUERY]).await;
        if local {
            assert_eq!(result.unwrap().data()["sources"], json!([]));
        } else {
            assert!(result.is_err());
        }
        server.verify().await;
        checked_requests(&other, 0).await;
    }
}

#[tokio::test]
async fn parallel_fast_auto_leaves_language_open_for_mixed_queries() {
    let server = mock_server_or_skip!("parallel_auto");
    expect_route(&server, any_path("POST"), 2, json_ok(json!({"results":[]}))).await;
    let scout = ScoutBuilder::with_parallel_endpoint(server.uri()).build();
    for query in [
        "Rust Kani 形式検証 使い方",
        "AIエージェント 評価 eval ハーネス 設計",
    ] {
        scout.run_cli(["search", query]).await.unwrap();
        let requests = recorded_requests(&server).await;
        let body: Value = requests.last().unwrap().body_json().unwrap();
        assert_eq!(body["search_queries"], json!([query]));
        assert_eq!(body["mode"], "fast");
        assert!(body.get("objective").is_none());
    }
}
