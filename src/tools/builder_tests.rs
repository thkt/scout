use super::test_helpers::FailedLookup;
use super::*;
use crate::classify::Classify;
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::fetch::{DnsResolver, EgressMode, FailingDnsResolver, StaticDnsResolver};
use crate::github::parse_repo;
use crate::redacted::Redacted;
use crate::search::{Lang, Provider};
use crate::secret_source::SecretFuture;
use crate::test_support::{join_server_thread, spawn_forward_proxy, try_spawn_mock_server};
use std::collections::VecDeque;
use std::ptr;
use std::sync::Mutex;
use tokio::task::yield_now;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn fetch_of_a_public_name_is_rejected_when_the_injected_resolver_answers_a_private_ip() {
    let injected: Arc<dyn DnsResolver> = Arc::new(StaticDnsResolver::single("10.0.0.1"));
    let scout = ScoutBuilder::for_test().with_dns(injected.clone()).build();

    let result = scout
        .run(Command::Fetch(FetchParams::for_test(
            "https://example.com/page",
        )))
        .await;
    let err = result.expect_err("injected private IP must trip SSRF check");
    assert_eq!(
        err.error_kind(),
        ErrorCode::DataError,
        "SSRF InternalHost maps to DataError (sysexits EX_DATAERR)"
    );
    assert!(
        err.message().contains("internal/private"),
        "error message must surface the SSRF cause, got: {}",
        err.message()
    );
}

#[tokio::test]
async fn fetch_reports_a_dns_failure_when_the_injected_resolver_fails() {
    let injected: Arc<dyn DnsResolver> =
        Arc::new(FailingDnsResolver("simulated DNS failure".into()));
    let scout = ScoutBuilder::for_test().with_dns(injected).build();

    let result = scout
        .run(Command::Fetch(FetchParams::for_test(
            "https://example.com/page",
        )))
        .await;
    let err = result.expect_err("injected resolver failure must surface as error");
    assert!(
        err.message().contains("DNS resolution failed"),
        "error message must surface the DNS failure cause, got: {}",
        err.message()
    );
}

#[tokio::test]
async fn github_rate_limit_resetting_beyond_the_retry_budget_fails_after_one_request() {
    let Some(server) = try_spawn_mock_server("tools::scout_builder_seam").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/repos/owner/repo"))
        .respond_with(
            ResponseTemplate::new(403)
                .append_header("x-ratelimit-remaining", "0")
                .append_header("x-ratelimit-reset", "1600")
                .set_body_json(serde_json::json!({"message": "rate limit exceeded"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let scout = ScoutBuilder::for_test()
        .with_clock(Clock::Fixed(1000))
        .with_github_endpoint(&server.uri())
        .build();

    let err = scout
        .run(Command::RepoOverview(RepoOverviewParams {
            repository: Some("owner/repo".into()),
        }))
        .await
        .unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert_eq!(err.exit_code(), 75);
}

#[tokio::test]
async fn slack_permalink_fetch_reaches_the_injected_endpoint_without_a_slack_token() {
    let Some(server) = try_spawn_mock_server("tools::scout_builder_slack_seam").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/conversations.history"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ok": true,
            "messages": [
                {"type": "message", "text": "hello from wiremock", "ts": "1773819598.273499"}
            ]
        })))
        .mount(&server)
        .await;

    let scout = ScoutBuilder::for_test()
        .with_slack_endpoint(&server.uri())
        .build();

    let result = scout
        .fetch(FetchParams::for_test(
            "https://team.slack.com/archives/C123/p1773819598273499",
        ))
        .await;
    let output =
        result.expect("injected slack endpoint must serve fetch_slack without SLACK_TOKEN");
    assert!(
        output.markdown().contains("hello from wiremock"),
        "fetch output must carry the wiremock message body, got: {}",
        output.markdown()
    );
}

#[tokio::test]
async fn proxied_egress_fetch_returns_the_body_from_the_proxy_without_consulting_dns() {
    let body_without_scripts_and_long_enough_to_skip_js_fallback = "<html><body><h1>Proxied Article</h1><p>proxied body content long \
        enough to clear the thin-body and thin-extract thresholds so the JS \
        rendering fallback path is never taken in this proxied fetch test.</p>\
        </body></html>";
    let Some((proxy_url, handle)) =
        spawn_forward_proxy(body_without_scripts_and_long_enough_to_skip_js_fallback)
    else {
        return;
    };

    let scout = ScoutBuilder::for_test()
        .with_egress(EgressMode::Proxied(proxy_url.clone()))
        .with_dns(Arc::new(FailingDnsResolver(
            "resolver must not be consulted in Proxied mode".into(),
        )))
        .build();

    let result = scout
        .fetch(FetchParams::for_test("http://example.com/page"))
        .await;
    let output = result.expect("proxied fetch of a public URL should succeed");
    assert!(
        output.markdown().contains("proxied body content"),
        "proxied fetch must return the page body via the proxy, got: {}",
        output.markdown()
    );

    join_server_thread(handle);
}

