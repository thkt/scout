use crate::test_support::{
    any_path, body_ok, checked_requests, expect_get, expect_route, expect_sequence,
    https_fixture_client, json_ok, mock_server_or_skip, mount_get, ok_after_secs,
    recorded_requests,
};
use std::iter;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{MockServer, Request, ResponseTemplate};

use super::test_helpers::failed_lookup;
use super::{Scout, ScoutBuilder, ScoutError};
use crate::envelope::{CommandOutput, ErrorCode};
use crate::secret_source::Credential;

const BRAVE: (&str, &str) = ("BRAVE_SEARCH_API_KEY", "brave-mock-key");
const PARALLEL: (&str, &str) = ("PARALLEL_API_KEY", "parallel-mock-key");
const QUERY: &str = "library release notes";
const ARTICLE: &str = "https://articles.example/first";
const SECOND_ARTICLE: &str = "https://articles.example/second";

struct Providers {
    brave: MockServer,
    parallel: MockServer,
}

macro_rules! providers_or_skip {
    () => {
        Providers {
            brave: mock_server_or_skip!("provider_tests::brave"),
            parallel: mock_server_or_skip!("provider_tests::parallel"),
        }
    };
}

impl Providers {
    fn builder(&self, secrets: &[(&'static str, &'static str)]) -> ScoutBuilder {
        ScoutBuilder {
            brave_endpoint: Some(format!("{}/res/v1/web/search", self.brave.uri())),
            parallel_endpoint: Some(format!("{}/v1/search", self.parallel.uri())),
            ..ScoutBuilder::with_secrets(secrets)
        }
    }

    async fn respond(&self, status: u16, results: bool) {
        for provider in ["brave", "parallel"] {
            let (server, verb, route) = self.endpoint(provider);
            server.reset().await;
            let rows = match (results, provider) {
                (false, _) => json!([]),
                (true, "brave") => json!([
                    {"url": ARTICLE, "title": "Notes", "description": "Brave snippet"},
                    {"url": SECOND_ARTICLE, "title": "  ", "description": "Previous release"}
                ]),
                _ => json!([
                    {"url": ARTICLE, "title": "Notes", "excerpts": ["Parallel snippet"]},
                    {"url": SECOND_ARTICLE, "title": null, "excerpts": ["Previous release"]}
                ]),
            };
            let mut body = json!({"results": rows});
            if provider == "brave" {
                body = json!({"web": body});
            }
            let route = any_path(verb).and(path(route));
            expect_route(
                server,
                route,
                ..,
                ResponseTemplate::new(status).set_body_json(body),
            )
            .await;
        }
    }

    fn endpoint(&self, provider: &str) -> (&MockServer, &'static str, &'static str) {
        match provider {
            "brave" => (&self.brave, "GET", "/res/v1/web/search"),
            "parallel" => (&self.parallel, "POST", "/v1/search"),
            _ => panic!("unknown test provider {provider}"),
        }
    }

    async fn requests(&self, provider: &str, count: usize) -> Vec<Request> {
        let (active, verb, endpoint) = self.endpoint(provider);
        let (idle, other_key) = if provider == "brave" {
            (&self.parallel, "x-api-key")
        } else {
            (&self.brave, "x-subscription-token")
        };
        checked_requests(idle, 0).await;
        let requests = checked_requests(active, count).await;
        for r in &requests {
            assert_eq!(r.method.as_str(), verb);
            assert_eq!(r.url.path(), endpoint);
            assert!(!r.headers.contains_key(other_key));
        }
        requests
    }

    async fn parallel_batches(&self, responses: impl IntoIterator<Item = ResponseTemplate>) {
        expect_sequence(
            &self.parallel,
            || any_path("POST").and(path("/v1/search")),
            responses,
        )
        .await;
    }

    fn with_pages(&self, http: &reqwest::Client) -> Scout {
        self.builder(&[BRAVE, PARALLEL])
            .with_page_client(http.clone())
            .build()
    }
}

impl Scout {
    async fn run_query(
        &self,
        selected: Option<&str>,
        language: Option<&str>,
    ) -> Result<CommandOutput, ScoutError> {
        let mut args = vec!["search", QUERY];
        if let Some(provider) = selected {
            args.extend(["--provider", provider]);
        }
        if let Some(lang) = language {
            args.extend(["--lang", lang]);
        }
        self.run_cli(args).await
    }
}

