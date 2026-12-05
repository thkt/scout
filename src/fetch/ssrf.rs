use std::borrow::Cow;
use std::fmt;
#[cfg(test)]
use std::future::{Ready, ready};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use tokio::net::lookup_host;
use tokio::time::timeout;
use tracing::warn;

use super::FetchError;
use ip::is_private_ip;

mod ip;

const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) enum EgressMode {
    #[default]
    Direct,
    Proxied(String),
}

pub(crate) fn detect_egress_mode(mut lookup: impl FnMut(&str) -> Option<String>) -> EgressMode {
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        if let Some(url) = lookup(key).filter(|u| !u.trim().is_empty()) {
            return EgressMode::Proxied(url);
        }
    }
    EgressMode::Direct
}

#[cfg(any(test, feature = "js-rendering"))]
pub(super) async fn check_browser_request(url: &str, resolver: &dyn DnsResolver) -> bool {
    let check_url = if url.starts_with("http://") || url.starts_with("https://") {
        Cow::Borrowed(url)
    } else if let Some(rest) = url.strip_prefix("ws://") {
        Cow::Owned(format!("http://{rest}"))
    } else if let Some(rest) = url.strip_prefix("wss://") {
        Cow::Owned(format!("https://{rest}"))
    } else if url.starts_with("data:")
        || url.starts_with("about:")
        || url.starts_with("chrome:")
        || url.starts_with("blob:")
    {
        return true;
    } else {
        warn!(target: "scout::fetch::cdp::launch", url = %RedactedLogUrl(url), "SSRF: blocked browser subrequest with unrecognized scheme");
        return false;
    };
    ssrf_check(&check_url, resolver, &EgressMode::Direct)
        .await
        .is_ok()
}

#[cfg(test)]
mod browser_request_tests;

type DnsLookupFuture<'a> = BoxFuture<'a, Result<Vec<IpAddr>, FetchError>>;

pub(crate) trait DnsResolver: Send + Sync {
    fn lookup(&self, host: &str, port: u16) -> DnsLookupFuture<'_>;
}

pub(crate) struct TokioDnsResolver;

impl DnsResolver for TokioDnsResolver {
    fn lookup(&self, host: &str, port: u16) -> DnsLookupFuture<'_> {
        let target = format!("{host}:{port}");
        Box::pin(async move {
            let addrs = timeout(DNS_LOOKUP_TIMEOUT, lookup_host(target))
                .await
                .map_err(|_| FetchError::DnsResolution("DNS lookup timed out".to_owned()))?
                .map_err(|e| FetchError::DnsResolution(e.to_string()))?;
            Ok(addrs.map(|a| a.ip()).collect())
        })
    }
}

fn redact_url_credentials(raw: &str) -> Cow<'_, str> {
    if !raw.contains('@') {
        return Cow::Borrowed(raw);
    }
    let Ok(parsed) = url::Url::parse(raw) else {
        return Cow::Borrowed("[redacted-url]");
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        if parsed.host_str().is_none_or(str::is_empty) || parsed.scheme() == "file" {
            return Cow::Borrowed("[redacted-url]");
        }
        let userinfo = parsed[..url::Position::BeforeUsername].len()
            ..parsed[..url::Position::BeforeHost].len();
        let mut safe = String::from(parsed);
        safe.replace_range(userinfo, "");
        return Cow::Owned(safe);
    }
    Cow::Borrowed(raw)
}

pub(crate) struct RedactedLogUrl<'a>(pub &'a str);

impl fmt::Display for RedactedLogUrl<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&redact_url_credentials(self.0))
    }
}

#[derive(Debug, Clone)]
pub(super) struct ValidatedUrl(url::Url);

impl ValidatedUrl {
    pub(super) fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub(super) fn as_url(&self) -> &url::Url {
        &self.0
    }

    pub(super) fn into_string(self) -> String {
        self.0.into()
    }

    #[cfg(test)]
    pub(super) fn for_test(raw: &str) -> Self {
        Self(url::Url::parse(raw).expect("test URL must parse"))
    }
}

