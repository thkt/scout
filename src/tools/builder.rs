use std::env;
use std::sync::Arc;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Proxy};
use tokio::sync::OnceCell;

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

#[cfg(test)]
#[derive(Default)]
pub(super) struct ScoutBuilder {
    pub(super) fetch_http: Option<Client>,
    pub(super) dns: Option<Arc<dyn DnsResolver>>,
    pub(super) egress: Option<EgressMode>,
    pub(super) source: Option<Arc<dyn SecretSource>>,
    pub(super) clock: Option<Clock>,
    pub(super) brave_endpoint: Option<String>,
    pub(super) parallel_endpoint: Option<String>,
    pub(super) github_endpoint: Option<String>,
    pub(super) slack_endpoint: Option<String>,
}

fn build_scout(
    base: fn() -> ClientBuilder,
    egress: EgressMode,
    dns: Arc<dyn DnsResolver>,
    config: RuntimeConfig,
    not_found_candidates: bool,
) -> Result<Scout, ScoutError> {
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
    let fetch_builder = match &egress {
        EgressMode::Proxied(url) => fetch_builder.proxy(
            Proxy::all(url).map_err(|e| ScoutError::io_error(format!("proxy init failed: {e}")))?,
        ),
        EgressMode::Direct => fetch_builder
            .no_proxy()
            .dns_resolver(Arc::new(SsrfResolver(dns.clone()))),
    };
    Ok(Scout {
        http: api,
        search_http: search,
        fetcher: Fetcher::new(build(fetch_builder)?, dns, egress),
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
        build_scout(Client::builder, egress, dns, config, not_found_candidates)
    }
}

#[cfg(test)]
impl ScoutBuilder {
    fn test_scout(egress: EgressMode, base: fn() -> ClientBuilder) -> Scout {
        build_scout(
            base,
            egress,
            real_resolver(),
            RuntimeConfig::for_test(),
            true,
        )
        .expect("test client init")
    }

    pub(super) fn with_secrets(secrets: &[(&'static str, &'static str)]) -> Self {
        Self {
            source: Some(Arc::new(StaticSecretSource(
                secrets.iter().copied().collect(),
            ))),
            ..Self::default()
        }
    }

    pub(super) fn build(self) -> Scout {
        let mut scout = Self::test_scout(
            self.egress.unwrap_or(EgressMode::Direct),
            test_client_builder,
        );
        scout.fetcher.set_test_overrides(self.dns, self.fetch_http);
        scout.secrets.source = Some(
            self.source
                .unwrap_or_else(|| Arc::<StaticSecretSource>::default()),
        );
        if let Some(clock) = self.clock {
            scout.config.retry.clock = clock;
        }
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

    use super::ScoutBuilder;
    use crate::fetch::EgressMode;
    use crate::test_support::{mock_server_or_skip, test_client_builder};

    const CLOSED_PROXY: &str = "http://127.0.0.1:9";

    fn builder_with_inherited_proxy() -> ClientBuilder {
        test_client_builder().proxy(Proxy::all(CLOSED_PROXY).expect("static proxy URL is valid"))
    }

    #[tokio::test]
    async fn fetch_override_wins_in_both_egress_setting_orders() {
        let server = mock_server_or_skip!("builder::fetch_override");
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .expect(2)
            .mount(&server)
            .await;
        for override_first in [true, false] {
            let egress = Some(EgressMode::Proxied(CLOSED_PROXY.into()));
            let fetch_http = Some(test_client_builder().no_proxy().build().unwrap());
            let builder = if override_first {
                let initial = ScoutBuilder {
                    fetch_http,
                    ..ScoutBuilder::default()
                };
                ScoutBuilder { egress, ..initial }
            } else {
                let initial = ScoutBuilder {
                    egress,
                    ..ScoutBuilder::default()
                };
                ScoutBuilder {
                    fetch_http,
                    ..initial
                }
            };
            let response = builder
                .build()
                .fetcher
                .test_client()
                .get(server.uri())
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn direct_fetch_client_returns_redirects_unfollowed() {
        let server = mock_server_or_skip!("builder::fetch_redirect");
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/next"))
            .mount(&server)
            .await;
        let scout = ScoutBuilder::test_scout(EgressMode::Direct, test_client_builder);
        let response = scout
            .fetcher
            .test_client()
            .get(server.uri())
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn direct_fetch_client_ignores_a_proxy_the_base_builder_carries() {
        let server = mock_server_or_skip!("builder::direct_no_proxy");
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let scout = ScoutBuilder::test_scout(EgressMode::Direct, builder_with_inherited_proxy);
        let response = scout
            .fetcher
            .test_client()
            .get(server.uri())
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }
}
