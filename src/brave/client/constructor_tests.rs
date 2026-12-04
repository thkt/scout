use super::*;
use crate::test_support::{json_ok, mock_server_or_skip, test_client};
use wiremock::Mock;
use wiremock::matchers::{header, method};

#[tokio::test]
async fn client_from_resolved_key_sends_it_and_targets_brave_api() {
    let server = mock_server_or_skip!("brave::constructor");
    Mock::given(method("GET"))
        .and(header("X-Subscription-Token", "real-key"))
        .respond_with(json_ok(serde_json::json!({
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
    assert!(!debug.contains("real-key"), "{debug}");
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
    let client = BraveClient::new(
        test_client(),
        Redacted::new("test").unwrap(),
        RetryPolicy::new(0, Clock::System),
    );
    assert_eq!(client.base_url.as_str(), API_BASE);
    assert_eq!(client.base_url.scheme(), "https");
}
