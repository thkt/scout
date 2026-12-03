use std::env;
use std::sync::Arc;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Proxy};
use tokio::sync::{OnceCell, watch};

#[cfg(test)]
use crate::clock::Clock;
use crate::fetch::{
    DnsResolver, EgressMode, Fetcher, SsrfResolver, TokioDnsResolver, detect_egress_mode,
};
#[cfg(test)]
use crate::github::GitHubClient;
#[cfg(test)]
use crate::secret_source::SecretSource;
use crate::secret_source::Secrets;
#[cfg(test)]
use crate::secret_source::StaticSecretSource;
#[cfg(test)]
use crate::slack::SlackClient;
#[cfg(test)]
use crate::test_support::{real_resolver, test_client_builder};

use super::{RuntimeConfig, Scout, ScoutError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;

struct HttpClients {
    api: Client,
    search: Client,
    fetch: Client,
}

#[cfg(test)]
pub(super) struct ScoutBuilder {
    clients: HttpClients,
    fetch_http_override: Option<Client>,
    secret_source: Arc<dyn SecretSource>,
    dns: Arc<dyn DnsResolver>,
    egress: EgressMode,
    config: RuntimeConfig,
    not_found_candidates: bool,
    github_endpoint: Option<String>,
    brave_endpoint: Option<String>,
    parallel_endpoint: Option<String>,
    slack_endpoint: Option<String>,
}

fn build_clients_from(
    egress: &EgressMode,
    base: fn() -> ClientBuilder,
    dns: Arc<dyn DnsResolver>,
) -> Result<HttpClients, ScoutError> {
    let client = || {
        base()
            .user_agent(crate::USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(HTTP_TIMEOUT)
    };
    let build = |builder: ClientBuilder| {
        builder
            .build()
            .map_err(|e| ScoutError::io_error(format!("HTTP client init failed: {e}")))
    };
    let api = build(client().redirect(Policy::limited(MAX_REDIRECTS)))?;
    let search = build(client().redirect(Policy::custom(|attempt| {
        if attempt
            .previous()
            .first()
            .is_some_and(|first| first.origin() == attempt.url().origin())
        {
            Policy::limited(MAX_REDIRECTS).redirect(attempt)
        } else {
            attempt.error("cross-origin search redirect refused")
        }
    })))?;
    let fetch_builder = client().redirect(Policy::none());
    let fetch_builder = match egress {
        EgressMode::Proxied(url) => fetch_builder.proxy(
            Proxy::all(url).map_err(|e| ScoutError::io_error(format!("proxy init failed: {e}")))?,
        ),
        EgressMode::Direct => fetch_builder
            .no_proxy()
            .dns_resolver(Arc::new(SsrfResolver(dns))),
    };
    Ok(HttpClients {
        api,
        search,
        fetch: build(fetch_builder)?,
    })
}

impl Scout {
    #[expect(
        clippy::disallowed_methods,
        reason = "each client has its own proxy policy"
    )]
    pub(crate) fn new(not_found_candidates: bool) -> Result<Self, ScoutError> {
        let config = RuntimeConfig::from_env()?;
        let egress = detect_egress_mode(|name| env::var(name).ok());
        let dns: Arc<dyn DnsResolver> = Arc::new(TokioDnsResolver);
        let clients = build_clients_from(&egress, Client::builder, dns.clone())?;
        Ok(clients.into_scout(egress, dns, config, not_found_candidates))
    }
}

impl HttpClients {
    fn into_scout(
        self,
        egress: EgressMode,
        dns: Arc<dyn DnsResolver>,
        config: RuntimeConfig,
        not_found_candidates: bool,
    ) -> Scout {
        Scout {
            http: self.api,
            search_http: self.search,
            fetcher: Fetcher::new(self.fetch, dns, egress, watch::channel(false).0),
            config,
            not_found_candidates,
            secrets: Secrets::default(),
            github: OnceCell::new(),
            slack: OnceCell::new(),
            brave: OnceCell::new(),
            parallel: OnceCell::new(),
            #[cfg(test)]
            brave_endpoint: None,
            #[cfg(test)]
            parallel_endpoint: None,
        }
    }
}

#[cfg(test)]
impl ScoutBuilder {
    pub(super) fn for_test() -> Self {
        let egress = EgressMode::Direct;
        Self {
            clients: build_clients_from(&egress, test_client_builder, real_resolver())
                .expect("test client init"),
            egress,
            config: RuntimeConfig::for_test(),
            fetch_http_override: None,
            secret_source: Arc::<StaticSecretSource>::default(),
            dns: real_resolver(),
            not_found_candidates: true,
            github_endpoint: None,
            brave_endpoint: None,
            parallel_endpoint: None,
            slack_endpoint: None,
        }
    }

