use super::*;
use crate::test_support::{test_client, try_spawn_mock_server};
use wiremock::matchers::{header, method};
use wiremock::{Mock, ResponseTemplate};

/// [T-RC001] A key neither the env var nor the Keychain held surfaces as
/// `BraveError::ApiKeyNotSet`.
#[test]
fn from_secret_returns_api_key_not_set_without_a_key() {
    let result = BraveClient::from_secret(test_client(), DEFAULT_MAX_RETRIES, None);
    assert!(
        matches!(result, Err(BraveError::ApiKeyNotSet)),
        "expected ApiKeyNotSet, got: {result:?}"
    );
}

/// [T-RC003] A client built from a resolved key sends that key as
/// `X-Subscription-Token`, and its production base is the Brave web search API.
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

    let client = BraveClient::from_secret(test_client(), 0, Redacted::new("real-key"))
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
        .search("foo", None)
        .await
        .expect("the request carrying the resolved key must be answered");
    assert_eq!(results.len(), 1);
}

/// [T-RC006] A client built from a resolved key refuses a plain-HTTP base URL
/// before sending anything.
#[tokio::test]
async fn client_from_resolved_key_rejects_http_base_url() {
    let client = BraveClient::from_secret(test_client(), 0, Redacted::new("k"))
        .expect("expected Ok(client) from valid key")
        .at_base_url_enforcing_https("http://127.0.0.1:1/search");
    let result = client.search("foo", None).await;
    assert!(
        matches!(result, Err(BraveError::InsecureBaseUrl)),
        "expected InsecureBaseUrl, got: {result:?}"
    );
}
