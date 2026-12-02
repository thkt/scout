use std::assert_matches;

use super::*;
use crate::test_support::{test_client, try_spawn_mock_server};
use wiremock::matchers::{header, method};
use wiremock::{Mock, ResponseTemplate};

#[test]
fn missing_brave_key_is_api_key_not_set() {
    let result = BraveClient::from_secret(test_client(), DEFAULT_MAX_RETRIES, None, Clock::System);
    assert_matches!(
        result,
        Err(BraveError::ApiKeyNotSet),
        "expected ApiKeyNotSet, got: {result:?}"
    );
}

#[tokio::test]
async fn client_from_resolved_key_sends_it_and_targets_brave_api() {
    let Some(server) = try_spawn_mock_server("brave::constructor").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(header("X-Subscription-Token", "real-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "web": {"results": [
                {"url": "https://example.com", "title": "Example", "description": "snippet"}
            ]}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client =
        BraveClient::from_secret(test_client(), 0, Redacted::new("real-key"), Clock::System)
            .expect("expected Ok(client) from valid key");
    let debug = format!("{client:?}");
    assert!(
        debug.contains(API_BASE),
        "production base must be API_BASE, got: {debug}"
    );
    assert!(
        !debug.contains("real-key"),
        "debug output must not reveal the key, got: {debug}"
    );

    let results = client
        .at_base_url(&server.uri())
        .search("foo", Lang::Auto)
        .await
        .expect("the request carrying the resolved key must be answered");
    assert_eq!(results.len(), 1);
}

#[test]
fn client_refuses_a_plain_http_base_url_and_accepts_https() {
    let client = || {
        BraveClient::from_secret(test_client(), 0, Redacted::new("k"), Clock::System)
            .expect("expected Ok(client) from valid key")
    };
    let http = client().at_base_url_enforcing_https("http://127.0.0.1:1/search");
    assert!(
        http.is_none(),
        "expected None for an http base, got: {http:?}"
    );
    let https = client().at_base_url_enforcing_https("https://127.0.0.1:1/search");
    assert!(https.is_some(), "expected Some for an https base");
}

#[test]
fn production_base_url_is_https() {
    let url = api_base();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.as_str(), API_BASE);
}
