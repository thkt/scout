use std::assert_matches;

use super::*;

#[test]
fn public_http_and_https_urls_are_accepted() {
    for url in [
        "http://example.com",
        "https://example.com",
        "https://8.8.8.8/dns",
        "http://[2001:db8::1]/page",
    ] {
        assert!(validate_url_sync(url).is_ok(), "should accept: {url}");
    }
}

#[test]
fn non_http_schemes_and_unparseable_urls_are_rejected() {
    for url in ["ftp://example.com", "file:///tmp/test", "not-a-url"] {
        assert!(validate_url_sync(url).is_err(), "should reject: {url}");
    }
}

const FQDNS_WITH_TRAILING_DOT: [&str; 5] = [
    "http://localhost./secret",
    "http://evil.localhost./secret",
    "http://svc.internal./config",
    "http://printer.local./status",
    "http://evil.in-addr.arpa./ptr",
];

#[test]
fn internal_hosts_including_trailing_dot_fqdns_are_rejected_as_internal_host() {
    for url in [
        "http://localhost/secret",
        "http://127.0.0.1/secret",
        "http://10.0.0.1/internal",
        "http://192.168.1.1/router",
        "http://172.16.0.1/internal",
        "http://169.254.169.254/latest/meta-data",
        "http://[::1]/secret",
        "http://evil.localhost/secret",
        "http://a.b.localhost/secret",
        "http://[::ffff:127.0.0.1]/secret",
        "http://[::ffff:169.254.169.254]/metadata",
        "http://[::ffff:10.0.0.1]/internal",
        "http://[::7f00:1]/secret",
        "http://[::a9fe:a9fe]/metadata",
        "http://[fe80::1]/secret",
        "http://[fd00::1]/secret",
        "http://[fc00::1]/secret",
        "http://100.64.0.1/internal",
        "http://100.127.255.254/cgn",
        "http://0.1.0.0/test",
        "http://0.255.255.255/test",
        "http://evil.in-addr.arpa/ptr",
        "http://test.home.arpa/local",
    ]
    .into_iter()
    .chain(FQDNS_WITH_TRAILING_DOT)
    {
        assert_matches!(
            validate_url_sync(url),
            Err(FetchError::InternalHost),
            "should block as InternalHost: {url}"
        );
    }
}

#[test]
fn addresses_just_outside_the_cgn_range_are_allowed() {
    for (url, position) in [
        ("http://100.63.255.255/", "one below CGN start 100.64.0.0"),
        ("http://100.128.0.0/", "one above CGN end 100.127.255.255"),
    ] {
        assert!(
            validate_url_sync(url).is_ok(),
            "should allow public IP outside CGN: {url} ({position})"
        );
    }
}

#[tokio::test]
async fn proxied_mode_validates_a_public_domain_url_without_consulting_the_dns_resolver() {
    let resolver = FailingDnsResolver("lookup failed".into());
    let result = ssrf_check(
        "https://example.com/page",
        &resolver,
        &EgressMode::Proxied("http://proxy.example:8080".to_owned()),
    )
    .await;
    assert!(
        result.is_ok(),
        "proxied mode must skip the DNS pre-check and validate the public domain, got: {result:?}"
    );
}

#[tokio::test]
async fn proxied_mode_rejects_a_literal_private_ip_url_with_internalhost() {
    let resolver = FailingDnsResolver("lookup failed".into());
    let result = ssrf_check(
        "http://127.0.0.1/secret",
        &resolver,
        &EgressMode::Proxied("http://proxy.example:8080".to_owned()),
    )
    .await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "proxied mode must still reject a literal private IP, got: {result:?}"
    );
}

#[tokio::test]
async fn proxied_mode_rejects_a_localhost_domain_url_with_internalhost() {
    let resolver = FailingDnsResolver("lookup failed".into());
    let result = ssrf_check(
        "http://localhost/secret",
        &resolver,
        &EgressMode::Proxied("http://proxy.example:8080".to_owned()),
    )
    .await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "proxied mode must still reject a localhost domain, got: {result:?}"
    );
}

#[test]
fn private_ipv4_embedded_in_nat64_or_6to4_is_blocked_and_public_ipv4_is_allowed() {
    for (url, embedded) in [
        ("http://[64:ff9b::a00:1]/", "NAT64 10.0.0.1"),
        ("http://[64:ff9b::7f00:1]/", "NAT64 127.0.0.1"),
        ("http://[64:ff9b::a9fe:a9fe]/", "NAT64 169.254.169.254"),
        ("http://[2002:a00:1::1]/", "6to4 10.0.0.1"),
        ("http://[2002:c0a8:101::]/", "6to4 192.168.1.1"),
    ] {
        assert_matches!(
            validate_url_sync(url),
            Err(FetchError::InternalHost),
            "should block as InternalHost: {url} ({embedded})"
        );
    }
    for (url, embedded) in [
        ("http://[64:ff9b::808:808]/", "NAT64 8.8.8.8"),
        ("http://[2002:808:808::1]/", "6to4 8.8.8.8"),
        ("http://[64:ff9c::a00:1]/", "one above the NAT64 prefix"),
        ("http://[2003:a00:1::1]/", "one above the 6to4 prefix"),
    ] {
        assert!(
            validate_url_sync(url).is_ok(),
            "should accept: {url} ({embedded})"
        );
    }
}

#[test]
fn private_ipv4_behind_the_local_use_nat64_prefix_is_blocked() {
    assert_matches!(
        validate_url_sync("http://[64:ff9b:1::a9fe:a9fe]/"),
        Err(FetchError::InternalHost),
        "169.254.169.254 behind the local-use prefix must be blocked"
    );
    assert!(validate_url_sync("http://[64:ff9b:1::808:808]/").is_ok());
}
