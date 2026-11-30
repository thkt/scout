use super::*;
use crate::clock::FixedClock;
use crate::envelope::ErrorCode;
use crate::fetch::{EgressMode, FailingDnsResolver, StaticDnsResolver};
use crate::github::parse_repo;
use crate::redacted::Redacted;
use crate::search::Lang;
use crate::secret_source::SecretFuture;
use crate::test_support::{
    join_server_thread, spawn_forward_proxy, test_client_builder, try_spawn_mock_server,
};
use reqwest::Proxy;
use reqwest::redirect::Policy;
use std::collections::VecDeque;
use std::ptr;
use std::sync::Mutex;
use tokio::task::yield_now;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

/// [T-DNS001] End-to-end check that the `Arc<dyn DnsResolver>` handed to
/// `ScoutBuilder::with_dns` reaches the `Scout.dns` slot and is consulted on
/// `Scout::fetch`'s SSRF path.
///
/// Once the injected `StaticDnsResolver(10.0.0.1)` overrides the DNS lookup
/// for `https://example.com`, `ssrf_check`'s private-IP test returns
/// `FetchError::InternalHost` immediately. The default `TokioDnsResolver`
/// answers `example.com` with a public IP, so this assert fails whenever the
/// injection is not wired.
#[tokio::test]
async fn scout_builder_with_dns_blocks_fetch_via_injected_private_ip() {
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

/// [T-DNS002] Injecting a `FailingDnsResolver` makes `Scout::fetch` return a
/// `ScoutError` originating in `FetchError::DnsResolution`, which pins that the
/// resolver's failure path propagates through the SSRF route.
#[tokio::test]
async fn scout_builder_with_dns_propagates_resolver_failure() {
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

/// [T-SB004] A reset beyond the retry budget fails after one HTTP request.
#[tokio::test]
async fn github_rate_limit_beyond_budget_fails_without_retries() {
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
        .with_clock(Arc::new(FixedClock(1000)))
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

/// [T-SB005] End-to-end check that the wiremock endpoint injected via
/// `with_slack_endpoint` reaches the `SlackClient` built on the production path
/// `fetch` (slack permalink) → `fetch_slack` → `slack()`. Because `build()`
/// pre-sets `slack()`'s `OnceCell`, the injected client is used even with
/// `SLACK_TOKEN` unset, so the call reaches `conversations.history` and returns
/// the body. When the injection is not wired, `for_test`'s empty secret source
/// answers `TokenNotSet` and the test fails.
#[tokio::test]
async fn scout_builder_slack_endpoint_reaches_fetch_slack_via_seam() {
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

/// [T-SB006] `with_egress(Proxied)` drives the `Scout::fetch` → `fetch_page`
/// egress plumbing end-to-end: a public-domain fetch routes through a local
/// forward proxy and returns the body, while the injected `FailingDnsResolver`
/// is never consulted (Proxied skips scout's DNS pre-check). This exercises the
/// `with_egress` seam and proves `query.rs` forwards `Scout.egress` into
/// `FetchOptions.egress`. It complements the fetch_page-level T-F073/T-F074: those
/// pin the proxied client shape, this pins the builder → query wiring that
/// produces it. A regression to `Direct` would consult the resolver and surface
/// as a `DnsResolution` error instead of the body.
#[tokio::test]
async fn scout_builder_with_egress_routes_proxied_fetch_through_proxy() {
    // Rich body (no <script>, >100 visible chars) so `is_js_dependent` /
    // `is_thin_extract` stay false and the CDP fallback never fires.
    let body = "<html><body><h1>Proxied Article</h1><p>proxied body content long \
        enough to clear the thin-body and thin-extract thresholds so the JS \
        rendering fallback path is never taken in this proxied fetch test.</p>\
        </body></html>";
    let Some((proxy_url, handle)) = spawn_forward_proxy(body) else {
        return; // loopback bind unavailable — cannot exercise the proxy path
    };

    // Mirror what production `build_default_clients` builds for Proxied: a
    // proxied, guard-free client (no `SsrfResolver`, which by design blocks the
    // loopback proxy). `for_test`'s default `fetch_http` is the Direct
    // guard-carrying client, so it must be replaced via `with_fetch_http`.
    let fetch_http = test_client_builder()
        .redirect(Policy::none())
        .proxy(Proxy::all(&proxy_url).expect("proxy url"))
        .build()
        .unwrap();
    let scout = ScoutBuilder::for_test()
        .with_fetch_http(fetch_http)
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
            value.and_then(Redacted::new)
        })
    }
}

/// [T-SB007] [T-GH018] [T-GH019] The cached GitHub client sends the resolved
/// token on the wire and also caches an anonymous client when no token exists.
#[tokio::test]
async fn github_resolves_once_and_sends_only_the_resolved_bearer() {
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

/// [T-SB008] [T-SB010] Overlapping first uses share each provider's client.
#[tokio::test]
async fn brave_and_slack_resolve_once_on_first_use() {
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

/// [T-SB009] Failed Brave and Slack client construction is retried.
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

/// [T-SB011] `repo-overview` and a non-Slack `fetch` that both succeed never
/// ask for a secret, so they never run the Keychain lookup.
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

    let fetch_http = test_client_builder()
        .redirect(Policy::none())
        .proxy(Proxy::all(server.uri()).expect("proxy url"))
        .build()
        .unwrap();
    let scout = ScoutBuilder::for_test()
        .with_secret_source(ScriptedSource::new([]))
        .with_fetch_http(fetch_http)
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

/// [T-SB012] `for_test` resolves no Brave key or Slack token, so a test that
/// does not inject an endpoint or a source never sees the developer's env var
/// or Keychain.
#[tokio::test]
async fn for_test_resolves_no_secret() {
    let scout = ScoutBuilder::for_test().build();

    let brave = scout.brave().await.map(|_| ()).unwrap_err();
    let slack = scout.slack().await.map(|_| ()).unwrap_err();

    assert_eq!(brave.error_kind(), ErrorCode::UsageError);
    assert_eq!(slack.error_kind(), ErrorCode::UsageError);
}
