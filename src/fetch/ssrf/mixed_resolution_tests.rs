use std::assert_matches;

use super::*;

fn public_and_private() -> StaticDnsResolver {
    StaticDnsResolver(vec![
        "93.184.216.34".parse().unwrap(),
        "10.0.0.1".parse().unwrap(),
    ])
}

#[tokio::test]
async fn preflight_refuses_a_host_whose_answers_mix_public_and_private_addresses() {
    let result = ssrf_check(
        "https://rebind.example/",
        &public_and_private(),
        &EgressMode::Direct,
    )
    .await;
    assert_matches!(result, Err(FetchError::InternalHost));
}

#[tokio::test]
async fn connect_refuses_a_host_whose_answers_mix_public_and_private_addresses() {
    let resolver = SsrfResolver(Arc::new(public_and_private()));
    let name = "rebind.example".parse::<Name>().unwrap();
    assert!(resolver.resolve(name).await.is_err());
}