pub(super) async fn ssrf_check(
    raw: &str,
    resolver: &dyn DnsResolver,
    mode: &EgressMode,
) -> Result<ValidatedUrl, FetchError> {
    let parsed = validate_url_sync(raw)?;

    if matches!(mode, EgressMode::Direct)
        && let Some(url::Host::Domain(domain)) = parsed.host()
    {
        let port = parsed
            .port()
            .unwrap_or(if parsed.scheme() == "https" { 443 } else { 80 });
        let addrs = resolver.lookup(domain, port).await?;
        if addrs.is_empty() {
            return Err(FetchError::DnsResolution(format!(
                "DNS lookup for {domain} returned no addresses"
            )));
        }

        if first_blocked_ip("preflight", domain, &addrs).is_some() {
            return Err(FetchError::InternalHost);
        }
    }

    Ok(ValidatedUrl(parsed))
}

pub(super) fn first_blocked_ip(stage: &'static str, host: &str, ips: &[IpAddr]) -> Option<IpAddr> {
    let blocked = ips.iter().copied().find(|ip| is_private_ip(*ip))?;
    warn!(stage, host = %host, ip = %blocked, "blocked connect to private IP");
    Some(blocked)
}

fn validate_url_sync(raw: &str) -> Result<url::Url, FetchError> {
    let parsed = url::Url::parse(raw)?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err(FetchError::InvalidScheme),
    }
    if is_blocked_host(&parsed) {
        warn!(url = %redact_url_credentials(raw), "blocked fetch to internal/private host");
        return Err(FetchError::InternalHost);
    }
    Ok(parsed)
}

fn is_blocked_host(parsed: &url::Url) -> bool {
    match parsed.host() {
        Some(url::Host::Ipv4(v4)) => is_private_ip(IpAddr::V4(v4)),
        Some(url::Host::Ipv6(v6)) => is_private_ip(IpAddr::V6(v6)),
        Some(url::Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            let lower = lower.trim_suffix('.');
            lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower.ends_with(".arpa")
        }
        None => true,
    }
}

const PORT_REQWEST_REPLACES: u16 = 0;

pub(crate) struct SsrfResolver(pub(crate) Arc<dyn DnsResolver>);

impl Resolve for SsrfResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let inner = self.0.clone();
        Box::pin(async move {
            let host = name.as_str();
            let ips = inner.lookup(host, PORT_REQWEST_REPLACES).await?;
            if let Some(ip) = first_blocked_ip("connect", host, &ips) {
                return Err(format!("blocked connect to private IP {ip}").into());
            }
            let addrs = ips
                .into_iter()
                .map(|ip| SocketAddr::new(ip, PORT_REQWEST_REPLACES));
            Ok(Box::new(addrs) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) struct StaticDnsResolver(pub Vec<IpAddr>);

#[cfg(test)]
impl StaticDnsResolver {
    pub(crate) fn single(ip: &str) -> Self {
        Self(vec![ip.parse().expect("test IP must parse")])
    }

    pub(crate) fn public() -> Self {
        Self::single("93.184.216.34")
    }
}

#[cfg(test)]
impl DnsResolver for StaticDnsResolver {
    fn lookup(&self, _host: &str, _port: u16) -> DnsLookupFuture<'_> {
        let addrs = self.0.clone();
        Box::pin(async move { Ok(addrs) })
    }
}

#[cfg(test)]
impl<F, Fut> DnsResolver for F
where
    F: Fn(&str, u16) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Vec<IpAddr>, FetchError>> + Send + 'static,
{
    fn lookup(&self, host: &str, port: u16) -> DnsLookupFuture<'_> {
        Box::pin(self(host, port))
    }
}

#[cfg(test)]
pub(crate) fn failing_dns(message: &'static str) -> impl DnsResolver {
    move |_: &str, _| ready(Err(FetchError::DnsResolution(message.into())))
}

#[cfg(test)]
pub(crate) fn unexpected_dns(host: &str, port: u16) -> Ready<Result<Vec<IpAddr>, FetchError>> {
    panic!("proxied requests must not resolve {host}:{port} locally")
}

#[cfg(test)]
mod dns_tests;

#[cfg(test)]
mod egress_tests;

#[cfg(test)]
mod mixed_resolution_tests;
