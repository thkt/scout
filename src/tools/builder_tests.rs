use super::*;
use crate::envelope::ErrorCode;
use crate::fetch::{DnsResolver, EgressMode, StaticDnsResolver, failing_dns, unexpected_dns};
use crate::test_support::{
    PROXIED_ARTICLE, body_ok, expect_get, join_server_thread, mock_server_or_skip,
    spawn_forward_proxy,
};
use std::sync::Arc;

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

#[tokio::test]
async fn fetch_needs_no_credentials() {
    let server = mock_server_or_skip!("tools::builder_no_secret");
    let scout = ScoutBuilder {
        source: Some(Box::new(|_| panic!("unexpected credential lookup"))),
        egress: EgressMode::Proxied(server.uri()),
        ..ScoutBuilder::default()
    }
    .build();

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
}
