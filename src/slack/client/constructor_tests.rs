use crate::classify::Classify;
use crate::envelope::ErrorCode;
use crate::test_support::{get_route, json_ok, mock_server_or_skip, test_client};

use super::*;
use wiremock::matchers::header;

#[test]
fn token_validation_returns_the_matching_usage_hint() {
    for token in [None, Some("xoxb-bot-token"), Some("garbage")] {
        let error = SlackClient::from_secret(
            test_client(),
            token.and_then(Redacted::new),
            RetryPolicy::new(DEFAULT_MAX_RETRIES, Clock::System),
        )
        .err()
        .expect("invalid credentials");
        let hint = match (&error, token) {
            (SlackError::TokenNotSet, None) => "security add-generic-password -s SLACK_TOKEN",
            (SlackError::TokenWrongType, Some(_)) => "Replace SLACK_TOKEN",
            _ => panic!("unexpected validation error: {error}"),
        };
        let class = error.classify();
        assert_eq!(class.kind, ErrorCode::UsageError);
        assert!(class.next_step.unwrap().contains(hint));
    }
}

#[tokio::test]
async fn user_token_is_sent_as_bearer_authorization() {
    let server = mock_server_or_skip!("slack::constructor");
    get_route("/test.method")
        .and(header("Authorization", "Bearer xoxp-real"))
        .respond_with(json_ok(serde_json::json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    let client = SlackClient::from_secret(
        test_client(),
        Redacted::new("xoxp-real"),
        RetryPolicy::new(0, Clock::System),
    )
    .expect("expected Ok(client) from valid token")
    .at_base_url(&server.uri());
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    result.expect("the request carrying the resolved token must be answered");
}

#[test]
fn production_base_url_is_https() {
    let url = SlackClient::from_secret(
        test_client(),
        Redacted::new("xoxp-test"),
        RetryPolicy::new(0, Clock::System),
    )
    .unwrap()
    .base_url;
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.as_str(), API_BASE);
}
