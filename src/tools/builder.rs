use std::env;
use std::sync::Arc;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Proxy};

use crate::fetch::{
    DnsResolver, EgressMode, Fetcher, SsrfResolver, TokioDnsResolver, detect_egress_mode,
};
use crate::openalex::OpenAlexClient;
use crate::secret_source::Secrets;
#[cfg(test)]
use crate::secret_source::{SecretSource, fixed_key};
#[cfg(test)]
use crate::test_support::{real_resolver, test_client_builder};
use crate::wayback::WaybackClient;

use super::{Format, RuntimeConfig, Scout, ScoutError};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;

#[cfg(test)]
#[derive(Default)]
pub(super) struct ScoutBuilder {
    pub(super) fetch_http: Option<Client>,
    pub(super) dns: Option<Arc<dyn DnsResolver>>,
    pub(super) egress: EgressMode,
    pub(super) source: Option<SecretSource>,
    pub(super) parallel_endpoint: Option<String>,
    pub(super) wayback_endpoint: Option<String>,
    pub(super) openalex_endpoint: Option<String>,
}

fn build_scout(
    base: fn() -> ClientBuilder,
    egress: EgressMode,
    dns: Arc<dyn DnsResolver>,
    config: RuntimeConfig,
    format: Format,
) -> Result<Scout, ScoutError> {
    let fetcher = match &egress {
        // reqwest validates the proxy scheme at build time. Preserve the
        // startup error even if the command never needs to fetch a page.
        EgressMode::Proxied(url) => {
            let proxy = Proxy::all(url)
                .map_err(|e| ScoutError::io_error(format!("proxy init failed: {e}")))?;
            let http = client(base)
                .redirect(Policy::none())
                .proxy(proxy)
                .build()
                .map_err(|e| ScoutError::io_error(format!("HTTP client init failed: {e}")))?;
            Fetcher::new(http, dns, egress)
        }
        EgressMode::Direct => {
            let resolver = Arc::new(SsrfResolver(dns.clone()));
            Fetcher::with_client_factory(
                move || {
                    client(base)
                        .redirect(Policy::none())
                        .no_proxy()
                        .dns_resolver(resolver.clone())
                        .build()
                },
                dns,
                egress,
            )
        }
    };
    Ok(Scout {
        format,
        client_builder: base,
        fetcher,
        config,
        secrets: Secrets::default(),
        #[cfg(test)]
        parallel_endpoint: None,
        #[cfg(test)]
        wayback_endpoint: None,
        #[cfg(test)]
        openalex_endpoint: None,
    })
}

fn client(base: fn() -> ClientBuilder) -> ClientBuilder {
    base()
        .user_agent(crate::USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(HTTP_TIMEOUT)
}

impl Scout {
    pub(super) fn search_client(&self) -> Result<Client, ScoutError> {
        client(self.client_builder)
            .redirect(Policy::custom(|attempt| {
                if attempt
                    .previous()
                    .first()
                    .is_some_and(|first| first.origin() == attempt.url().origin())
                {
                    Policy::limited(MAX_REDIRECTS).redirect(attempt)
                } else {
                    attempt.error("cross-origin search redirect refused")
                }
            }))
            .build()
            .map_err(|e| ScoutError::io_error(format!("HTTP client init failed: {e}")))
    }

    fn lookup_client(&self) -> reqwest::Result<Client> {
        client(self.client_builder)
            .redirect(Policy::limited(MAX_REDIRECTS))
            .build()
    }

    pub(super) fn wayback(&self) -> reqwest::Result<WaybackClient> {
        let client = WaybackClient::new(self.lookup_client()?);
        #[cfg(test)]
        let client = client.with_test_endpoint(self.wayback_endpoint.as_deref());
        Ok(client)
    }

    pub(super) fn openalex(&self) -> reqwest::Result<OpenAlexClient> {
        let client = OpenAlexClient::new(self.lookup_client()?);
        #[cfg(test)]
        let client = client.with_test_endpoint(self.openalex_endpoint.as_deref());
        Ok(client)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "each client has its own proxy policy"
    )]
    pub(crate) fn new(format: Format) -> Result<Self, ScoutError> {
        let config = RuntimeConfig::from_env()?;
        let egress = detect_egress_mode(|name| env::var(name).ok());
        let dns: Arc<dyn DnsResolver> = Arc::new(TokioDnsResolver);
        build_scout(Client::builder, egress, dns, config, format)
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
            Format::Both,
        )
        .expect("test client init")
    }

    pub(super) fn build(self) -> Scout {
        let mut scout = Self::test_scout(self.egress, test_client_builder);
        scout.fetcher.set_test_overrides(self.dns, self.fetch_http);
        scout.secrets.source = Some(self.source.unwrap_or_else(|| fixed_key(None)));
        scout.parallel_endpoint = self.parallel_endpoint;
        scout.wayback_endpoint = self.wayback_endpoint;
        scout.openalex_endpoint = self.openalex_endpoint;
        scout
    }
}

