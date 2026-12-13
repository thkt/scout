use crate::test_support::{
    body_ok, expect_get, expect_route, get_route, https_fixture_client, json_ok,
    mock_server_or_skip, redirect,
};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::json;
use tokio::time::timeout;
use wiremock::ResponseTemplate;
use wiremock::matchers::query_param;

use super::*;

#[tokio::test]
async fn research_preserves_rank_and_depth_through_real_clients() {
    let server = mock_server_or_skip!("hotpaths::research_rank");
    let route = get_route("/search")
        .and(query_param("q", "Primary sources"))
        .and(query_param("search_lang", "en"));
    let search = json!({"web": {"results": [
        {"url": "http://articles.example/first", "title": "First"},
        {"url": "http://articles.example/first?sc_channel=el&trk=again", "title": "Same article"},
        {"url": "http://articles.example/failed-first", "title": "Missing first"},
        {"url": "http://articles.example/second", "title": "Second"},
        {"url": "http://articles.example/failed-second", "title": "Missing second"},
        {"url": "http://articles.example/not-requested", "title": "Outside depth"}
    ]}});
    expect_route(&server, route, 1, json_ok(search)).await;
    for (endpoint, response) in [
        (
            "/first",
            body_ok("First primary source", "text/plain").set_delay(Duration::from_millis(100)),
        ),
        (
            "/failed-first",
            ResponseTemplate::new(404).set_delay(Duration::from_millis(100)),
        ),
        ("/second", body_ok("Second primary source", "text/plain")),
        (
            "/failed-second",
            redirect("http://articles.example/not-requested"),
        ),
    ] {
        expect_get(&server, endpoint, 1, response).await;
    }
    expect_get(&server, "/not-requested", 0, ResponseTemplate::new(200)).await;
    let scout = ScoutBuilder::with_brave_endpoint(format!("{}/search", server.uri()))
        .with_page_client(https_fixture_client(&server, &["articles.example"]).await)
        .build();
    let result = scout
        .run_cli([
            "research",
            "Primary sources",
            "--depth",
            "4",
            "--lang",
            "en",
        ])
        .await
        .unwrap();
    let data = result.data();
    assert_eq!(data["query"], "Primary sources");
    assert_eq!(
        data["failed_urls"][1]["reason"],
        "HTTPS is required for this request and its redirects"
    );
    for (field, paths) in [
        ("fetched_pages", &["first", "second"][..]),
        ("failed_urls", &["failed-first", "failed-second"]),
        (
            "sources",
            &[
                "first",
                "failed-first",
                "second",
                "failed-second",
                "not-requested",
            ],
        ),
    ] {
        let expected: Vec<_> = paths
            .iter()
            .map(|path| format!("https://articles.example/{path}"))
            .collect();
        assert_eq!(result.urls(field), expected, "{field}");
    }
    assert!(
        result
            .markdown()
            .starts_with("> Search provider: Brave\n\n# Research: Primary sources\n\n")
    );
    assert!(!result.markdown().contains("Brave search failed"));
    assert!(result.markdown().contains("First primary source"));
    assert!(result.markdown().contains("Second primary source"));
    assert!(
        result
            .markdown()
            .contains("Fetched 2 of 4 pages. Check Sources")
    );
    assert!(!result.markdown().contains("Retry the URLs below"));
    let (_, envelope) = result.emitted_formats(ExitCode::from(1));
    assert_eq!(
        envelope["degraded_reasons"],
        json!(["URL_FETCH_FAILED", "URL_FETCH_FAILED"])
    );
    assert_eq!(envelope["degraded"], true);
    assert_eq!(envelope["data"]["failed_urls"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn research_refills_five_slots_and_reports_failures_by_rank() {
    use crate::fetch::FetchError;
    use std::sync::Arc;
    use tokio::sync::{mpsc, oneshot};

    let server = mock_server_or_skip!("hotpaths::research_slots");
    let urls: Vec<_> = (1..=6)
        .map(|rank| format!("https://p{rank}.example/item"))
        .collect();
    let sources: Vec<_> = urls
        .iter()
        .map(|url| json!({"url":url, "title":url}))
        .collect();
    expect_get(&server, "/", 1, json_ok(json!({"web":{"results":sources}}))).await;
    let (started, mut lookups) = mpsc::unbounded_channel();
    let dns = move |host: &str, _| {
        let (release, wait) = oneshot::channel();
        started.send((host.to_owned(), release)).unwrap();
        async move {
            wait.await.unwrap();
            Err(FetchError::DnsResolution("fixture lookup failed".into()))
        }
    };
    let scout = ScoutBuilder {
        dns: Some(Arc::new(dns)),
        ..ScoutBuilder::with_brave_endpoint(server.uri())
    }
    .build();
    let research = scout.run_cli(["research", "capacity", "--depth", "6"]);
    let releases = async {
        let mut pending = Vec::new();
        for _ in 0..5 {
            pending.push(lookups.recv().await.unwrap());
        }
        assert!(
            lookups.try_recv().is_err(),
            "a sixth page started while five were pending"
        );
        pending.sort_by(|a, b| a.0.cmp(&b.0));
        let (host, fifth) = pending.pop().unwrap();
        assert_eq!(host, "p5.example");
        fifth.send(()).unwrap();
        let (host, sixth) = lookups.recv().await.unwrap();
        assert_eq!(host, "p6.example");
        sixth.send(()).unwrap();
        for (_, release) in pending.into_iter().rev() {
            release.send(()).unwrap();
        }
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(research, releases)
    })
    .await
    .expect("five initial lookups must start and the fifth must release a slot");
    let result = result.unwrap();
    assert_eq!(result.urls("failed_urls"), urls);
}
