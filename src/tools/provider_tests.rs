use crate::test_support::{
    expect_get, https_fixture_client, json_ok, mock_server_or_skip, mount_get, recorded_requests,
};
use std::iter;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::test_helpers::failed_lookup;
use super::{Scout, ScoutBuilder, ScoutError};
use crate::envelope::{CommandOutput, ErrorCode};
use crate::secret_source::Credential;

const BRAVE: (&str, &str) = ("BRAVE_SEARCH_API_KEY", "brave-mock-key");
const PARALLEL: (&str, &str) = ("PARALLEL_API_KEY", "parallel-mock-key");
const QUERY: &str = "library release notes";
const ARTICLE: &str = "https://articles.example/first";
const OUTSIDE_DEPTH: &str = "https://articles.example/second";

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
        self.brave.reset().await;
        self.parallel.reset().await;
        let (brave, parallel) = if results {
            (
                json!([
                    {"url": ARTICLE, "title": "Notes", "description": "Brave snippet"},
                    {"url": OUTSIDE_DEPTH, "title": "  ", "description": "Previous release"}
                ]),
                json!([
                    {"url": ARTICLE, "title": "Notes", "excerpts": ["Parallel snippet"]},
                    {"url": OUTSIDE_DEPTH, "title": null, "excerpts": ["Previous release"]}
                ]),
            )
        } else {
            (json!([]), json!([]))
        };
        mount_get(
            &self.brave,
            "/res/v1/web/search",
            ResponseTemplate::new(status).set_body_json(json!({"web": {"results": brave}})),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/v1/search"))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({"results": parallel})))
            .mount(&self.parallel)
            .await;
    }

    async fn requests(&self, provider: &str, count: usize) -> Vec<Request> {
        let (active, idle, verb, endpoint, other_key) = match provider {
            "brave" => (
                &self.brave,
                &self.parallel,
                "GET",
                "/res/v1/web/search",
                "x-api-key",
            ),
            "parallel" => (
                &self.parallel,
                &self.brave,
                "POST",
                "/v1/search",
                "x-subscription-token",
            ),
            _ => panic!("unknown test provider {provider}"),
        };
        assert!(
            recorded_requests(idle).await.is_empty(),
            "{provider} contacted the other API"
        );
        let requests = recorded_requests(active).await;
        assert_eq!(requests.len(), count, "{provider}");
        for r in &requests {
            assert_eq!(r.method.as_str(), verb);
            assert_eq!(r.url.path(), endpoint);
            assert!(!r.headers.contains_key(other_key));
        }
        requests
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
        name: &str,
        selected: Option<&str>,
        language: Option<&str>,
    ) -> Result<CommandOutput, ScoutError> {
        let mut args = vec![name, QUERY];
        if name == "research" {
            args.extend(["--depth", "1"]);
        }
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
    for name in ["search", "research"] {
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
                    scout.parallel_endpoint.as_deref(),
                    Some(format!("{}/v1/search", servers.parallel.uri()).as_str())
                );
                let result = scout.run_query(name, explicit, None).await;
                let selected = explicit.or(default).unwrap_or("parallel");
                let (key, header) = if selected == "brave" {
                    (BRAVE.0, "x-subscription-token")
                } else {
                    (PARALLEL.0, "x-api-key")
                };
                if let Some((_, value)) = secrets.iter().find(|(name, _)| *name == key) {
                    let calls = 1 + usize::from(selected == "parallel" && name == "search");
                    let requests = servers.requests(selected, calls).await;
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
}

#[tokio::test]
async fn each_provider_preserves_source_data_fetches_and_language_preferences() {
    let servers = providers_or_skip!();
    let pages = mock_server_or_skip!("provider_tests::pages");
    let client = https_fixture_client(&pages, &["articles.example"]).await;
    for name in ["search", "research"] {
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
                mount_get(
                    &pages,
                    "/first",
                    ResponseTemplate::new(200)
                        .insert_header("Content-Type", "text/plain")
                        .set_body_string("Primary source body"),
                )
                .await;
                let scout = servers.with_pages(&client);
                let output = scout
                    .run_query(name, Some(provider), language)
                    .await
                    .unwrap();
                assert_eq!(
                    output.data()["sources"],
                    json!([
                        {"url": ARTICLE, "title": "Notes", "description": snippet},
                        {"url": OUTSIDE_DEPTH, "title": second_title, "description": "Previous release"}
                    ])
                );
                if name == "search" {
                    assert_eq!(output.markdown(), format!("{ARTICLE}\n{OUTSIDE_DEPTH}"));
                    assert!(recorded_requests(&pages).await.is_empty());
                } else {
                    assert_eq!(output.data()["fetched_pages"][0]["url"], ARTICLE);
                    assert!(output.markdown().contains("Primary source body"));
                    assert!(output.markdown().ends_with(&format!(
                        "## Sources\n\n- [Notes]({ARTICLE})\n- [{OUTSIDE_DEPTH}]({OUTSIDE_DEPTH})\n"
                    )));
                    assert_eq!(recorded_requests(&pages).await.len(), 1);
                }

                let calls = 1 + usize::from(provider == "parallel" && name == "search");
                let req = &servers.requests(provider, calls).await[0];
                if provider == "brave" {
                    assert_eq!(req.headers["x-subscription-token"], BRAVE.1);
                    let mut pairs = req.url.query_pairs();
                    assert!(
                        pairs
                            .clone()
                            .any(|(key, value)| key == "q" && value == QUERY)
                    );
                    assert_eq!(
                        pairs
                            .find(|(key, _)| key == "search_lang")
                            .map(|(_, v)| v.into_owned())
                            .as_deref(),
                        language
                    );
                } else {
                    assert_eq!(req.headers["x-api-key"], PARALLEL.1);
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    assert_eq!(body["mode"], "fast");
                    assert_eq!(body["search_queries"], json!([QUERY]));
                    assert_eq!(body.get("objective"), objective.map(Value::from).as_ref());
                }
            }
        }
    }
}