#[cfg(test)]
mod tests {
    use reqwest::{ClientBuilder, Proxy, StatusCode};
    use wiremock::{MockServer, ResponseTemplate};

    use super::{Scout, ScoutBuilder};
    use crate::fetch::EgressMode;
    use crate::test_support::{any_path, expect_route, mock_server_or_skip, test_client_builder};

    const CLOSED_PROXY: &str = "http://127.0.0.1:9";

    fn builder_with_inherited_proxy() -> ClientBuilder {
        test_client_builder().proxy(Proxy::all(CLOSED_PROXY).expect("static proxy URL is valid"))
    }

    #[tokio::test]
    async fn only_requested_clients_are_built_and_page_requests_share_a_pool() {
        use crate::secret_source::fixed_key;
        use std::ptr;
        use std::sync::atomic::{AtomicUsize, Ordering};

        static BUILDS: AtomicUsize = AtomicUsize::new(0);
        fn counted() -> ClientBuilder {
            BUILDS.fetch_add(1, Ordering::Relaxed);
            test_client_builder()
        }

        let server = mock_server_or_skip!("builder::lazy_clients");
        let rows = serde_json::json!({"results":[{"url":"https://example.org/", "excerpts":[]}]});
        expect_route(
            &server,
            any_path("POST"),
            1,
            ResponseTemplate::new(200).set_body_json(rows),
        )
        .await;
        let mut scout = ScoutBuilder::test_scout(EgressMode::Direct, counted);
        scout.secrets.source = Some(fixed_key(None));
        assert!(scout.run_cli(["search", "test"]).await.is_err());
        assert_eq!(BUILDS.load(Ordering::Relaxed), 0);

        scout.secrets.source = Some(fixed_key(Some("fixture")));
        scout.parallel_endpoint = Some(server.uri());
        scout.run_cli(["search", "test"]).await.unwrap();
        assert_eq!(BUILDS.load(Ordering::Relaxed), 1);
        let first = scout.fetcher.client().await.unwrap();
        let second = scout.fetcher.client().await.unwrap();
        assert!(ptr::eq(first, second));
        assert_eq!(BUILDS.load(Ordering::Relaxed), 2);
    }

    async fn fetch_status(scout: &Scout, server: &MockServer) -> StatusCode {
        scout
            .fetcher
            .client()
            .await
            .unwrap()
            .get(server.uri())
            .send()
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn fetch_override_wins_in_both_egress_setting_orders() {
        let server = mock_server_or_skip!("builder::fetch_override");
        expect_route(&server, any_path("GET"), 2, ResponseTemplate::new(200)).await;
        for override_first in [true, false] {
            let egress = EgressMode::Proxied(CLOSED_PROXY.into());
            let fetch_http = Some(test_client_builder().no_proxy().build().unwrap());
            let mut builder = ScoutBuilder::default();
            if override_first {
                builder.fetch_http = fetch_http;
                builder.egress = egress;
            } else {
                builder.egress = egress;
                builder.fetch_http = fetch_http;
            }
            assert_eq!(
                fetch_status(&builder.build(), &server).await,
                StatusCode::OK
            );
        }
    }

    #[tokio::test]
    async fn direct_fetch_ignores_inherited_proxies_and_leaves_redirects_unfollowed() {
        let server = mock_server_or_skip!("builder::direct_fetch");
        for base in [
            test_client_builder as fn() -> ClientBuilder,
            builder_with_inherited_proxy,
        ] {
            let scout = ScoutBuilder::test_scout(EgressMode::Direct, base);
            for expected in [StatusCode::OK, StatusCode::FOUND] {
                server.reset().await;
                let mut response = ResponseTemplate::new(expected.as_u16());
                if expected.is_redirection() {
                    response = response.insert_header("location", "/next");
                }
                expect_route(&server, any_path("GET"), 1, response).await;
                assert_eq!(fetch_status(&scout, &server).await, expected);
                server.verify().await;
            }
        }
    }
}