#[tokio::test]
async fn key_combinations_and_explicit_selection_send_only_to_the_selected_provider() {
    let servers = providers_or_skip!();
    let alternate = [
        (BRAVE.0, "brave-fixture-key"),
        (PARALLEL.0, "parallel-fixture-key"),
    ];
    for (secrets, default) in [
        (&[][..], None),
        (&[BRAVE], Some("brave")),
        (&[PARALLEL], Some("parallel")),
        (&[BRAVE, PARALLEL], Some("parallel")),
        (&alternate, Some("parallel")),
    ] {
        for explicit in [None, Some("brave"), Some("parallel")] {
            servers.respond(200, false).await;
            if secrets == alternate {
                servers.brave.reset().await;
                mount_get(&servers.brave, "/res/v1/web/search", json_ok(json!({}))).await;
            }
            let scout = servers.builder(secrets).build();
            assert_eq!(
                scout.parallel_endpoint.as_deref().unwrap(),
                format!("{}/v1/search", servers.parallel.uri())
            );
            let result = scout.run_query(explicit, None).await;
            let selected = explicit.or(default).unwrap_or("parallel");
            let (key, header) = if selected == "brave" {
                (BRAVE.0, "x-subscription-token")
            } else {
                (PARALLEL.0, "x-api-key")
            };
            if let Some((_, value)) = secrets.iter().find(|(name, _)| *name == key) {
                let requests = servers.requests(selected, 1).await;
                assert!(requests.iter().all(|r| r.headers[header] == *value));
                let output = result.unwrap();
                assert_eq!(output.data()["sources"], json!([]));
                assert!(output.degraded_reasons().is_empty());
            } else {
                servers.requests(selected, 0).await;
                let error = result.unwrap_err();
                error.assert_kind(ErrorCode::UsageError);
                for (provider, key) in [("parallel", PARALLEL.0), ("brave", BRAVE.0)] {
                    assert_eq!(
                        error.message().contains(key),
                        explicit.is_none_or(|p| p == provider),
                        "{error}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn each_provider_preserves_source_data_and_language_preferences() {
    let servers = providers_or_skip!();
    let pages = mock_server_or_skip!("provider_tests::pages");
    let client = https_fixture_client(&pages, &["articles.example"]).await;
    for provider in ["brave", "parallel"] {
        let (snippet, second_title) = if provider == "brave" {
            ("Brave snippet", "  ")
        } else {
            ("Parallel snippet", "")
        };
        for (language, objective) in [
            (None, None),
            (Some("ja"), Some("Prefer sources written in Japanese.")),
            (Some("en"), Some("Prefer sources written in English.")),
        ] {
            servers.respond(200, true).await;
            pages.reset().await;
            let scout = servers.with_pages(&client);
            let output = scout.run_query(Some(provider), language).await.unwrap();
            assert_eq!(
                output.data()["sources"],
                json!([
                    {"url": ARTICLE, "title": "Notes", "description": snippet},
                    {"url": SECOND_ARTICLE, "title": second_title, "description": "Previous release"}
                ])
            );
            assert_eq!(output.markdown(), format!("{ARTICLE}\n{SECOND_ARTICLE}"));
            checked_requests(&pages, 0).await;

            let req = &servers.requests(provider, 1).await[0];
            if provider == "brave" {
                assert_eq!(req.headers["x-subscription-token"], BRAVE.1);
                let mut expected = vec![("q".into(), QUERY.into())];
                if let Some(language) = language {
                    expected.push(("search_lang".into(), language.into()));
                }
                assert_eq!(req.url.query_pairs().collect::<Vec<_>>(), expected);
            } else {
                assert_eq!(req.headers["x-api-key"], PARALLEL.1);
                let body: Value = req.body_json().unwrap();
                assert_eq!(body["mode"], "fast");
                assert_eq!(body["search_queries"], json!([QUERY]));
                assert_eq!(body.get("objective"), objective.map(Value::from).as_ref());
            }
        }
    }
}

fn parallel_page(route: &str) -> Value {
    json!({"url": format!("https://articles.example/{route}"), "title": route, "excerpts": []})
}

#[tokio::test]
async fn parallel_search_sends_one_request_and_drops_a_query_variant_only_when_page_identity_matches()
 {
    let servers = providers_or_skip!();
    let pages = mock_server_or_skip!("provider_tests::duplicates");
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
        servers.parallel.reset().await;
        pages.reset().await;
        let mut first = vec![parallel_page("repo"), variant.clone()];
        first.extend(others.iter().cloned());
        servers
            .parallel_batches([json_ok(json!({"results": first}))])
            .await;
        expect_get(
            &pages,
            "/repo",
            2,
            body_ok(format!("<html><head>{head}</head></html>"), "text/html"),
        )
        .await;
        let scout = servers
            .builder(&[PARALLEL])
            .with_page_client(fixture.clone())
            .build();
        let result = scout.run_query(None, None).await.unwrap();
        let expected: Vec<_> = iter::once(parallel_page("repo"))
            .chain((!merged).then(|| variant.clone()))
            .chain(others.iter().cloned())
            .map(|source| source["url"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(result.markdown(), expected.join("\n"), "{head}");
        assert_eq!(result.urls("sources"), expected, "{head}");
        servers.requests("parallel", 1).await;
        checked_requests(&pages, 2).await;
    }
}

#[tokio::test]
async fn failed_searches_name_the_actual_provider_without_contacting_the_other() {
    let servers = providers_or_skip!();
    for (explicit, selected) in [(None, "parallel"), (Some("brave"), "brave")] {
        for status in [401, 503] {
            servers.respond(status, false).await;
            let scout = servers.builder(&[BRAVE, PARALLEL]).build();
            let result = scout.run_query(explicit, None).await;
            let attempts = if status == 503 { 3 } else { 1 };
            servers.requests(selected, attempts).await;
            let error = result.unwrap_err();
            error.assert_kind(if status == 401 {
                ErrorCode::UsageError
            } else {
                ErrorCode::TempFailure
            });
            assert!(
                error.message().to_lowercase().contains(selected),
                "{}",
                error.message()
            );
        }
    }
}

#[tokio::test]
async fn timeout_after_selection_names_the_provider_during_search() {
    let budget = Duration::from_millis(300);
    let stalled = ok_after_secs(30);
    for (selected, provider) in [(Some("brave"), "Brave"), (None, "Parallel")] {
        let servers = providers_or_skip!();
        let name = selected.unwrap_or("parallel");
        let (server, verb, _) = servers.endpoint(name);
        expect_route(server, any_path(verb), 1, stalled.clone()).await;
        let mut scout = servers.builder(&[BRAVE, PARALLEL]).build();
        scout.config.search_timeout = budget;
        let error = scout.run_query(selected, None).await.unwrap_err();
        assert_eq!(error.error_kind(), ErrorCode::Timeout);
        assert_eq!(
            error.message(),
            format!("{provider} search timed out after 0s")
        );
        servers.requests(name, 1).await;
    }
}

#[tokio::test]
async fn failed_search_credential_lookup_is_reported_before_any_provider_is_contacted() {
    let servers = providers_or_skip!();
    for (failed, key, name) in [
        (Credential::Parallel, PARALLEL.0, "parallel"),
        (Credential::Brave, BRAVE.0, "brave"),
    ] {
        for selected in [None, Some(name)] {
            let scout = ScoutBuilder {
                source: Some(failed_lookup(failed)),
                ..servers.builder(&[])
            }
            .build();
            let error = scout.run_query(selected, None).await.unwrap_err();
            assert_eq!(error.error_kind(), ErrorCode::IoError, "{error}");
            assert!(error.message().contains(key), "{error}");
            assert!(error.message().contains("test lookup denied"), "{error}");
            servers.requests(name, 0).await;
        }
    }
}

#[tokio::test]
async fn search_clients_follow_same_origin_redirects_and_stop_before_a_different_origin() {
    let servers = providers_or_skip!();
    let other = mock_server_or_skip!("provider_tests::outside_origin");
    for (provider, empty) in [
        ("brave", json!({"web":{"results":[]}})),
        ("parallel", json!({"results":[]})),
    ] {
        let (server, verb, entry) = servers.endpoint(provider);
        for local in [true, false] {
            server.reset().await;
            let next = if local {
                "/same-origin".to_owned()
            } else {
                other.uri()
            };
            let redirect = ResponseTemplate::new(307).insert_header("Location", next);
            for (route, count, response) in [
                (entry, 1, redirect),
                ("/same-origin", u64::from(local), json_ok(&empty)),
            ] {
                let route = any_path(verb).and(path(route));
                expect_route(server, route, count, response).await;
            }
            let scout = servers.builder(&[BRAVE, PARALLEL]).build();
            let result = scout.run_query(Some(provider), None).await;
            if local {
                assert_eq!(result.unwrap().data()["sources"], json!([]));
            } else {
                assert!(result.is_err());
            }
            server.verify().await;
            checked_requests(&other, 0).await;
        }
    }
}

#[tokio::test]
async fn parallel_fast_auto_leaves_language_open_for_mixed_queries() {
    let servers = providers_or_skip!();
    servers.respond(200, false).await;
    let scout = servers.builder(&[PARALLEL]).build();
    for query in [
        "Rust Kani 形式検証 使い方",
        "AIエージェント 評価 eval ハーネス 設計",
    ] {
        scout.run_cli(["search", query]).await.unwrap();
        let requests = recorded_requests(&servers.parallel).await;
        let body: Value = requests.last().unwrap().body_json().unwrap();
        assert_eq!(body["search_queries"], json!([query]));
        assert_eq!(body["mode"], "fast");
        assert!(body.get("objective").is_none());
    }
}
