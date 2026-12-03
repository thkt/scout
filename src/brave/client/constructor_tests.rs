use super::*;
use crate::test_support::{test_client, try_spawn_mock_server};
use wiremock::matchers::{header, method};
use wiremock::{Mock, ResponseTemplate};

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

    let client = BraveClient::new(
        test_client(),
        Redacted::new("real-key").unwrap(),
        RetryPolicy::new(0, Clock::System),
    );
    let debug = format!("{client:?}");
    assert!(
        debug.contains(API_BASE),
        "production base must be API_BASE, got: {debug}"
    );
    assert!(
        !debug.contains("real-key"),
        "debug output must not reveal the key, got: {debug}"
    );

    assert_eq!(
        debug,
        format!(
            r#"BraveClient {{ base_url: "{API_BASE}", max_retries: 0, api_key: "<redacted>", .. }}"#
        )
    );

    let results = client
        .at_base_url(&server.uri())
        .search("foo", Lang::Auto)
        .await
        .expect("the request carrying the resolved key must be answered");
    assert_eq!(results.len(), 1);
}

#[test]
fn production_base_url_is_https() {
    let url = BraveClient::new(
        test_client(),
        Redacted::new("test").unwrap(),
        RetryPolicy::new(0, Clock::System),
    )
    .base_url;
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.as_str(), API_BASE);
}
