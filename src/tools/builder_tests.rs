use super::test_helpers::{cli_command, failed_lookup, scout_with_slack};
use super::*;
use crate::classify::Classify;
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::fetch::{DnsResolver, EgressMode, FailingDnsResolver, StaticDnsResolver};
use crate::github::parse_repo;
use crate::redacted::Redacted;
use crate::test_support::{
    expect_get, join_server_thread, json_ok, mock_server_or_skip, mount_get, recorded_requests,
    spawn_forward_proxy, try_spawn_mock_server,
};
use std::collections::VecDeque;
use std::fmt::Debug;
use std::ptr;
use std::sync::Mutex;
use tokio::task::yield_now;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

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
    err.assert_kind(ErrorCode::TempFailure);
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
        .run(cli_command([
            "fetch",
            "https://team.slack.com/archives/C123/p1773819598273499",
        ]))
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
    let Some((proxy_url, _, handle)) =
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
        .run(cli_command(["fetch", "http://example.com/page"]))
        .await;
    let output = result.expect("proxied fetch of a public URL should succeed");
    assert!(
        output.markdown().contains("proxied body content"),
        "proxied fetch must return the page body via the proxy, got: {}",
        output.markdown()
    );

    join_server_thread(handle);
}

fn scripted_scout(
    answers: impl IntoIterator<Item = (Credential, Option<&'static str>)>,
) -> (Scout, impl Fn() -> usize) {
    let answers = Arc::new(Mutex::new(VecDeque::from_iter(answers)));
    let queue = answers.clone();
    let scout = scout_with_source(Box::new(move |credential| {
        let (expected, value) = queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected credential lookup");
        assert_eq!(credential, expected);
        Box::pin(async move {
            yield_now().await;
            Ok(value.and_then(Redacted::new))
        })
    }));
    (scout, move || answers.lock().unwrap().len())
}

fn scout_with_source(source: SecretSource) -> Scout {
    ScoutBuilder {
        source: Some(source),
        ..ScoutBuilder::default()
    }
    .build()
}

async fn github_authorization(scout: &mut Scout, server: &MockServer) -> Option<String> {
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(server)
        .await;
    let github = scout.github.take().unwrap().at_base_url(&server.uri());
    let _ = github.get_repo(parse_repo("owner/repo").unwrap()).await;
    let requests = recorded_requests(server).await;
    assert_eq!(requests.len(), 1);
    requests[0]
        .headers
        .get("authorization")
        .map(|value| value.to_str().unwrap().to_owned())
}

#[tokio::test]
async fn github_client_resolves_its_token_once_and_sends_it_as_bearer_or_no_authorization_when_absent()
 {
    for (value, expected) in [
        (Some("injected-token"), Some("Bearer injected-token")),
        (None, None),
    ] {
        let (mut scout, remaining) = scripted_scout([(Credential::GitHub, value)]);
        assert_eq!(remaining(), 1);
        let (first, second) = tokio::join!(scout.github(), scout.github());
        assert!(ptr::eq(first, second));
        assert!(ptr::eq(first, scout.github().await));
        assert_eq!(remaining(), 0);
        let Some(server) = try_spawn_mock_server("github::authorization").await else {
            continue;
        };
        assert_eq!(
            github_authorization(&mut scout, &server).await.as_deref(),
            expected
        );
    }
}

#[tokio::test]
async fn overlapping_first_uses_share_one_authenticated_client_per_service() {
    async fn check<'a, T: 'a, E: Debug, F: Future<Output = Result<&'a T, E>>>(
        load: impl Fn() -> F,
    ) {
        let (first, second) = tokio::join!(load(), load());
        let first = first.unwrap();
        assert!(ptr::eq(first, second.unwrap()));
        assert!(ptr::eq(first, load().await.unwrap()));
    }
    let (scout, remaining) = scripted_scout([
        (Credential::Brave, Some("key-from-source")),
        (Credential::Parallel, Some("parallel-from-source")),
        (Credential::Slack, Some("xoxp-from-source")),
    ]);
    assert_eq!(remaining(), 3);
    check(|| scout.brave()).await;
    check(|| scout.parallel()).await;
    check(|| scout.slack()).await;
    assert_eq!(remaining(), 0);
}

#[tokio::test]
async fn required_credentials_are_resolved_again_after_an_error() {
    let (scout, remaining) = scripted_scout([
        (Credential::Brave, None),
        (Credential::Brave, Some("key-from-source")),
        (Credential::Slack, None),
        (Credential::Slack, Some("xoxb-from-source")),
        (Credential::Slack, Some("xoxp-from-source")),
    ]);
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
    assert_eq!(remaining(), 0);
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
        source: Some(Box::new(|key| {
            panic!("unexpected credential lookup: {key:?}")
        })),
        egress: Some(EgressMode::Proxied(server.uri())),
        github_endpoint: Some(server.uri()),
        ..ScoutBuilder::default()
    }
    .build();

    let fetched = scout
        .run(cli_command(["fetch", "http://example.com/page"]))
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

    let brave = scout.brave().await.unwrap_err();
    std::assert_matches!(brave, BraveError::ApiKeyNotSet);
    let slack = scout.slack().await.map(|_| ()).unwrap_err();

    assert_eq!(brave.classify().kind, ErrorCode::UsageError);
    assert_eq!(slack.error_kind(), ErrorCode::UsageError);
}

#[tokio::test]
async fn github_and_slack_keep_their_existing_behavior_when_credential_lookup_fails() {
    let server = mock_server_or_skip!("builder::github_lookup_unavailable");
    let mut scout = scout_with_source(failed_lookup(Credential::GitHub));
    scout.github().await;
    assert!(github_authorization(&mut scout, &server).await.is_none());

    let scout = scout_with_source(failed_lookup(Credential::Slack));
    let error = scout.slack().await.map(|_| ()).unwrap_err();
    assert_eq!(error.error_kind(), ErrorCode::UsageError);
    assert!(error.message().contains("SLACK_TOKEN"));
}