fn parallel_page(route: &str) -> Value {
    json!({"url": format!("https://articles.example/{route}"), "title": route, "excerpts": []})
}

async fn parallel_batch(server: &MockServer, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/v1/search"))
        .respond_with(response)
        .up_to_n_times(1)
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn parallel_refill_keeps_rank_and_reuses_confirmed_identities_across_batches() {
    let servers = providers_or_skip!();
    let pages = mock_server_or_skip!("provider_tests::refill");
    let fixture = https_fixture_client(&pages, &["articles.example"]).await;
    let mut first = vec![
        parallel_page("repo"),
        parallel_page("repo?from_theconsensus=1"),
    ];
    let others: Vec<_> = (2..=9)
        .map(|n| parallel_page(&format!("page-{n}")))
        .collect();
    first.extend(others.iter().cloned());
    parallel_batch(
        &servers.parallel,
        json_ok(json!({"results": first, "session_id":"session_first"})),
    )
    .await;
    let extra = [
        "repo?from_theconsensus=1",
        "repo?read=full",
        "page-2",
        "new",
        "overflow",
    ]
    .map(parallel_page);
    parallel_batch(&servers.parallel, json_ok(json!({"results": extra}))).await;
    expect_get(
        &pages,
        "/repo",
        3,
        ResponseTemplate::new(200).set_body_raw(
            "<html><head><link rel='canonical' href='/repo'></head></html>",
            "text/html",
        ),
    )
    .await;
    let scout = servers
        .builder(&[PARALLEL])
        .with_page_client(fixture)
        .build();
    let result = scout.run_query("search", None, Some("ja")).await.unwrap();
    let expected: Vec<_> = iter::once(parallel_page("repo"))
        .chain(others)
        .chain([parallel_page("new")])
        .map(|source| source["url"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(result.markdown(), expected.join("\n"));
    let urls: Vec<_> = result.data()["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["url"].as_str().unwrap())
        .collect();
    assert_eq!(urls, expected);
    let requests = servers.requests("parallel", 2).await;
    let refill: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(refill["mode"], "fast");
    assert_eq!(refill["session_id"], "session_first");
    assert_eq!(refill["search_queries"], json!([QUERY]));
    let objective = refill["objective"].as_str().unwrap();
    assert!(objective.contains("Prefer sources written in Japanese."));
    assert!(expected[..9].iter().all(|url| objective.contains(url)));
    pages.verify().await;
    assert_eq!(recorded_requests(&pages).await.len(), 3);
}

#[tokio::test]
async fn a_full_initial_batch_stops_at_the_first_ten_distinct_sources() {
    let servers = providers_or_skip!();
    let scout = servers.builder(&[PARALLEL]).build();
    for size in [9, 10, 11] {
        servers.parallel.reset().await;
        let first: Vec<_> = (0..size)
            .map(|n| parallel_page(&format!("page-{n}")))
            .collect();
        parallel_batch(&servers.parallel, json_ok(json!({"results": first}))).await;
        if size == 9 {
            parallel_batch(
                &servers.parallel,
                json_ok(json!({"results":[parallel_page("page-9")]})),
            )
            .await;
        }
        let result = scout.run_query("search", None, None).await.unwrap();
        let urls: Vec<_> = (0..10)
            .map(|n| format!("https://articles.example/page-{n}"))
            .collect();
        assert_eq!(result.markdown(), urls.join("\n"));
        let rows = result.data()["sources"].as_array().unwrap();
        assert_eq!(rows.len(), urls.len());
        for (row, expected) in rows.iter().zip(urls) {
            assert_eq!(row["url"], expected);
        }
        servers
            .requests("parallel", 1 + usize::from(size == 9))
            .await;
    }
}

#[tokio::test]
async fn unavailable_or_repeated_refill_preserves_the_first_results_and_stops() {
    let servers = providers_or_skip!();
    let batch = json_ok(json!({"results": [parallel_page("repo")]}));
    for refill in [
        batch.clone(),
        ResponseTemplate::new(503),
        ResponseTemplate::new(429).insert_header("Retry-After", "0"),
        batch.clone().set_delay(Duration::from_secs(10)),
    ] {
        servers.parallel.reset().await;
        parallel_batch(&servers.parallel, batch.clone()).await;
        parallel_batch(&servers.parallel, refill).await;
        let mut scout = servers.builder(&[PARALLEL]).build();
        scout.config.search_timeout = Duration::from_millis(300);
        let result = scout.run_query("search", None, None).await.unwrap();
        assert_eq!(result.markdown(), "https://articles.example/repo");
        assert!(result.degraded_reasons().is_empty());
        servers.requests("parallel", 2).await;
    }
}

#[tokio::test]
async fn failed_searches_name_the_actual_provider_without_contacting_the_other() {
    let servers = providers_or_skip!();
    for name in ["search", "research"] {
        for (explicit, selected, failure_reason) in [
            (None, "parallel", "PARALLEL_SEARCH_FAILED"),
            (Some("brave"), "brave", "BRAVE_SEARCH_FAILED"),
        ] {
            for status in [401, 503] {
                servers.respond(status, false).await;
                let scout = servers.builder(&[BRAVE, PARALLEL]).build();
                let result = scout.run_query(name, explicit, None).await;
                let attempts = if status == 503 { 3 } else { 1 };
                servers.requests(selected, attempts).await;
                if name == "research" && status == 503 {
                    let output = result.unwrap();
                    assert!(output.markdown().to_lowercase().contains(selected));
                    let envelope = serde_json::to_value(output).unwrap();
                    assert_eq!(envelope["degraded"], true);
                    for field in ["sources", "fetched_pages", "failed_urls"] {
                        assert_eq!(envelope["data"][field], json!([]), "{selected}: {field}");
                    }
                    assert_eq!(envelope["degraded_reasons"], json!([failure_reason]));
                    assert!(
                        envelope["notes"]
                            .to_string()
                            .to_lowercase()
                            .contains(selected)
                    );
                } else {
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
    }
}

#[tokio::test]
async fn timeout_after_selection_names_the_provider_during_search_and_page_fetch() {
    let servers = providers_or_skip!();
    let pages = mock_server_or_skip!("provider_tests::stalled_page");
    let client = https_fixture_client(&pages, &["articles.example"]).await;
    let budget = Duration::from_millis(300);
    let stalled = ResponseTemplate::new(200).set_delay(Duration::from_secs(30));
    for (selected, provider) in [(Some("brave"), "Brave"), (None, "Parallel")] {
        for name in ["search", "research"] {
            servers.respond(200, true).await;
            pages.reset().await;
            let (server, verb) = match (name, provider) {
                ("research", _) => (&pages, "GET"),
                (_, "Brave") => (&servers.brave, "GET"),
                _ => (&servers.parallel, "POST"),
            };
            server.reset().await;
            Mock::given(method(verb))
                .respond_with(stalled.clone())
                .expect(1)
                .mount(server)
                .await;
            let mut scout = servers.with_pages(&client);
            scout.config.search_timeout = budget;
            scout.config.research_timeout = budget;
            let error = scout.run_query(name, selected, None).await.unwrap_err();
            assert_eq!(error.error_kind(), ErrorCode::Timeout);
            assert_eq!(
                error.message(),
                format!("{provider} {name} timed out after 0s")
            );
            servers.requests(selected.unwrap_or("parallel"), 1).await;
            pages.verify().await;
        }
    }
}

#[tokio::test]
async fn degraded_pages_identify_the_provider_in_markdown_and_json_notes() {
    let servers = providers_or_skip!();
    let pages = mock_server_or_skip!("provider_tests::degraded_page");
    let client = https_fixture_client(&pages, &["articles.example"]).await;
    for (selected, provider) in [(Some("brave"), "Brave"), (None, "Parallel")] {
        for (reason, page) in [
            ("URL_FETCH_FAILED", ResponseTemplate::new(404)),
            (
                "DECODE_UNCERTAIN",
                ResponseTemplate::new(200)
                    .insert_header("Content-Type", "text/plain; charset=utf-8")
                    .set_body_bytes(
                        b"It\x92s a fine day, isn\x92t it? Quoted primary source.".to_vec(),
                    ),
            ),
        ] {
            servers.respond(200, true).await;
            pages.reset().await;
            expect_get(&pages, "/first", 1, page).await;
            let scout = servers.with_pages(&client);
            let output = scout.run_query("research", selected, None).await.unwrap();
            let note = format!("Search provider: {provider}");
            assert!(output.markdown().starts_with(&format!("> {note}\n\n")));
            let envelope = serde_json::to_value(output).unwrap();
            assert_eq!(envelope["degraded"], true);
            assert_eq!(envelope["degraded_reasons"], json!([reason]));
            let notes = envelope["notes"].as_array().unwrap();
            assert_eq!(notes.len(), 1, "each degradation reason has one note");
            assert!(notes[0].as_str().unwrap().contains(&note));
            pages.verify().await;
        }
    }
}

#[tokio::test]
async fn failed_search_credential_lookup_is_reported_before_any_provider_is_contacted() {
    let servers = providers_or_skip!();
    for command_name in ["search", "research"] {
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
                let error = scout
                    .run_query(command_name, selected, None)
                    .await
                    .unwrap_err();
                assert_ne!(error.error_kind(), ErrorCode::UsageError, "{error}");
                assert!(error.message().contains(key), "{error}");
                assert!(error.message().contains("test lookup denied"), "{error}");
                servers.requests(name, 0).await;
            }
        }
    }
}

#[tokio::test]
async fn search_clients_follow_same_origin_redirects_and_stop_before_a_different_origin() {
    let servers = providers_or_skip!();
    let other = mock_server_or_skip!("provider_tests::outside_origin");
    for (provider, server, verb, entry, empty) in [
        (
            "brave",
            &servers.brave,
            "GET",
            "/res/v1/web/search",
            json!({"web":{"results":[]}}),
        ),
        (
            "parallel",
            &servers.parallel,
            "POST",
            "/v1/search",
            json!({"results":[]}),
        ),
    ] {
        for local in [true, false] {
            server.reset().await;
            let next = if local {
                "/same-origin".to_owned()
            } else {
                other.uri()
            };
            let calls = if provider == "parallel" && local {
                2
            } else {
                1
            };
            Mock::given(method(verb))
                .and(path(entry))
                .respond_with(ResponseTemplate::new(307).insert_header("Location", next))
                .expect(calls)
                .mount(server)
                .await;
            Mock::given(method(verb))
                .and(path("/same-origin"))
                .respond_with(json_ok(&empty))
                .expect(if local { calls } else { 0 })
                .mount(server)
                .await;
            let scout = servers.builder(&[BRAVE, PARALLEL]).build();
            let result = scout.run_query("search", Some(provider), None).await;
            if local {
                assert_eq!(result.unwrap().data()["sources"], json!([]));
            } else {
                assert!(result.is_err());
            }
            server.verify().await;
            assert!(recorded_requests(&other).await.is_empty());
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
        scout.run_cli(["research", query]).await.unwrap();
        let requests = recorded_requests(&servers.parallel).await;
        let body: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert_eq!(body["search_queries"], json!([query]));
        assert_eq!(body["mode"], "fast");
        assert!(body.get("objective").is_none());
    }
}
