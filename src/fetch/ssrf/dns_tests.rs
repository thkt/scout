use std::assert_matches;

use super::*;

#[tokio::test]
async fn domain_resolving_to_a_private_ip_is_blocked() {
    let resolver = StaticDnsResolver::single("127.0.0.1");
    let result = ssrf_check("https://evil.com/secret", &resolver, &EgressMode::Direct).await;
    assert_matches!(result, Err(FetchError::InternalHost));
}

#[tokio::test]
async fn domain_resolving_to_a_public_ip_passes() {
    let resolver = StaticDnsResolver::single("8.8.8.8");
    let result = ssrf_check("https://example.com/page", &resolver, &EgressMode::Direct).await;
    let validated = result.expect("a domain resolving to a public IP must pass the SSRF check");
    assert_eq!(validated.as_str(), "https://example.com/page");
}

#[tokio::test]
async fn dns_lookup_failure_returns_a_dns_resolution_error() {
    let resolver = FailingDnsResolver("lookup failed".into());
    let result = ssrf_check("https://example.com/page", &resolver, &EgressMode::Direct).await;
    assert_matches!(result, Err(FetchError::DnsResolution(_)));
}

#[tokio::test]
async fn public_ip_literal_passes_with_an_empty_resolver() {
    let resolver = StaticDnsResolver(vec![]);
    let result = ssrf_check("https://8.8.8.8/page", &resolver, &EgressMode::Direct).await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn domain_resolving_to_no_addresses_fails_closed() {
    let resolver = StaticDnsResolver(vec![]);
    let result = ssrf_check("https://evil.com/secret", &resolver, &EgressMode::Direct).await;
    assert_matches!(
        result,
        Err(FetchError::DnsResolution(_)),
        "empty DNS response must fail closed, got: {result:?}"
    );
}

#[tokio::test]
#[tracing_test::traced_test]
async fn connect_time_resolution_to_a_private_ip_is_blocked_with_a_warning() {
    let resolver = SsrfResolver(Arc::new(StaticDnsResolver::single("10.0.0.1")));
    let name = "evil.com".parse::<Name>().unwrap();
    let result = resolver.resolve(name).await;
    assert!(
        result.is_err(),
        "private IP must be blocked at connect time"
    );
    assert!(logs_contain("blocked connect to private IP"));
}

#[tokio::test]
async fn connect_time_resolution_preserves_public_address_order_and_duplicates() {
    for labels in [
        &[][..],
        &["8.8.8.8"][..],
        &["2606:4700:4700::1111", "8.8.8.8", "2606:4700:4700::1111"][..],
    ] {
        let ips: Vec<IpAddr> = labels.iter().map(|s| s.parse().unwrap()).collect();
        let expected: Vec<_> = ips.iter().map(|ip| SocketAddr::new(*ip, 0)).collect();
        let resolver = SsrfResolver(Arc::new(StaticDnsResolver(ips)));
        let addrs = resolver
            .resolve("example.com".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(addrs.collect::<Vec<_>>(), expected);
    }
}

#[test]
fn redaction_strips_username_and_password() {
    let url = "https://user:password@example.com/path";
    let safe = redact_url_credentials(url);
    assert!(!safe.contains("user"));
    assert!(!safe.contains("password"));
    assert!(safe.contains("example.com/path"));
}

#[test]
fn redaction_returns_a_url_without_userinfo_verbatim() {
    let url = "https://example.com/path";
    assert_eq!(redact_url_credentials(url), url);
}

#[test]
fn redaction_strips_a_username_without_password() {
    let url = "https://admin@example.com/";
    let safe = redact_url_credentials(url);
    assert!(!safe.contains("admin"));
    assert!(safe.contains("example.com"));
}

#[test]
fn redacted_log_url_display_strips_userinfo() {
    let formatted = format!("{}", RedactedLogUrl("https://user:secret@example.com/path"));
    assert!(!formatted.contains("secret"));
    assert!(!formatted.contains("user:"));
    assert!(formatted.contains("example.com/path"));
}

#[test]
fn unparseable_url_with_credentials_redacts_to_the_placeholder() {
    let unparseable_file_url_with_credentials = "file://user:pass@host/path";
    let safe = redact_url_credentials(unparseable_file_url_with_credentials);
    assert!(!safe.contains("user"), "username leaked: {safe}");
    assert!(!safe.contains("pass"), "password leaked: {safe}");
    assert_eq!(safe, "[redacted-url]");
}

#[test]
fn url_with_an_at_sign_in_the_path_is_returned_verbatim() {
    let url = "https://example.com/feed@v2";
    assert_matches!(
        redact_url_credentials(url),
        Cow::Borrowed(s) if s == url,
        "URL without userinfo must be returned verbatim"
    );
}

#[tokio::test]
async fn request_and_output_use_the_admitted_url_serialization() {
    use crate::test_support::test_client;
    let client = test_client();
    let resolver = StaticDnsResolver::public();
    for raw in [
        "HTTPS://EXAMPLE.COM:443/",
        "https://example.com/é?a=%2f#part",
        "http://example.com/a/../b?q=hello world",
    ] {
        let url = ssrf_check(raw, &resolver, &EgressMode::Direct)
            .await
            .unwrap();
        let old = client.get(url.as_str()).build().unwrap();
        let request = client.get(url.as_url().clone()).build().unwrap();
        assert_eq!(request.url(), old.url());
        let storage = url.as_str().as_ptr();
        let final_url = url.into_string();
        assert_eq!(final_url, old.url().as_str());
        assert_eq!(final_url.as_ptr(), storage);
    }
}

#[test]
fn removing_the_authority_userinfo_matches_url_setters() {
    for scheme in ["https", "HTTP", "ftp", "custom", "file"] {
        for userinfo in ["", "@", "u@", ":pw@", "u:%2F@", "名:abc@@"] {
            for host in ["", "example.com", "例.test", "[::1]:81"] {
                for rest in ["", "/a/../b?q=@#port", "/雪?name=%40"] {
                    let raw = format!("{scheme}://{userinfo}{host}{rest}");
                    let expected = if !raw.contains('@') {
                        raw.clone()
                    } else {
                        match url::Url::parse(&raw) {
                            Err(_) => "[redacted-url]".into(),
                            Ok(u) if u.username().is_empty() && u.password().is_none() => {
                                raw.clone()
                            }
                            Ok(mut u) => {
                                if u.set_username("").is_err() || u.set_password(None).is_err() {
                                    "[redacted-url]".into()
                                } else {
                                    u.into()
                                }
                            }
                        }
                    };
                    assert_eq!(redact_url_credentials(&raw), expected, "{raw}");
                }
            }
        }
    }
}

#[tokio::test]
async fn sharing_the_resolver_still_obtains_a_fresh_answer_at_connect() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Sequence(AtomicUsize);

    impl DnsResolver for Sequence {
        fn lookup(&self, host: &str, port: u16) -> DnsLookupFuture<'_> {
            assert_eq!(host, "example.com");
            let call = self.0.fetch_add(1, Ordering::Relaxed);
            assert_eq!(port, [443, PORT_REQWEST_REPLACES][call]);
            let ip = ["8.8.8.8", "1.1.1.1"][call].parse().unwrap();
            Box::pin(async move { Ok(vec![ip]) })
        }
    }

    let dns = Arc::new(Sequence::default());
    ssrf_check("https://example.com", &*dns, &EgressMode::Direct)
        .await
        .unwrap();
    let pending = SsrfResolver(dns.clone()).resolve("example.com".parse().unwrap());
    assert_eq!(dns.0.load(Ordering::Relaxed), 1);
    let answers: Vec<_> = pending.await.unwrap().collect();
    assert_eq!(answers, ["1.1.1.1:0".parse::<SocketAddr>().unwrap()]);
    assert_eq!(dns.0.load(Ordering::Relaxed), 2);
}
