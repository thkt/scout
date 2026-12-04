use crate::test_support::{
    expect_get, https_fixture_client, json_ok, mock_server_or_skip, mount_get,
    try_spawn_mock_server,
};
use std::iter;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::test_helpers::{FailedLookup, cli_command};
use super::{Command, ScoutBuilder};
use crate::envelope::ErrorCode;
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

impl Providers {
    async fn start() -> Option<Self> {
        Some(Self {
            brave: try_spawn_mock_server("provider_tests::brave").await?,
            parallel: try_spawn_mock_server("provider_tests::parallel").await?,
        })
    }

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

    async fn counts(&self) -> (usize, usize) {
        (
            self.brave.received_requests().await.unwrap().len(),
            self.parallel.received_requests().await.unwrap().len(),
        )
    }
}

fn command(name: &str, selected: Option<&str>, language: Option<&str>) -> Command {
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
    cli_command(args)
}

#[tokio::test]
async fn key_combinations_and_explicit_selection_send_only_to_the_selected_provider() {
    let Some(servers) = Providers::start().await else {
        return;
    };
    for name in ["search", "research"] {
        for (secrets, default) in [
            (&[][..], None),
            (&[BRAVE], Some("brave")),
            (&[PARALLEL], Some("parallel")),
            (&[BRAVE, PARALLEL], Some("parallel")),
        ] {
            for explicit in [None, Some("brave"), Some("parallel")] {
                servers.respond(200, false).await;
                let scout = servers.builder(secrets).build();
                let result = scout.run(command(name, explicit, None)).await;
                let selected = explicit.or(default);
                let expected = match selected {
                    Some("brave") if secrets.contains(&BRAVE) => (1, 0),
                    Some("parallel") if secrets.contains(&PARALLEL) => {
                        (0, if name == "search" { 2 } else { 1 })
                    }
                    _ => (0, 0),
                };
                assert_eq!(
                    servers.counts().await,
                    expected,
                    "{name} {secrets:?} {explicit:?}"
                );
                if expected == (0, 0) {
                    let error = result.unwrap_err();
                    assert_eq!(error.error_kind(), ErrorCode::UsageError);
                } else {
                    let output = result.unwrap();
                    assert_eq!(output.data()["sources"], json!([]));
                    assert!(output.degraded_reasons().is_empty());
                }
            }
        }
    }
}

#[tokio::test]
async fn each_provider_preserves_source_data_fetches_and_language_preferences() {
    let Some(servers) = Providers::start().await else {
        return;
    };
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
                let scout = servers
                    .builder(&[BRAVE, PARALLEL])
                    .with_page_client(client.clone())
                    .build();
                let output = scout
                    .run(command(name, Some(provider), language))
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
                    assert!(pages.received_requests().await.unwrap().is_empty());
                } else {
                    assert_eq!(output.data()["fetched_pages"][0]["url"], ARTICLE);
                    assert!(output.markdown().contains("Primary source body"));
                    assert!(output.markdown().ends_with(&format!(
                        "## Sources\n\n- [Notes]({ARTICLE})\n- [{OUTSIDE_DEPTH}]({OUTSIDE_DEPTH})\n"
                    )));
                    assert_eq!(pages.received_requests().await.unwrap().len(), 1);
                }

                if provider == "brave" {
                    assert_eq!(servers.counts().await, (1, 0));
                    let req = &servers.brave.received_requests().await.unwrap()[0];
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
                    assert_eq!(
                        servers.counts().await,
                        (0, if name == "search" { 2 } else { 1 })
                    );
                    let req = &servers.parallel.received_requests().await.unwrap()[0];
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
    let Some(servers) = Providers::start().await else {
        return;
    };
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
    let result = scout
        .run(command("search", None, Some("ja")))
        .await
        .unwrap();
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
    let requests = servers.parallel.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let refill: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(refill["mode"], "fast");
    assert_eq!(refill["session_id"], "session_first");
    assert_eq!(refill["search_queries"], json!([QUERY]));
    let objective = refill["objective"].as_str().unwrap();
    assert!(objective.contains("Prefer sources written in Japanese."));
    assert!(expected[..9].iter().all(|url| objective.contains(url)));
    pages.verify().await;
    assert_eq!(pages.received_requests().await.unwrap().len(), 3);
}

#[tokio::test]
async fn ten_distinct_parallel_results_use_one_request() {
    let Some(servers) = Providers::start().await else {
        return;
    };
    let first: Vec<_> = (0..10)
        .map(|n| parallel_page(&format!("page-{n}")))
        .collect();
    parallel_batch(&servers.parallel, json_ok(json!({"results": first}))).await;
    let result = servers
        .builder(&[PARALLEL])
        .build()
        .run(command("search", None, None))
        .await
        .unwrap();
    assert_eq!(result.data()["sources"].as_array().unwrap().len(), 10);
    assert_eq!(servers.counts().await, (0, 1));
}

#[tokio::test]
async fn unavailable_or_repeated_refill_preserves_the_first_results_and_stops() {
    let Some(servers) = Providers::start().await else {
        return;
    };
    let batch = json_ok(json!({"results": [parallel_page("repo")]}));
    for refill in [
        batch.clone(),
        ResponseTemplate::new(503),
        batch.clone().set_delay(Duration::from_secs(10)),
    ] {
        servers.parallel.reset().await;
        parallel_batch(&servers.parallel, batch.clone()).await;
        parallel_batch(&servers.parallel, refill).await;
        let mut scout = servers.builder(&[PARALLEL]).build();
        scout.config.search_timeout = Duration::from_millis(300);
        let result = scout.run(command("search", None, None)).await.unwrap();
        assert_eq!(result.markdown(), "https://articles.example/repo");
        assert!(result.degraded_reasons().is_empty());
        assert_eq!(servers.counts().await, (0, 2));
    }
}

