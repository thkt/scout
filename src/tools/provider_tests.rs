use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::test_helpers::FailedLookup;
use super::{Command, ScoutBuilder};
use crate::cli::Cli;
use crate::envelope::ErrorCode;
use crate::fetch::StaticDnsResolver;
use crate::secret_source::Credential;
use crate::test_support::https_fixture_client;
use crate::test_support::try_spawn_mock_server;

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
        ScoutBuilder::for_test()
            .with_secrets(secrets)
            .with_brave_endpoint(&format!("{}/res/v1/web/search", self.brave.uri()))
            .with_parallel_endpoint(&format!("{}/v1/search", self.parallel.uri()))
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
        Mock::given(method("GET"))
            .and(path("/res/v1/web/search"))
            .respond_with(
                ResponseTemplate::new(status).set_body_json(json!({"web": {"results": brave}})),
            )
            .mount(&self.brave)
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
    let mut args = vec!["scout", name, QUERY];
    if name == "research" {
        args.extend(["--depth", "1"]);
    }
    if let Some(provider) = selected {
        args.extend(["--provider", provider]);
    }
    if let Some(lang) = language {
        args.extend(["--lang", lang]);
    }
    Cli::try_parse_from(args).unwrap().command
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
                    Some("parallel") if secrets.contains(&PARALLEL) => (0, 1),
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
    let Some(pages) = try_spawn_mock_server("provider_tests::pages").await else {
        return;
    };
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
                Mock::given(method("GET"))
                    .and(path("/first"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .insert_header("Content-Type", "text/plain")
                            .set_body_string("Primary source body"),
                    )
                    .mount(&pages)
                    .await;
                let scout = servers
                    .builder(&[BRAVE, PARALLEL])
                    .with_fetch_http(client.clone())
                    .with_dns(Arc::new(StaticDnsResolver::public()))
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
                    assert_eq!(servers.counts().await, (0, 1));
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
    let Some(pages) = try_spawn_mock_server("provider_tests::stalled_page").await else {
        return;
    };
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
            let scout = servers
                .builder(&[BRAVE, PARALLEL])
                .with_fetch_http(client.clone())
                .with_dns(Arc::new(StaticDnsResolver::public()))
                .with_search_timeout(budget)
                .with_research_timeout(budget)
                .build();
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
    let Some(pages) = try_spawn_mock_server("provider_tests::degraded_page").await else {
        return;
    };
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
            Mock::given(method("GET"))
                .and(path("/first"))
                .respond_with(page)
                .expect(1)
                .mount(&pages)
                .await;
            let scout = servers
                .builder(&[BRAVE, PARALLEL])
                .with_fetch_http(client.clone())
                .with_dns(Arc::new(StaticDnsResolver::public()))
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
                let scout = servers
                    .builder(&[])
                    .with_secret_source(Arc::new(FailedLookup(failed)))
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
    let Some(other) = try_spawn_mock_server("provider_tests::outside_origin").await else {
        return;
    };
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
            Mock::given(method(verb))
                .and(path(entry))
                .respond_with(ResponseTemplate::new(307).insert_header("Location", next))
                .expect(1)
                .mount(server)
                .await;
            Mock::given(method(verb))
                .and(path("/same-origin"))
                .respond_with(ResponseTemplate::new(200).set_body_json(&empty))
                .expect(if local { 1 } else { 0 })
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
        let command = Cli::try_parse_from(["scout", "research", query])
            .unwrap()
            .command;
        scout.run(command).await.unwrap();
        let requests = servers.parallel.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        assert_eq!(body["search_queries"], json!([query]));
        assert_eq!(body["mode"], "fast");
        assert!(body.get("objective").is_none());
    }
}
