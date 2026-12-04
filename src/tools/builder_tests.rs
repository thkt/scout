use super::test_helpers::FailedLookup;
use super::test_helpers::cli_command;
use super::test_helpers::scout_with_slack;
use super::*;
use crate::classify::Classify;
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::fetch::{DnsResolver, EgressMode, FailingDnsResolver, StaticDnsResolver};
use crate::github::parse_repo;
use crate::redacted::Redacted;
use crate::search::Lang;
use crate::secret_source::SecretFuture;
use crate::test_support::{
    expect_get, join_server_thread, json_ok, mock_server_or_skip, mount_get, spawn_forward_proxy,
    try_spawn_mock_server,
};
use std::collections::VecDeque;
use std::ptr;
use std::sync::Mutex;
use tokio::task::yield_now;
use wiremock::matchers::{header, method};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn public_fetch_reports_the_injected_resolvers_failure() {
    let private: Arc<dyn DnsResolver> = Arc::new(StaticDnsResolver::single("10.0.0.1"));
    let failure = Arc::new(FailingDnsResolver("simulated DNS failure".into()));
    for (dns, kind, detail) in [
        (private, ErrorCode::DataError, "internal/private"),
        (
            failure,
            ErrorCode::TempFailure,
            "DNS resolution failed: simulated DNS failure",
        ),
    ] {
        let scout = ScoutBuilder {
            dns: Some(dns),
            ..ScoutBuilder::default()
        }
        .build();
        let error = scout
            .run(cli_command(["fetch", "https://example.com/page"]))
            .await
            .unwrap_err();
        assert_eq!(error.error_kind(), kind);
        assert!(error.message().contains(detail), "{}", error.message());
    }
}

#[tokio::test]
async fn github_rate_limit_resetting_beyond_the_retry_budget_fails_after_one_request() {
    let server = mock_server_or_skip!("tools::scout_builder_seam");
    expect_get(
        &server,
        "/repos/owner/repo",
        1,
        ResponseTemplate::new(403)
            .append_header("x-ratelimit-remaining", "0")
            .append_header("x-ratelimit-reset", "1600")
            .set_body_json(serde_json::json!({"message": "rate limit exceeded"})),
    )
    .await;

    let scout = ScoutBuilder {
        clock: Some(Clock::Fixed(1000)),
        github_endpoint: Some(server.uri()),
        ..ScoutBuilder::default()
    }
    .build();

    let err = scout
        .run(cli_command(["repo-overview", "owner/repo"]))
        .await
        .unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert_eq!(err.exit_code(), 75);
}

#[tokio::test]
async fn slack_permalink_fetch_reaches_the_injected_endpoint_without_a_slack_token() {
    let server = mock_server_or_skip!("tools::scout_builder_slack_seam");
    mount_get(
        &server,
        "/conversations.history",
        json_ok(serde_json::json!({
            "ok": true,
            "messages": [
                {"type": "message", "text": "hello from wiremock", "ts": "1773819598.273499"}
            ]
        })),
    )
    .await;

    let scout = scout_with_slack(server.uri());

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

    let scout = ScoutBuilder {
        egress: Some(EgressMode::Proxied(proxy_url.clone())),
        dns: Some(Arc::new(FailingDnsResolver(
            "resolver must not be consulted in Proxied mode".into(),
        ))),
        ..ScoutBuilder::default()
    }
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
        let mut scout = ScoutBuilder {
            source: Some(source.clone()),
            ..ScoutBuilder::default()
        }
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
    let scout = ScoutBuilder {
        source: Some(source.clone()),
        ..ScoutBuilder::default()
    }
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
    let scout = ScoutBuilder {
        source: Some(source.clone()),
        ..ScoutBuilder::default()
    }
    .build();
    let err = scout
        .run(cli_command(["search", "rust", "--provider", "brave"]))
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
    let server = mock_server_or_skip!("tools::builder_no_secret");
    expect_get(
        &server,
        "/page",
        1,
        ResponseTemplate::new(200)
            .insert_header("Content-Type", "text/html")
            .set_body_string(
                "<html><body><h1>Plain Article</h1><p>plain page body long enough to \
                     clear the thin-body and thin-extract thresholds so the JS rendering \
                     fallback path is never taken in this fetch test.</p></body></html>",
            ),
    )
    .await;
    super::test_helpers::mount_repo_info(&server).await;
    mount_get(
        &server,
        "/repos/owner/repo/readme",
        ResponseTemplate::new(404),
    )
    .await;
    for endpoint in [
        "/repos/owner/repo/issues",
        "/repos/owner/repo/pulls",
        "/repos/owner/repo/releases",
    ] {
        mount_get(&server, endpoint, json_ok(serde_json::json!([]))).await;
    }

    let scout = ScoutBuilder {
        source: Some(ScriptedSource::new([])),
        egress: Some(EgressMode::Proxied(server.uri())),
        github_endpoint: Some(server.uri()),
        ..ScoutBuilder::default()
    }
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
        .run(cli_command(["repo-overview", "owner/repo"]))
        .await
        .expect("repo-overview must succeed without a secret");
    assert_eq!(overview.data()["repository"]["full_name"], "owner/repo");
}

