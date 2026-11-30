//! `ScoutBuilder`: the dependency-injection seam for constructing `Scout`.

use std::env;
use std::sync::Arc;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Proxy};
use tokio::sync::{OnceCell, watch};

#[cfg(test)]
use crate::brave::client::BraveClient;
use crate::clock::{Clock, SystemClock};
use crate::fetch::{
    DnsResolver, EgressMode, Fetcher, SsrfResolver, TokioDnsResolver, detect_egress_mode,
};
#[cfg(test)]
use crate::github::GitHubClient;
#[cfg(test)]
use crate::secret_source::StaticSecretSource;
use crate::secret_source::{SecretSource, SystemSecrets};
#[cfg(test)]
use crate::slack::SlackClient;
#[cfg(test)]
use crate::test_support::test_client_builder;

use super::{RuntimeConfig, Scout, ScoutError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Per-request timeout for a single HTTP call. `pub(super)` so the config
/// invariant test can assert the outer `github_timeout` exceeds it.
pub(super) const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;

/// Test seam for `Scout`. Production goes through `Scout::new`, which calls
/// `ScoutBuilder::from_env()?.with_not_found_candidates(..).build()`; tests use
/// the `with_*` setters to
/// inject `Clock` / `DnsResolver` doubles or to point `Brave` / `GitHub` /
/// `Slack` at wiremock endpoints without reaching into private fields.
/// `build` is sync + infallible so fallibility stays in `from_env`.
pub(super) struct ScoutBuilder {
    http: Client,
    /// The client `build_clients_from` shapes for `egress`. `with_egress`
    /// rebuilds it, so it always matches the egress mode `build()` installs.
    fetch_http: Client,
    /// A test's replacement for `fetch_http`, kept apart so it wins over the
    /// egress-derived client regardless of setter order.
    #[cfg(test)]
    fetch_http_override: Option<Client>,
    clock: Arc<dyn Clock>,
    secret_source: Arc<dyn SecretSource>,
    dns: Arc<dyn DnsResolver>,
    /// Egress mode detected from the environment in `from_env`. Shapes
    /// `fetch_http` (via `build_default_clients`) and is moved into the
    /// `Fetcher` that `build()` gives `Scout`. `for_test` defaults to `Direct`.
    egress: EgressMode,
    cancel: watch::Sender<bool>,
    config: RuntimeConfig,
    not_found_candidates: bool,
    /// Pre-initialize `Scout.github` (`OnceCell`) with a test client pointed at
    /// this base URL so `Scout::github()` returns it without resolving a token.
    #[cfg(test)]
    github_endpoint: Option<String>,
    /// Pre-init `Scout.brave` (`OnceCell`) with a test client pointed at this
    /// base URL so `Scout::brave()` returns it without resolving the key.
    /// `None` (production) preserves lazy init. Mirrors `github_endpoint`.
    #[cfg(test)]
    brave_endpoint: Option<String>,
    /// Pre-init `Scout.slack` (`OnceCell`) with a test client pointed at this
    /// base URL so `Scout::slack()` returns it without reading `SLACK_TOKEN`.
    /// `None` (production) preserves lazy init. Mirrors `github_endpoint`.
    #[cfg(test)]
    slack_endpoint: Option<String>,
}

/// Build the two `reqwest::Client`s shared between production and test paths
/// (redirect-limited + redirect-none). Extracted so `from_env` and `for_test`
/// stay in sync — drift here would change SSRF / timeout posture asymmetrically.
///
/// `egress` shapes only `fetch_http`; the redirect-limited `http` client (Brave,
/// GitHub, Slack) is identical in both modes. In `Direct` mode `fetch_http`
/// carries the connect-time `SsrfResolver` guard. In `Proxied` mode it
/// instead routes every request through `Proxy::all` and drops that guard: the
/// proxy (not scout) resolves and dials, and the guard would block the
/// loopback/private proxy address itself. `ssrf_check` still rejects literal
/// private/loopback targets per hop, so dropping the guard does not open SSRF to
/// a caller-supplied URL.
#[expect(
    clippy::disallowed_methods,
    reason = "the one production constructor; it sets each client's proxy policy itself"
)]
fn build_default_clients(egress: &EgressMode) -> Result<(Client, Client), ScoutError> {
    build_clients_from(egress, Client::builder)
}

