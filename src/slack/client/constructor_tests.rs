use std::assert_matches;

use super::*;
use crate::test_support::{test_client, try_spawn_mock_server};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, ResponseTemplate};

#[test]
fn missing_token_is_rejected_as_token_not_set() {
    let result = SlackClient::from_secret(
        test_client(),
        None,
        RetryPolicy::new(DEFAULT_MAX_RETRIES, Clock::System),
    )
    .map(|_| ());
    assert_matches!(
        result,
        Err(SlackError::TokenNotSet),
        "expected TokenNotSet, got: {result:?}"
    );
}

#[tokio::test]
async fn user_token_is_sent_as_bearer_authorization() {
    let Some(server) = try_spawn_mock_server("slack::constructor").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/test.method"))
        .and(header("Authorization", "Bearer xoxp-real"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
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
fn bot_and_unrecognized_tokens_are_rejected_as_wrong_type() {
    for token in ["xoxb-bot-token", "garbage"] {
        let result = SlackClient::from_secret(
            test_client(),
            Redacted::new(token),
            RetryPolicy::new(DEFAULT_MAX_RETRIES, Clock::System),
        );
        assert!(matches!(result, Err(SlackError::TokenWrongType)));
    }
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
