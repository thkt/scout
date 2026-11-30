use std::time::Duration;

use reqwest::redirect::Policy;
use serde_json::json;
use tokio::time::timeout;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use super::*;
use crate::envelope::ErrorCode;
use crate::fetch::EgressMode;
use crate::search::Lang;
use crate::test_support::http_fixture::HttpFixture;
use crate::test_support::test_client_builder;
use crate::test_support::try_spawn_mock_server;

/// [T-HP002] Channel lookup overlaps the complete message/user-resolution pipeline.
#[tokio::test]
async fn slack_fetch_overlaps_channel_and_message_resolution() {
    let server = HttpFixture::start(&[
        (
            "/conversations.history",
            json!({"ok": true, "messages": [
                {"user": "U1", "text": "Hello <@U2>", "ts": "1111111111.222222"}
            ]}),
            &["/conversations.info"],
        ),
        (
            "/conversations.info",
            json!({"ok": true, "channel": {"name": "general"}}),
            &["/users.info"],
        ),
        (
            "/users.info",
            json!({"ok": true, "user": {"real_name": "Alice"}}),
            &[],
        ),
    ])
    .await;
    let scout = ScoutBuilder::for_test()
        .with_slack_endpoint(&server.uri)
        .build();
    let result = timeout(
        Duration::from_secs(5),
        scout.run(Command::Fetch(FetchParams::for_test(
            "https://team.slack.com/archives/C123/p1111111111222222",
        ))),
    )
    .await
    .expect("channel lookup must overlap both history and user lookups")
    .unwrap();
    assert!(result.markdown().contains("channel: \"#general\""));
    assert!(result.markdown().contains("author: \"Alice\""));
    assert!(result.markdown().contains("Hello @Alice"));
    assert_eq!(
        serde_json::to_value(result.into_envelope()).unwrap()["degraded"],
        false
    );
}

/// [T-HP003] A missing message is NotFound even when name resolution would hang.
#[tokio::test]
async fn missing_slack_target_does_not_spend_its_budget_resolving_names() {
    let Some(server) = try_spawn_mock_server("hotpaths::missing_slack_target").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/conversations.history"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"ok": true, "messages": [
                {"user": "U1", "text": "Neighbouring message", "ts": "1111111111.000000"}
            ]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/conversations.info"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "channel": {"name": "general"}})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users.info"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .expect(0)
        .mount(&server)
        .await;
    let scout = ScoutBuilder::for_test()
        .with_slack_endpoint(&server.uri())
        .with_slack_timeout(Duration::from_millis(200))
        .build();
    let err = scout
        .run(Command::Fetch(FetchParams::for_test(
            "https://team.slack.com/archives/C123/p1111111111222222",
        )))
        .await
        .unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::NotFound);
    assert_eq!(err.exit_code(), 66);
    assert!(err.message().contains("1111111111.222222"));
}

/// [T-HP006] Research respects depth and search rank despite out-of-order HTTP completion.
#[tokio::test]
async fn research_preserves_rank_and_depth_through_real_clients() {
    let Some(server) = try_spawn_mock_server("hotpaths::research_rank").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/search"))
        .and(query_param("q", "Primary sources"))
        .and(query_param("search_lang", "en"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"web": {"results": [
                {"url": "http://articles.example/first", "title": "First"},
                {"url": "http://articles.example/failed-first", "title": "Missing first"},
                {"url": "http://articles.example/second", "title": "Second"},
                {"url": "http://articles.example/failed-second", "title": "Missing second"},
                {"url": "http://articles.example/not-requested", "title": "Outside depth"}
            ]}})),
        )
        .expect(1)
        .mount(&server)
        .await;
    for (endpoint, response) in [
        (
            "/first",
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "text/plain")
                .set_body_string("First primary source")
                .set_delay(Duration::from_millis(100)),
        ),
        (
            "/failed-first",
            ResponseTemplate::new(404).set_delay(Duration::from_millis(100)),
        ),
        (
            "/second",
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "text/plain")
                .set_body_string("Second primary source"),
        ),
        ("/failed-second", ResponseTemplate::new(404)),
    ] {
        Mock::given(method("GET"))
            .and(path(endpoint))
            .respond_with(response)
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/not-requested"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let fetch_http = test_client_builder()
        .proxy(reqwest::Proxy::all(server.uri()).unwrap())
        .redirect(Policy::none())
        .build()
        .unwrap();
    let scout = ScoutBuilder::for_test()
        .with_brave_endpoint(&format!("{}/search", server.uri()))
        .with_fetch_http(fetch_http)
        .with_egress(EgressMode::Proxied(server.uri()))
        .build();
    let result = scout
        .run(Command::Research(ResearchParams {
            query: Some("Primary sources".into()),
            depth: 4,
            lang: Lang::En,
        }))
        .await
        .unwrap();
    let data = result.data();
    assert_eq!(data["query"], "Primary sources");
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
        let urls: Vec<_> = data[field]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["url"].as_str().unwrap())
            .collect();
        let expected: Vec<_> = paths
            .iter()
            .map(|path| format!("http://articles.example/{path}"))
            .collect();
        assert_eq!(urls, expected, "{field}");
    }
    assert!(
        result
            .markdown()
            .starts_with("# Research: Primary sources\n\n")
    );
    assert!(!result.markdown().contains("Brave search failed"));
    assert!(result.markdown().contains("First primary source"));
    assert!(result.markdown().contains("Second primary source"));
    assert_eq!(
        serde_json::to_value(result.into_envelope()).unwrap()["degraded_reasons"],
        json!(["URL_FETCH_FAILED", "URL_FETCH_FAILED"])
    );
}

/// A freed fetch slot admits rank six even while rank one remains pending.
/// Holding DNS lookups makes the admission and completion order observable.
#[tokio::test]
async fn research_refills_five_slots_and_reports_failures_by_rank() {
    use crate::fetch::{DnsResolver, FetchError};
    use std::net::IpAddr;
    use std::pin::Pin;
    use std::sync::Arc;
    use tokio::sync::{mpsc, oneshot};

    struct PageLookups(mpsc::UnboundedSender<(String, oneshot::Sender<()>)>);
    impl DnsResolver for PageLookups {
        fn lookup(
            &self,
            host: &str,
            _: u16,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, FetchError>> + Send + '_>> {
            let (release, wait) = oneshot::channel();
            self.0.send((host.to_owned(), release)).unwrap();
            Box::pin(async {
                wait.await.unwrap();
                Err(FetchError::DnsResolution("fixture lookup failed".into()))
            })
        }
    }

    let Some(server) = try_spawn_mock_server("hotpaths::research_slots").await else {
        return;
    };
    let urls: Vec<_> = (1..=6)
        .map(|rank| format!("https://p{rank}.example/item"))
        .collect();
    let sources: Vec<_> = urls
        .iter()
        .map(|url| json!({"url":url, "title":url}))
        .collect();
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"web":{"results":sources}})))
        .expect(1)
        .mount(&server)
        .await;
    let (started, mut lookups) = mpsc::unbounded_channel();
    let scout = ScoutBuilder::for_test()
        .with_brave_endpoint(&server.uri())
        .with_dns(Arc::new(PageLookups(started)))
        .build();
    let research = scout.run(Command::Research(ResearchParams {
        query: Some("capacity".into()),
        depth: 6,
        lang: Lang::Auto,
    }));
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
    let failures: Vec<_> = result.data()["failed_urls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["url"].as_str().unwrap())
        .collect();
    assert_eq!(failures, urls);
}
