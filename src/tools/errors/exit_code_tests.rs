use crate::test_support::{expect_get, json_ok, test_client};
use std::assert_matches;

use super::*;
use crate::clock::Clock;
use crate::fetch::DeclaredType;
use crate::github::GitHubError;

#[test]
fn configuration_failures_are_usage_errors_with_exit_64() {
    check_errors(
        ErrorCode::UsageError,
        64,
        false,
        &[
            GitHubError::Forbidden("denied".into()).into(),
            FetchError::BrowserNotFound("not installed".into()).into(),
            SlackError::TokenNotSet.into(),
            SlackError::TokenWrongType.into(),
            BraveError::ApiKeyNotSet.into(),
            BraveError::Unauthorized.into(),
        ],
    );
}

#[test]
fn invalid_inputs_are_data_errors_with_exit_65() {
    check_errors(
        ErrorCode::DataError,
        65,
        false,
        &[
            GitHubError::InvalidRepo("bad".into()).into(),
            GitHubError::InvalidRef("bad".into()).into(),
            GitHubError::InvalidPath("bad".into()).into(),
            GitHubError::InvalidLineRange("bad".into()).into(),
            GitHubError::InvalidPattern("bad".into()).into(),
            GitHubError::NonUtf8("bad".into()).into(),
            GitHubError::PathIsDirectory("src/".into()).into(),
            FetchError::InvalidScheme.into(),
            FetchError::InternalHost.into(),
            FetchError::UnsupportedContentType("image/png".into()).into(),
            FetchError::RedirectMissingLocation.into(),
            FetchError::TooLarge.into(),
            FetchError::TooManyRedirects(10).into(),
            FetchError::NotAnImage(DeclaredType::Media("text/html".into())).into(),
            FetchError::ImageSignatureMismatch("image/png").into(),
            FetchError::ImageWithJs.into(),
        ],
    );
}

#[test]
fn not_found_io_and_schema_errors_keep_distinct_exit_codes() {
    check_errors(
        ErrorCode::NotFound,
        66,
        false,
        &[GitHubError::NotFound("/test".into()).into()],
    );
    check_errors(
        ErrorCode::IoError,
        74,
        false,
        &[FetchError::BrowserFailed("CDP error".into()).into()],
    );
    let parse = serde_json::from_str::<serde_json::Value>("not json").unwrap_err();
    check_errors(
        ErrorCode::Internal,
        70,
        false,
        &[
            GitHubError::Decode("schema".into()).into(),
            GitHubError::ResponseTooLarge.into(),
            SlackError::Decode("schema".into()).into(),
            BraveError::ParseJson(parse).into(),
            BraveError::ResponseTooLarge.into(),
        ],
    );
}

#[test]
fn temp_failures_and_timeouts_keep_distinct_exit_codes() {
    check_errors(
        ErrorCode::TempFailure,
        75,
        true,
        &[
            FetchError::DnsResolution("failed".into()).into(),
            GitHubError::RateLimited { retry_after: None }.into(),
            BraveError::Server(503).into(),
            BraveError::RateLimited { retry_after: None }.into(),
            SlackError::RateLimited { retry_after: None }.into(),
        ],
    );
    check_errors(
        ErrorCode::Timeout,
        124,
        true,
        &[
            FetchError::Timeout("timed out".into()).into(),
            SlackError::Timeout("timed out".into()).into(),
        ],
    );
}

#[tokio::test]
async fn service_connection_failures_redact_the_url_and_retain_the_retry_hint() {
    use crate::parallel::ParallelError;
    use crate::test_support::connection_refused_error;

    async fn check<E: From<reqwest::Error> + Classify>(service: &str) {
        let Some(error) = connection_refused_error(service).await else {
            return;
        };
        assert!(
            error.is_connect() && error.to_string().contains("should-refuse"),
            "{error}"
        );
        let converted = E::from(error);
        assert!(
            !converted.to_string().contains("should-refuse"),
            "{service}: {converted}"
        );
        assert_eq!(
            converted.classify().kind,
            ErrorCode::TempFailure,
            "{service}"
        );
        let error = ScoutError::from(converted);
        assert!(
            error
                .next_step()
                .is_some_and(|hint| hint.contains("network")),
            "{service}: {error}"
        );
        check_errors(ErrorCode::TempFailure, 75, true, &[error]);
    }
    check::<BraveError>("brave").await;
    check::<GitHubError>("github").await;
    check::<ParallelError>("parallel").await;
    check::<SlackError>("slack").await;
}

#[tokio::test]
async fn refused_connection_is_a_retryable_fetch_error() {
    use crate::test_support::connection_refused_error;

    let Some(reqwest_err) = connection_refused_error("fetch_error_http_connection_refused").await
    else {
        return;
    };

    assert!(
        reqwest_err.is_connect(),
        "expected transient network error, got: {reqwest_err}"
    );

    check_errors(
        ErrorCode::TempFailure,
        75,
        true,
        &[FetchError::Http(reqwest_err).into()],
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "the invalid fixture body creates the reqwest decode error"
)]
#[tokio::test]
async fn unclassifiable_reqwest_error_is_unknown_across_backends() {
    use crate::test_support::mock_server_or_skip;
    use wiremock::matchers::method;
    use wiremock::{Mock, ResponseTemplate};

    let server = mock_server_or_skip!("errors::unclassifiable");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;
    let client = test_client();
    let fresh_malformed_json_error = || async {
        let err = client
            .get(server.uri())
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap_err();
        assert!(err.is_decode() && !err.is_timeout() && !err.is_connect());
        err
    };
    check_errors(
        ErrorCode::Unknown,
        104,
        false,
        &[
            FetchError::Http(fresh_malformed_json_error().await).into(),
            GitHubError::Network(fresh_malformed_json_error().await).into(),
            BraveError::Network(fresh_malformed_json_error().await).into(),
            SlackError::Network(fresh_malformed_json_error().await).into(),
        ],
    );
}

#[tokio::test(start_paused = true)]
async fn slack_internal_error_persisting_past_retries_exits_75_with_a_retry_hint() {
    use crate::retry::DEFAULT_MAX_RETRIES;
    use crate::slack::{SlackClient, parse_slack_url};
    use crate::test_support::mock_server_or_skip;

    let server = mock_server_or_skip!("errors::slack_persistent_internal_error");
    expect_get(
        &server,
        "/conversations.history",
        u64::from(DEFAULT_MAX_RETRIES) + 1,
        json_ok(serde_json::json!({"ok": false, "error": "internal_error"})),
    )
    .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri(), Clock::System);
    let url = parse_slack_url("https://acme.slack.com/archives/C1/p1000000001")
        .expect("valid slack permalink parses");
    let result = client.fetch_message(&url).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("internal_error persisting past every retry attempt must still fail"),
    };
    assert_matches!(
        err,
        SlackError::Api { ref error } if error == "internal_error",
        "expected the persistent internal_error to propagate, got: {err:?}"
    );
    let error = ScoutError::from(err);
    assert!(error.next_step().unwrap().contains("Retry"), "{error}");
    check_errors(ErrorCode::TempFailure, 75, true, &[error]);
}