#[tokio::test]
async fn failed_searches_name_the_actual_provider_without_contacting_the_other() {
    let Some(servers) = Providers::start().await else {
        return;
    };
    for name in ["search", "research"] {
        for (explicit, selected, failure_reason) in [
            (None, "parallel", "PARALLEL_SEARCH_FAILED"),
            (Some("brave"), "brave", "BRAVE_SEARCH_FAILED"),
        ] {
            for status in [401, 503] {
                servers.respond(status, false).await;
                let scout = servers.builder(&[BRAVE, PARALLEL]).build();
                let result = scout.run(command(name, explicit, None)).await;
                let (brave, parallel) = servers.counts().await;
                if selected == "brave" {
                    assert!(brave > 0);
                    assert_eq!(parallel, 0);
                } else {
                    assert!(parallel > 0);
                    assert_eq!(brave, 0);
                }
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
                    assert_eq!(
                        error.error_kind(),
                        if status == 401 {
                            ErrorCode::UsageError
                        } else {
                            ErrorCode::TempFailure
                        }
                    );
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
    let Some(servers) = Providers::start().await else {
        return;
    };
    let pages = mock_server_or_skip!("provider_tests::stalled_page");
    let client = https_fixture_client(&pages, &["articles.example"]).await;
    let budget = Duration::from_millis(300);
    let stalled = ResponseTemplate::new(200).set_delay(Duration::from_secs(30));
    for (selected, provider) in [(Some("brave"), "Brave"), (None, "Parallel")] {
        for name in ["search", "research"] {
            servers.respond(200, true).await;
            pages.reset().await;
            if name == "research" {
                Mock::given(method("GET"))
                    .respond_with(stalled.clone())
                    .expect(1)
                    .mount(&pages)
                    .await;
            } else {
                let (server, verb) = if provider == "Brave" {
                    (&servers.brave, "GET")
                } else {
                    (&servers.parallel, "POST")
                };
                server.reset().await;
                Mock::given(method(verb))
                    .respond_with(stalled.clone())
                    .expect(1)
                    .mount(server)
                    .await;
            }
            let mut scout = servers
                .builder(&[BRAVE, PARALLEL])
                .with_page_client(client.clone())
                .build();
            scout.config.search_timeout = budget;
            scout.config.research_timeout = budget;
            let error = scout.run(command(name, selected, None)).await.unwrap_err();
            assert_eq!(error.error_kind(), ErrorCode::Timeout);
            assert_eq!(
                error.message(),
                format!("{provider} {name} timed out after 0s")
            );
            assert_eq!(
                servers.counts().await,
                if provider == "Brave" { (1, 0) } else { (0, 1) }
            );
            pages.verify().await;
        }
    }
}

#[tokio::test]
async fn degraded_pages_identify_the_provider_in_markdown_and_json_notes() {
    let Some(servers) = Providers::start().await else {
        return;
    };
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
            let scout = servers
                .builder(&[BRAVE, PARALLEL])
                .with_page_client(client.clone())
                .build();
            let output = scout
                .run(command("research", selected, None))
                .await
                .unwrap();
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
    let Some(servers) = Providers::start().await else {
        return;
    };
    for command_name in ["search", "research"] {
        for (failed, key, name) in [
            (Credential::Parallel, PARALLEL.0, "parallel"),
            (Credential::Brave, BRAVE.0, "brave"),
        ] {
            for selected in [None, Some(name)] {
                let scout = ScoutBuilder {
                    source: Some(Arc::new(FailedLookup(failed))),
                    ..servers.builder(&[])
                }
                .build();
                let error = scout
                    .run(command(command_name, selected, None))
                    .await
                    .unwrap_err();
                assert_ne!(error.error_kind(), ErrorCode::UsageError, "{error}");
                assert!(error.message().contains(key), "{error}");
                assert!(error.message().contains("test lookup denied"), "{error}");
                assert_eq!(servers.counts().await, (0, 0));
            }
        }
    }
}

#[tokio::test]
async fn search_clients_follow_same_origin_redirects_and_stop_before_a_different_origin() {
    let Some(servers) = Providers::start().await else {
        return;
    };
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
            let result = scout.run(command("search", Some(provider), None)).await;
            if local {
                assert_eq!(result.unwrap().data()["sources"], json!([]));
            } else {
                assert!(result.is_err());
            }
            server.verify().await;
            assert!(other.received_requests().await.unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn parallel_fast_auto_leaves_language_open_for_mixed_queries() {
    let Some(servers) = Providers::start().await else {
        return;
    };
    servers.respond(200, false).await;
    let scout = servers.builder(&[PARALLEL]).build();
    for query in [
        "Rust Kani 形式検証 使い方",
        "AIエージェント 評価 eval ハーネス 設計",
    ] {
        scout.run(cli_command(["research", query])).await.unwrap();
        let requests = servers.parallel.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert_eq!(body["search_queries"], json!([query]));
        assert_eq!(body["mode"], "fast");
        assert!(body.get("objective").is_none());
    }
}
