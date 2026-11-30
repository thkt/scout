use std::assert_matches;

use super::*;
use crate::fetch::DeclaredType;
use crate::github::GitHubError;
use crate::test_support::test_client;

fn check_errors(kind: ErrorCode, exit: u8, retryable: bool, errors: &[ScoutError]) {
    for err in errors {
        assert_eq!(
            (err.error_kind(), err.exit_code(), err.retryable()),
            (kind, exit, retryable),
            "{err}"
        );
        assert_eq!(
            err.to_string().contains("retry may succeed"),
            retryable,
            "{err}"
        );
    }
}

/// [T-ER001a] [T-FEC001] Backend-specific configuration failures.
#[test]
fn usage_errors_have_exit_code_64() {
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

/// [T-ER001b] [T-GHC003] [T-FEC007] Invalid inputs, including file and media errors.
#[test]
fn data_errors_have_exit_code_65() {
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

/// [T-ER001c] [T-ER002] [T-ER004] [T-FEC010] External IO and missing resources.
/// [T-ER025] [T-BRC005] [T-GHC008] [T-GHC010] [T-SLC009] A schema failure is internal.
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

/// [T-ER003] [T-ER027] [T-BRC004] [T-SLC006] [T-FEC008] [T-SLC008]
/// Temporary failures and timeouts both invite a retry, with different exit codes.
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

/// [T-ER009]
#[tokio::test]
async fn fetch_error_http_connection_refused_is_transient() {
    use crate::retry::is_transient_network;
    use crate::test_support::connection_refused_error;

    let Some(reqwest_err) = connection_refused_error("fetch_error_http_connection_refused").await
    else {
        return;
    };

    assert!(
        is_transient_network(&reqwest_err),
        "expected transient network error, got: {reqwest_err}"
    );

    let fetch_err = FetchError::Http(reqwest_err);
    let scout_err = ScoutError::from(fetch_err);

    assert!(
        scout_err.retryable(),
        "connection-refused FetchError::Http should produce transient ScoutError"
    );
    assert!(
        scout_err.to_string().contains("retry may succeed"),
        "transient error should contain retry hint: {}",
        scout_err
    );
}

/// [T-ER033] [T-SLNET003] A non-transport JSON decode error stays Unknown through all four backends.
#[expect(
    clippy::disallowed_methods,
    reason = "the invalid fixture body creates the reqwest decode error"
)]
#[tokio::test]
async fn unclassifiable_reqwest_error_is_unknown_across_backends() {
    use crate::retry::is_transient_network;
    use crate::test_support::try_spawn_mock_server;
    use wiremock::matchers::method;
    use wiremock::{Mock, ResponseTemplate};

    let Some(server) = try_spawn_mock_server("errors::unclassifiable").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;
    let client = test_client();
    // reqwest errors cannot be cloned; give each adapter the same response.
    let malformed = || async {
        let err = client
            .get(server.uri())
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap_err();
        assert!(!err.is_timeout() && !is_transient_network(&err));
        err
    };
    check_errors(
        ErrorCode::Unknown,
        104,
        false,
        &[
            FetchError::Http(malformed().await).into(),
            GitHubError::Network(malformed().await).into(),
            BraveError::Network(malformed().await).into(),
            SlackError::Network(malformed().await).into(),
        ],
    );
}

/// [T-ER036] An internal_error that persists after retries becomes exit code 75 with a
/// retry hint through ScoutError
///
/// The seam from a persistently-failing real HTTP call through to the
/// process exit code: a `fetch_message` whose responder always answers
/// `internal_error` must exhaust the retry loop and reach `ScoutError` as
/// exit 75 (EX_TEMPFAIL) with the retry hint. The request count proves at
/// least one retry actually ran.
#[tokio::test(start_paused = true)]
async fn slack_persistent_internal_error_reaches_exit_code_75_via_scout_error() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};

    use crate::slack::{SlackClient, parse_slack_url};
    use crate::test_support::try_spawn_mock_server;

    let Some(server) = try_spawn_mock_server("errors::slack_persistent_internal_error").await
    else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/conversations.history"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"ok": false, "error": "internal_error"})),
        )
        .mount(&server)
        .await;

    let client = SlackClient::with_base_url(test_client(), &server.uri());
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
    let requests = server
        .received_requests()
        .await
        .expect("request recording is on by default");
    let attempts = requests
        .iter()
        .filter(|r| r.url.path() == "/conversations.history")
        .count();
    assert!(
        attempts >= 2,
        "a retryable internal_error must be retried at least once, got {attempts} history request(s)"
    );

    let scout_err = ScoutError::from(err);
    assert_eq!(
        scout_err.exit_code(),
        75,
        "expected EX_TEMPFAIL (75): {scout_err}"
    );
    assert!(scout_err.retryable(), "expected retryable: {scout_err}");
    assert!(
        scout_err.next_step().is_some_and(|h| h.contains("Retry")),
        "expected a retry hint, got: {:?}",
        scout_err.next_step()
    );
    assert!(
        scout_err.to_string().contains("retry may succeed"),
        "should include retry hint in Display: {scout_err}"
    );
}