    pub(super) fn with_secret_source(mut self, secret_source: Arc<dyn SecretSource>) -> Self {
        self.secret_source = secret_source;
        self
    }

    pub(super) fn with_secrets(self, secrets: &[(&'static str, &'static str)]) -> Self {
        self.with_secret_source(Arc::new(StaticSecretSource(
            secrets.iter().copied().collect(),
        )))
    }

    pub(super) fn with_clock(mut self, clock: Clock) -> Self {
        self.config.retry.clock = clock;
        self
    }

    pub(super) fn with_dns(mut self, dns: Arc<dyn DnsResolver>) -> Self {
        self.dns = dns;
        self
    }

    pub(super) fn with_egress(mut self, egress: EgressMode) -> Self {
        self.clients.fetch = build_clients_from(&egress, test_client_builder, real_resolver())
            .expect("test client init")
            .fetch;
        self.egress = egress;
        self
    }

    pub(super) fn with_fetch_http(mut self, client: Client) -> Self {
        self.fetch_http_override = Some(client);
        self
    }

    pub(super) fn with_not_found_candidates(mut self, enabled: bool) -> Self {
        self.not_found_candidates = enabled;
        self
    }

    pub(super) fn with_github_timeout(mut self, timeout: Duration) -> Self {
        self.config.github_timeout = timeout;
        self
    }

    pub(super) fn with_search_timeout(mut self, timeout: Duration) -> Self {
        self.config.search_timeout = timeout;
        self
    }

    pub(super) fn with_research_timeout(mut self, timeout: Duration) -> Self {
        self.config.research_timeout = timeout;
        self
    }

    pub(super) fn with_slack_timeout(mut self, timeout: Duration) -> Self {
        self.config.slack_timeout = timeout;
        self
    }

    pub(super) fn with_brave_endpoint(mut self, endpoint: &str) -> Self {
        self.brave_endpoint = Some(endpoint.to_owned());
        self
    }

    pub(super) fn with_parallel_endpoint(mut self, endpoint: &str) -> Self {
        self.parallel_endpoint = Some(endpoint.to_owned());
        self
    }

    pub(super) fn with_github_endpoint(mut self, endpoint: &str) -> Self {
        self.github_endpoint = Some(endpoint.to_owned());
        self
    }

    pub(super) fn with_slack_endpoint(mut self, endpoint: &str) -> Self {
        self.slack_endpoint = Some(endpoint.to_owned());
        self
    }

    pub(super) fn build(mut self) -> Scout {
        if let Some(client) = self.fetch_http_override {
            self.clients.fetch = client;
        }
        let mut scout = self.clients.into_scout(
            self.egress,
            self.dns,
            self.config,
            self.not_found_candidates,
        );
        scout.secrets.source = Some(self.secret_source);
        scout.brave_endpoint = self.brave_endpoint;
        scout.parallel_endpoint = self.parallel_endpoint;
        if let Some(endpoint) = self.github_endpoint {
            scout.github = OnceCell::new_with(Some(GitHubClient::with_base_url(
                scout.http.clone(),
                &endpoint,
                scout.config.retry.clock,
            )));
        }
        if let Some(endpoint) = self.slack_endpoint {
            scout.slack = OnceCell::new_with(Some(SlackClient::with_base_url(
                scout.http.clone(),
                &endpoint,
                scout.config.retry.clock,
            )));
        }
        scout
    }
}

#[cfg(test)]
mod tests {
    use reqwest::{ClientBuilder, Proxy, StatusCode};
    use wiremock::matchers::method;
    use wiremock::{Mock, ResponseTemplate};

    use super::build_clients_from;
    use crate::fetch::EgressMode;
    use crate::test_support::{real_resolver, test_client_builder, try_spawn_mock_server};

    const CLOSED_PROXY: &str = "http://127.0.0.1:9";

    fn builder_with_inherited_proxy() -> ClientBuilder {
        test_client_builder().proxy(Proxy::all(CLOSED_PROXY).expect("static proxy URL is valid"))
    }

    #[tokio::test]
    async fn direct_fetch_client_returns_redirects_unfollowed() {
        let Some(server) = try_spawn_mock_server("builder::fetch_redirect").await else {
            return;
        };
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/next"))
            .mount(&server)
            .await;
        let clients = build_clients_from(&EgressMode::Direct, test_client_builder, real_resolver())
            .expect("client builds");

        let response = clients.fetch.get(server.uri()).send().await.unwrap();

        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn direct_fetch_client_ignores_a_proxy_the_base_builder_carries() {
        let Some(server) = try_spawn_mock_server("builder::direct_no_proxy").await else {
            return;
        };
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let clients = build_clients_from(
            &EgressMode::Direct,
            builder_with_inherited_proxy,
            real_resolver(),
        )
        .expect("client builds");

        let response = clients.fetch.get(server.uri()).send().await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }
}