struct ScriptedSource(Mutex<VecDeque<(Credential, Option<&'static str>)>>);

impl ScriptedSource {
    fn new(answers: impl IntoIterator<Item = (Credential, Option<&'static str>)>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(answers.into_iter().collect())))
    }
}

impl SecretSource for ScriptedSource {
    fn fetch(&self, provider: Credential) -> SecretFuture<'_> {
        let (expected, value) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected credential lookup");
        assert_eq!(provider, expected);
        Box::pin(async move {
            yield_now().await;
            Ok(value.and_then(Redacted::new))
        })
    }
}

#[tokio::test]
async fn github_client_resolves_its_token_once_and_sends_it_as_bearer_or_no_authorization_when_absent()
 {
    for (value, expected) in [
        (Some("injected-token"), Some("Bearer injected-token")),
        (None, None),
    ] {
        let source = ScriptedSource::new([(Credential::GitHub, value)]);
        let mut scout = ScoutBuilder::for_test()
            .with_secret_source(source.clone())
            .build();
        assert_eq!(source.0.lock().unwrap().len(), 1);
        let (first, second) = tokio::join!(scout.github(), scout.github());
        assert!(ptr::eq(first, second));
        assert!(ptr::eq(first, scout.github().await));
        assert!(source.0.lock().unwrap().is_empty());
        let Some(server) = try_spawn_mock_server("github::authorization").await else {
            continue;
        };
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let client = scout.github.take().unwrap().at_base_url(&server.uri());
        let _ = client.get_repo(parse_repo("owner/repo").unwrap()).await;
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .map(|h| h.to_str().unwrap()),
            expected
        );
    }
}

#[tokio::test]
async fn overlapping_first_uses_of_brave_and_slack_share_one_client_each() {
    let source = ScriptedSource::new([
        (Credential::Brave, Some("key-from-source")),
        (Credential::Slack, Some("xoxp-from-source")),
    ]);
    let scout = ScoutBuilder::for_test()
        .with_secret_source(source.clone())
        .build();
    assert_eq!(source.0.lock().unwrap().len(), 2);
    let (first, second) = tokio::join!(scout.brave(), scout.brave());
    let first = first.unwrap();
    assert!(ptr::eq(first, second.unwrap()));
    assert!(ptr::eq(first, scout.brave().await.unwrap()));
    let (first, second) = tokio::join!(scout.slack(), scout.slack());
    let first = first.unwrap();
    assert!(ptr::eq(first, second.unwrap()));
    assert!(ptr::eq(first, scout.slack().await.unwrap()));
    assert!(source.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn required_credentials_are_resolved_again_after_an_error() {
    let source = ScriptedSource::new([
        (Credential::Brave, None),
        (Credential::Brave, Some("key-from-source")),
        (Credential::Slack, None),
        (Credential::Slack, Some("xoxb-from-source")),
        (Credential::Slack, Some("xoxp-from-source")),
    ]);
    let scout = ScoutBuilder::for_test()
        .with_secret_source(source.clone())
        .build();
    let err = scout
        .run(Command::Search(SearchParams {
            provider: Some(Provider::Brave),
            query: Some("rust".into()),
            lang: Lang::Auto,
        }))
        .await
        .unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::UsageError);
    scout.brave().await.unwrap();
    for _ in 0..2 {
        let err = scout.slack().await.map(|_| ()).unwrap_err();
        assert_eq!(err.error_kind(), ErrorCode::UsageError);
    }
    scout.slack().await.unwrap();
    assert!(source.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn repo_and_non_slack_fetch_never_resolve_a_secret() {
    let Some(server) = try_spawn_mock_server("tools::builder_no_secret").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "text/html")
                .set_body_string(
                    "<html><body><h1>Plain Article</h1><p>plain page body long enough to \
                     clear the thin-body and thin-extract thresholds so the JS rendering \
                     fallback path is never taken in this fetch test.</p></body></html>",
                ),
        )
        .expect(1)
        .mount(&server)
        .await;
    super::test_helpers::mount_repo_info(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/owner/repo/readme"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    for endpoint in [
        "/repos/owner/repo/issues",
        "/repos/owner/repo/pulls",
        "/repos/owner/repo/releases",
    ] {
        Mock::given(method("GET"))
            .and(path(endpoint))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server)
            .await;
    }

    let scout = ScoutBuilder::for_test()
        .with_secret_source(ScriptedSource::new([]))
        .with_egress(EgressMode::Proxied(server.uri()))
        .with_github_endpoint(&server.uri())
        .build();

    let fetched = scout
        .run(Command::Fetch(FetchParams::for_test(
            "http://example.com/page",
        )))
        .await
        .expect("a non-Slack fetch must succeed without a secret");
    assert!(
        fetched.markdown().contains("plain page body"),
        "fetch must return the page body, got: {}",
        fetched.markdown()
    );
    let overview = scout
        .run(Command::RepoOverview(RepoOverviewParams {
            repository: Some("owner/repo".into()),
        }))
        .await
        .expect("repo-overview must succeed without a secret");
    assert_eq!(overview.data()["repository"]["full_name"], "owner/repo");
}

#[tokio::test]
async fn for_test_resolves_no_secret() {
    let scout = ScoutBuilder::for_test().build();

    let brave = scout.brave().await.map(|_| ()).unwrap_err();
    let slack = scout.slack().await.map(|_| ()).unwrap_err();

    assert_eq!(brave.classify().kind, ErrorCode::UsageError);
    assert_eq!(slack.error_kind(), ErrorCode::UsageError);
}

#[tokio::test]
async fn search_mock_endpoints_are_independent_of_their_credentials() {
    let Some(brave) = try_spawn_mock_server("builder::brave_endpoint").await else {
        return;
    };
    let Some(parallel) = try_spawn_mock_server("builder::parallel_endpoint").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(header("x-subscription-token", "brave-fixture-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount(&brave)
        .await;
    for brave_key_present in [false, true] {
        let mut secrets = vec![("PARALLEL_API_KEY", "parallel-fixture-key")];
        if brave_key_present {
            secrets.push(("BRAVE_SEARCH_API_KEY", "brave-fixture-key"));
        }
        let parallel_uri = parallel.uri();
        let scout = ScoutBuilder::for_test()
            .with_secrets(&secrets)
            .with_brave_endpoint(&brave.uri())
            .with_parallel_endpoint(&parallel_uri)
            .build();
        assert_eq!(
            scout.parallel_endpoint.as_deref(),
            Some(parallel_uri.as_str())
        );
        if brave_key_present {
            scout
                .brave()
                .await
                .unwrap()
                .search("fixture", Lang::Auto)
                .await
                .unwrap();
        } else {
            assert_eq!(
                scout.brave().await.unwrap_err().classify().kind,
                ErrorCode::UsageError
            );
            assert!(brave.received_requests().await.unwrap().is_empty());
        }
    }
    assert!(parallel.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn github_and_slack_keep_their_existing_behavior_when_credential_lookup_fails() {
    let Some(server) = try_spawn_mock_server("builder::github_lookup_unavailable").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;
    let mut scout = ScoutBuilder::for_test()
        .with_secret_source(Arc::new(FailedLookup(Credential::GitHub)))
        .build();
    scout.github().await;
    let github = scout.github.take().unwrap().at_base_url(&server.uri());
    let _ = github.get_repo(parse_repo("owner/repo").unwrap()).await;
    assert!(
        !server.received_requests().await.unwrap()[0]
            .headers
            .contains_key("authorization")
    );

    let scout = ScoutBuilder::for_test()
        .with_secret_source(Arc::new(FailedLookup(Credential::Slack)))
        .build();
    let error = scout.slack().await.map(|_| ()).unwrap_err();
    assert_eq!(error.error_kind(), ErrorCode::UsageError);
    assert!(error.message().contains("SLACK_TOKEN"));
}

#[tokio::test]
async fn missing_brave_key_is_api_key_not_set() {
    let scout = ScoutBuilder::for_test().build();
    let result = scout.brave().await;
    std::assert_matches!(
        result,
        Err(BraveError::ApiKeyNotSet),
        "expected ApiKeyNotSet, got: {result:?}"
    );
}
