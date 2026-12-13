use super::test_helpers::{failed_lookup, mount_overview};
use super::*;
use crate::envelope::ErrorCode;
use crate::fetch::{DnsResolver, EgressMode, StaticDnsResolver, failing_dns, unexpected_dns};
use crate::github::parse_repo;
use crate::retry::RetryPolicy;
use crate::test_support::{
    PROXIED_ARTICLE, any_path, body_ok, checked_requests, expect_get, expect_route,
    join_server_thread, json_ok, mock_server_or_skip, spawn_forward_proxy, try_spawn_mock_server,
};
use std::array;
use wiremock::{MockServer, ResponseTemplate};

#[tokio::test]
async fn public_fetch_reports_the_injected_resolvers_failure() {
    let private: Arc<dyn DnsResolver> = Arc::new(StaticDnsResolver::single("10.0.0.1"));
    let failure = Arc::new(failing_dns("simulated DNS failure"));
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
            .run_cli(["fetch", "https://example.com/page"])
            .await
            .unwrap_err();
        assert_eq!(error.error_kind(), kind);
        assert!(error.message().contains(detail), "{}", error.message());
    }
}

#[tokio::test]
async fn github_fixture_honors_the_clock_and_retry_budget() {
    let server = mock_server_or_skip!("tools::scout_builder_seam");
    for (budget, reset, attempts) in [(2, "1600", 1), (0, "1000", 1), (1, "1000", 2)] {
        server.reset().await;
        let response = ResponseTemplate::new(403)
            .append_header("x-ratelimit-remaining", "0")
            .append_header("x-ratelimit-reset", reset)
            .set_body_json(serde_json::json!({"message":"rate limit exceeded"}));
        expect_get(&server, "/repos/owner/repo", attempts, response).await;
        let mut scout = ScoutBuilder::default().build();
        scout.config.retry = RetryPolicy::new(budget).at_time(1000);
        let err = scout
            .with_github_endpoint(&server.uri())
            .run_cli(["repo-overview", "owner/repo"])
            .await
            .unwrap_err();
        err.assert_kind(ErrorCode::TempFailure);
        server.verify().await;
    }
}

#[tokio::test]
async fn proxied_egress_fetch_returns_the_body_from_the_proxy_without_consulting_dns() {
    let (proxy_url, _, handle) = crate::loopback_or_return!(spawn_forward_proxy(PROXIED_ARTICLE));
    let scout = ScoutBuilder {
        egress: EgressMode::Proxied(proxy_url),
        dns: Some(Arc::new(unexpected_dns)),
        ..ScoutBuilder::default()
    }
    .build();

    let result = scout.run_cli(["fetch", "http://example.com/page"]).await;
    let output = result.expect("proxied fetch of a public URL should succeed");
    assert!(
        output.markdown().contains("proxied body content"),
        "proxied fetch must return the page body via the proxy, got: {}",
        output.markdown()
    );

    join_server_thread(handle);
}

async fn github_authorization(scout: &Scout, server: &MockServer) -> Option<String> {
    expect_route(server, any_path("GET"), 1, ResponseTemplate::new(404)).await;
    let github = scout.github().await.with_test_endpoint(Some(&server.uri()));
    let _ = github.get_repo(parse_repo("owner/repo").unwrap()).await;
    let requests = checked_requests(server, 1).await;
    requests[0]
        .headers
        .get("authorization")
        .map(|value| value.to_str().unwrap().to_owned())
}

#[tokio::test]
async fn github_sends_bearer_only_when_a_token_is_available() {
    for (value, expected) in [
        (Some("injected-token"), Some("Bearer injected-token")),
        (None, None),
    ] {
        let secrets = value.map(|token| ("GITHUB_TOKEN", token));
        let scout = ScoutBuilder::with_secrets(secrets.as_slice()).build();
        let Some(server) = try_spawn_mock_server("github::authorization").await else {
            continue;
        };
        assert_eq!(
            github_authorization(&scout, &server).await.as_deref(),
            expected
        );
    }
}

#[tokio::test]
async fn fetch_needs_no_credentials_and_repo_only_uses_github() {
    let server = mock_server_or_skip!("tools::builder_no_secret");
    mount_overview(
        &server,
        ResponseTemplate::new(404),
        None,
        array::from_fn(|_| json_ok(serde_json::json!([]))),
    )
    .await;

    let scout = ScoutBuilder {
        source: Some(Box::new(|key| {
            assert_eq!(key, Credential::GitHub);
            Box::pin(async { Ok(None) })
        })),
        egress: EgressMode::Proxied(server.uri()),
        ..ScoutBuilder::default()
    }
    .build()
    .with_github_endpoint(&server.uri());

    for (path, mime, expected_line) in [
        ("/page", "text/plain", PROXIED_ARTICLE),
        ("/article", "text/html", "proxied body content"),
    ] {
        expect_get(&server, path, 1, body_ok(PROXIED_ARTICLE, mime)).await;
        let url = format!("http://example.com{path}");
        let fetched = scout.run_cli(["fetch", &url]).await.unwrap();
        let markdown = fetched.markdown();
        assert!(
            markdown.lines().any(|line| line.starts_with(expected_line)),
            "{mime}: {markdown}"
        );
    }
    let overview = scout
        .run_cli(["repo-overview", "owner/repo"])
        .await
        .expect("repo-overview must succeed without a secret");
    assert_eq!(overview.data()["repository"]["full_name"], "owner/repo");
}

#[tokio::test]
async fn github_uses_anonymous_access_when_credential_lookup_fails() {
    let server = mock_server_or_skip!("builder::github_lookup_unavailable");
    let scout = ScoutBuilder {
        source: Some(failed_lookup(Credential::GitHub)),
        ..Default::default()
    }
    .build();
    assert!(github_authorization(&scout, &server).await.is_none());
}