#[tokio::test]
async fn for_test_resolves_no_secret() {
    let scout = ScoutBuilder::default().build();

    let brave = scout.brave().await.map(|_| ()).unwrap_err();
    let slack = scout.slack().await.map(|_| ()).unwrap_err();

    assert_eq!(brave.classify().kind, ErrorCode::UsageError);
    assert_eq!(slack.error_kind(), ErrorCode::UsageError);
}

#[tokio::test]
async fn search_mock_endpoints_are_independent_of_their_credentials() {
    let brave = mock_server_or_skip!("builder::brave_endpoint");
    let parallel = mock_server_or_skip!("builder::parallel_endpoint");
    Mock::given(method("GET"))
        .and(header("x-subscription-token", "brave-fixture-key"))
        .respond_with(json_ok(serde_json::json!({})))
        .expect(1)
        .mount(&brave)
        .await;
    for brave_key_present in [false, true] {
        let mut secrets = vec![("PARALLEL_API_KEY", "parallel-fixture-key")];
        if brave_key_present {
            secrets.push(("BRAVE_SEARCH_API_KEY", "brave-fixture-key"));
        }
        let parallel_uri = parallel.uri();
        let scout = ScoutBuilder {
            brave_endpoint: Some(brave.uri()),
            parallel_endpoint: Some(parallel_uri.clone()),
            ..ScoutBuilder::with_secrets(&secrets)
        }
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
    let server = mock_server_or_skip!("builder::github_lookup_unavailable");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;
    let mut scout = ScoutBuilder {
        source: Some(Arc::new(FailedLookup(Credential::GitHub))),
        ..ScoutBuilder::default()
    }
    .build();
    scout.github().await;
    let github = scout.github.take().unwrap().at_base_url(&server.uri());
    let _ = github.get_repo(parse_repo("owner/repo").unwrap()).await;
    assert!(
        !server.received_requests().await.unwrap()[0]
            .headers
            .contains_key("authorization")
    );

    let scout = ScoutBuilder {
        source: Some(Arc::new(FailedLookup(Credential::Slack))),
        ..ScoutBuilder::default()
    }
    .build();
    let error = scout.slack().await.map(|_| ()).unwrap_err();
    assert_eq!(error.error_kind(), ErrorCode::UsageError);
    assert!(error.message().contains("SLACK_TOKEN"));
}

#[tokio::test]
async fn missing_brave_key_is_api_key_not_set() {
    let scout = ScoutBuilder::default().build();
    let result = scout.brave().await;
    std::assert_matches!(
        result,
        Err(BraveError::ApiKeyNotSet),
        "expected ApiKeyNotSet, got: {result:?}"
    );
}
