use super::*;

/// [T-FS022][T-FS023][T-FS024][T-FS027][T-FS029][T-FS031]
#[test]
fn first_available_proxy_wins_and_stops_further_lookups() {
    let keys = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];
    for first in 0..=keys.len() {
        let mut visited = Vec::new();
        let mode = detect_egress_mode(|name| {
            visited.push(name.to_owned());
            keys[first..]
                .contains(&name)
                .then(|| format!("http://proxy.example/{name}"))
        });
        let expected = keys.get(first).map_or(EgressMode::Direct, |name| {
            EgressMode::Proxied(format!("http://proxy.example/{name}"))
        });
        assert_eq!(mode, expected);
        assert_eq!(visited, keys[..(first + 1).min(keys.len())]);
    }
}

/// [T-FS025][T-FS026] Blank settings fall through to the next nonblank value.
#[test]
fn skips_blank_proxy_values() {
    for fallback in [None, Some("http://proxy.example:8080")] {
        let mode = detect_egress_mode(|name| match name {
            "HTTPS_PROXY" => Some(String::new()),
            "https_proxy" => Some("   ".to_owned()),
            "HTTP_PROXY" => fallback.map(str::to_owned),
            _ => None,
        });
        assert_eq!(
            mode,
            fallback.map_or(EgressMode::Direct, |url| EgressMode::Proxied(url.into()))
        );
    }
}
