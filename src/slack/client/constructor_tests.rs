use super::*;
use crate::test_support::{test_client, try_spawn_mock_server};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, ResponseTemplate};

/// [T-SK033] A token neither the env var nor the Keychain held surfaces as
/// `SlackError::TokenNotSet`.
#[test]
fn missing_token_is_rejected_as_token_not_set() {
    // `.map(|_| ())` drops the `SlackClient` (no `Debug`) so the failure
    // message can format the `Result`.
    let result = SlackClient::from_secret(test_client(), DEFAULT_MAX_RETRIES, None).map(|_| ());
    assert!(
        matches!(result, Err(SlackError::TokenNotSet)),
        "expected TokenNotSet, got: {result:?}"
    );
}

/// [T-SK035] A client built from a resolved user token sends it as a
/// bearer token on every Slack API request.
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

    let client = SlackClient::from_secret(test_client(), 0, Redacted::new("xoxp-real"))
        .expect("expected Ok(client) from valid token")
        .at_base_url(&server.uri());
    let result: Result<DummyBody, _> = client.api_get_once("test.method", &[]).await;
    result.expect("the request carrying the resolved token must be answered");
}

/// [T-SK065] The `SLACK_TOKEN must be a User OAuth token` contract is enforced
/// at construction, so a bot token cannot pass through to fail later with an
/// opaque API error. A token read from the Keychain goes through the same check.
#[test]
fn bot_token_is_rejected_as_wrong_type() {
    let result = SlackClient::from_secret(
        test_client(),
        DEFAULT_MAX_RETRIES,
        Redacted::new("xoxb-bot-token"),
    )
    .map(|_| ());
    assert!(
        matches!(result, Err(SlackError::TokenWrongType)),
        "expected TokenWrongType for bot token, got: {result:?}"
    );
}

/// [T-SK066] from_secret rejects an arbitrary non-`xoxp-` string as
/// `TokenWrongType` — the prefix check covers any string outside Slack's
/// user-token taxonomy, not just bot tokens.
#[test]
fn token_without_user_prefix_is_rejected_as_wrong_type() {
    let result =
        SlackClient::from_secret(test_client(), DEFAULT_MAX_RETRIES, Redacted::new("garbage"))
            .map(|_| ());
    assert!(
        matches!(result, Err(SlackError::TokenWrongType)),
        "expected TokenWrongType for arbitrary string, got: {result:?}"
    );
}