/// `base` is the only part tests replace: they pass a builder that ignores the
/// proxy variables, and every other setting stays shared with production.
fn build_clients_from(
    egress: &EgressMode,
    base: fn() -> ClientBuilder,
) -> Result<(Client, Client), ScoutError> {
    // Set a shared User-Agent so a new API call cannot silently omit it.
    let http = base()
        .user_agent(crate::USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(HTTP_TIMEOUT)
        .redirect(Policy::limited(MAX_REDIRECTS))
        .build()
        .map_err(|e| ScoutError::io_error(format!("HTTP client init failed: {e}")))?;

    // Automatic redirects would bypass download's per-hop SSRF validation;
    // the client must leave redirect handling to scout.
    let fetch_builder = base()
        .user_agent(crate::USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(HTTP_TIMEOUT)
        .redirect(Policy::none());
    let fetch_builder = match egress {
        EgressMode::Proxied(url) => fetch_builder.proxy(
            Proxy::all(url).map_err(|e| ScoutError::io_error(format!("proxy init failed: {e}")))?,
        ),
        // `no_proxy` turns off reqwest's own proxy discovery. With it on,
        // reqwest could dial a proxy from a source `detect_egress_mode` does
        // not read, and the guard below would validate the proxy address in
        // place of the target.
        EgressMode::Direct => fetch_builder
            .no_proxy()
            .dns_resolver(Arc::new(SsrfResolver::new(TokioDnsResolver))),
    };
    let fetch_http = fetch_builder
        .build()
        .map_err(|e| ScoutError::io_error(format!("HTTP client init failed: {e}")))?;
    Ok((http, fetch_http))
}

impl ScoutBuilder {
    /// Read `SCOUT_*` env vars and construct the two `reqwest::Client`s. The
    /// Brave key, Slack token, and GitHub token stay unresolved until a command
    /// needs them.
    pub(super) fn from_env() -> Result<Self, ScoutError> {
        let config = RuntimeConfig::from_env()?;
        let egress = detect_egress_mode(|name| env::var(name).ok());
        let (http, fetch_http) = build_default_clients(&egress)?;
        Ok(Self {
            http,
            fetch_http,
            clock: Arc::new(SystemClock),
            secret_source: Arc::new(SystemSecrets),
            dns: Arc::new(TokioDnsResolver),
            egress,
            cancel: watch::channel(false).0,
            config,
            not_found_candidates: true,
            #[cfg(test)]
            fetch_http_override: None,
            #[cfg(test)]
            github_endpoint: None,
            #[cfg(test)]
            brave_endpoint: None,
            #[cfg(test)]
            slack_endpoint: None,
        })
    }

    /// Test entry point. Uses `RuntimeConfig::for_test()` and does NOT read
    /// `SCOUT_*` env vars so a stray `SCOUT_MAX_RETRIES=abc` in the developer
    /// environment cannot panic unrelated tests. Building the clients only
    /// fails on TLS init, which would be a real bug — `.expect` is
    /// appropriate.
    ///
    /// The default secret source returns no credentials for any service.
    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        let (http, fetch_http) =
            build_clients_from(&EgressMode::Direct, test_client_builder).expect("test client init");
        Self {
            http,
            fetch_http,
            clock: Arc::new(SystemClock),
            secret_source: Arc::new(StaticSecretSource(None)),
            dns: Arc::new(TokioDnsResolver),
            egress: EgressMode::Direct,
            cancel: watch::channel(false).0,
            config: RuntimeConfig::for_test(),
            not_found_candidates: true,
            fetch_http_override: None,
            github_endpoint: None,
            brave_endpoint: None,
            slack_endpoint: None,
        }
    }

    /// Observe or supply credentials at the normal lazy client boundary.
    #[cfg(test)]
    pub(super) fn with_secret_source(mut self, secret_source: Arc<dyn SecretSource>) -> Self {
        self.secret_source = secret_source;
        self
    }

    #[cfg(test)]
    pub(super) fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(test)]
    pub(super) fn with_dns(mut self, dns: Arc<dyn DnsResolver>) -> Self {
        self.dns = dns;
        self
    }

    /// Override the egress mode `build()` installs into `Scout`'s `Fetcher` so a test
    /// can drive the Proxied `fetch` path without setting process-wide proxy env.
    /// Rebuilds `fetch_http` through `build_clients_from`, the function
    /// production uses, so a `Proxied` mode gets the proxied, guard-free client
    /// production builds for it. A `with_fetch_http` override still wins.
    #[cfg(test)]
    pub(super) fn with_egress(mut self, egress: EgressMode) -> Self {
        let (_, fetch_http) =
            build_clients_from(&egress, test_client_builder).expect("test client init");
        self.fetch_http = fetch_http;
        self.egress = egress;
        self
    }

    /// Replace the fetch HTTP client so a test can point `fetch` at a loopback
    /// wiremock server. Production `fetch_http` carries the connect-time
    /// `SsrfResolver` guard, which by design blocks loopback; a test
    /// supplies a guard-free client (e.g. via reqwest `.resolve()`) paired with
    /// a public-IP `with_dns` so the pre-flight `ssrf_check` still passes. This
    /// seam is test-only and never weakens the production guard — `from_env`
    /// keeps `build_default_clients`. The SSRF contract stays pinned by the
    /// dedicated `blocks_ssrf_to_localhost` and `fetch_blocks_dns_rebind_at_connect_time`
    /// `Fetcher::page` tests, not by this client.
    #[cfg(test)]
    pub(super) fn with_fetch_http(mut self, client: Client) -> Self {
        self.fetch_http_override = Some(client);
        self
    }

    /// Whether a not-found `repo-read` looks up path candidates. Only the JSON
    /// envelope renders them, so the Markdown path turns the lookup off.
    pub(super) fn with_not_found_candidates(mut self, enabled: bool) -> Self {
        self.not_found_candidates = enabled;
        self
    }

    /// Inject a short outer GitHub-command timeout so a test can force the
    /// `run()`-level guard to trip against a delayed wiremock response without
    /// waiting the production default. `RuntimeConfig` is `Copy`, so the field
    /// assignment leaves the rest of the config untouched.
    #[cfg(test)]
    pub(super) fn with_github_timeout(mut self, timeout: Duration) -> Self {
        self.config.github_timeout = timeout;
        self
    }

    /// The `search` counterpart of `with_github_timeout`: a test forces the
    /// `run()`-level guard to trip against a delayed Brave response.
    #[cfg(test)]
    pub(super) fn with_search_timeout(mut self, timeout: Duration) -> Self {
        self.config.search_timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(super) fn with_research_timeout(mut self, timeout: Duration) -> Self {
        self.config.research_timeout = timeout;
        self
    }

    /// The `fetch_slack` counterpart of `with_github_timeout`: a test forces the
    /// `tokio::time::timeout` around `fetch_message` to trip against a delayed
    /// wiremock response instead of waiting the production 60s.
    #[cfg(test)]
    pub(super) fn with_slack_timeout(mut self, timeout: Duration) -> Self {
        self.config.slack_timeout = timeout;
        self
    }

    /// Re-uses the builder's `http` so wiremock servers share the test client
    /// (avoids spawning a second `reqwest` connection pool per test).
    #[cfg(test)]
    pub(super) fn with_brave_endpoint(mut self, endpoint: &str) -> Self {
        self.brave_endpoint = Some(endpoint.to_owned());
        self
    }

    /// `build()` pre-inits `Scout.github`'s `OnceCell` with a client pointed
    /// here, so `Scout::github()` never resolves credentials.
    #[cfg(test)]
    pub(super) fn with_github_endpoint(mut self, endpoint: &str) -> Self {
        self.github_endpoint = Some(endpoint.to_owned());
        self
    }

    /// Mirrors `with_github_endpoint` for `Scout.slack`, so `Scout::slack()`
    /// never reads `SLACK_TOKEN`.
    #[cfg(test)]
    pub(super) fn with_slack_endpoint(mut self, endpoint: &str) -> Self {
        self.slack_endpoint = Some(endpoint.to_owned());
        self
    }

    pub(super) fn build(self) -> Scout {
        let github = OnceCell::new();
        #[cfg(test)]
        if let Some(endpoint) = self.github_endpoint.as_deref() {
            let _ = github.set(
                GitHubClient::with_base_url(self.http.clone(), endpoint)
                    .with_clock(self.clock.clone()),
            );
        }
        let slack = OnceCell::new();
        #[cfg(test)]
        if let Some(endpoint) = self.slack_endpoint.as_deref() {
            let _ = slack.set(
                SlackClient::with_base_url(self.http.clone(), endpoint)
                    .with_clock(self.clock.clone()),
            );
        }
        let brave = OnceCell::new();
        #[cfg(test)]
        if let Some(endpoint) = self.brave_endpoint.as_deref() {
            let _ = brave.set(
                BraveClient::with_base_url(self.http.clone(), endpoint)
                    .with_clock(self.clock.clone()),
            );
        }
        #[cfg(test)]
        let fetch_http = self.fetch_http_override.unwrap_or(self.fetch_http);
        #[cfg(not(test))]
        let fetch_http = self.fetch_http;
        Scout {
            http: self.http,
            fetcher: Fetcher::new(fetch_http, self.dns, self.egress, self.cancel),
            brave,
            github,
            slack,
            config: self.config,
            clock: self.clock,
            secret_source: self.secret_source,
            not_found_candidates: self.not_found_candidates,
        }
    }
}
