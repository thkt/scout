use std::borrow::Cow;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use tokio::net::lookup_host;
use tokio::time::timeout;
use tracing::warn;

use super::FetchError;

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

type DnsLookupFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, FetchError>> + Send + 'a>>;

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
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return Cow::Borrowed("[redacted-url]");
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        if parsed.set_username("").is_err() || parsed.set_password(None).is_err() {
            return Cow::Borrowed("[redacted-url]");
        }
        return Cow::Owned(parsed.to_string());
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

    pub(super) fn join(&self, relative: &str) -> Result<url::Url, url::ParseError> {
        self.0.join(relative)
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
    let parsed = validate_url_sync(raw).map_err(|e| {
        if matches!(e, FetchError::InternalHost) {
            warn!(url = %redact_url_credentials(raw), "blocked fetch to internal/private host");
        }
        e
    })?;

    if matches!(mode, EgressMode::Proxied(_)) {
        return Ok(ValidatedUrl(parsed));
    }

    if let Some(url::Host::Domain(domain)) = parsed.host() {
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

fn is_cgn(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.octets()[0] == 0
                || v4.is_broadcast()
                || is_cgn(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unicast_link_local()
                || v6.is_unique_local()
                || v6
                    .to_ipv4()
                    .or_else(|| ipv4_behind_nat64_or_6to4(v6))
                    .is_some_and(|v4| is_private_ip(IpAddr::V4(v4)))
        }
    }
}

// source: https://www.rfc-editor.org/rfc/rfc6052#section-2.1
// source: https://www.rfc-editor.org/rfc/rfc8215#section-1
// source: https://www.rfc-editor.org/rfc/rfc3056#section-2
fn ipv4_behind_nat64_or_6to4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let segments = v6.segments();
    let (high, low) = match segments {
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0x64, 0xff9b, 1, _, _, _, high, low] => {
            (high, low)
        }
        [0x2002, high, low, ..] => (high, low),
        _ => return None,
    };
    Some(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)))
}

const PORT_REQWEST_REPLACES: u16 = 0;

pub(crate) struct SsrfResolver {
    inner: Arc<dyn DnsResolver>,
}

impl SsrfResolver {
    pub(crate) fn new(inner: impl DnsResolver + 'static) -> Self {
        Self {
            inner: Arc::new(inner),
        }
    }
}

impl Resolve for SsrfResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let inner = self.inner.clone();
        Box::pin(async move {
            let host = name.as_str();
            let ips = inner.lookup(host, PORT_REQWEST_REPLACES).await?;
            if let Some(ip) = first_blocked_ip("connect", host, &ips) {
                return Err(format!("blocked connect to private IP {ip}").into());
            }
            let addrs: Addrs = Box::new(
                ips.into_iter()
                    .map(|ip| SocketAddr::new(ip, PORT_REQWEST_REPLACES))
                    .collect::<Vec<_>>()
                    .into_iter(),
            );
            Ok(addrs)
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
pub(crate) struct FailingDnsResolver(pub String);

#[cfg(test)]
impl DnsResolver for FailingDnsResolver {
    fn lookup(&self, _host: &str, _port: u16) -> DnsLookupFuture<'_> {
        let message = self.0.clone();
        Box::pin(async move { Err(FetchError::DnsResolution(message)) })
    }
}

#[cfg(test)]
mod dns_tests;

#[cfg(test)]
mod egress_tests;

#[cfg(test)]
mod mixed_resolution_tests;
