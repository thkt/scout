use crate::test_support::{expect_get, json_ok, test_client};
use std::assert_matches;

use super::*;
use crate::clock::Clock;
use crate::fetch::DeclaredType;
use crate::github::GitHubError;
use crate::parallel::ParallelError;

#[test]
fn service_failures_keep_their_exit_codes_and_json_diagnostics() {
    use ErrorCode::{DataError, Internal, IoError, NotFound, TempFailure, Timeout, UsageError};

    fn check<E: Classify>(cases: impl IntoIterator<Item = (E, ErrorCode)>) {
        for (source, kind) in cases {
            let message = source.to_string();
            let error = ScoutError::from(source);
            error.assert_kind(kind);
            let (_, code, retryable) = kind.expected_wire();
            let wire: serde_json::Value = serde_json::from_str(&error.json_line()).unwrap();
            assert_eq!(wire["error"]["code"], code);
            assert_eq!(wire["error"]["message"], message);
            assert_eq!(wire["error"]["retryable"], retryable);
        }
    }
    check([
        (GitHubError::Forbidden("denied".into()), UsageError),
        (GitHubError::InvalidRepo("bad".into()), DataError),
        (GitHubError::InvalidRef("bad".into()), DataError),
        (GitHubError::InvalidPath("bad".into()), DataError),
        (GitHubError::InvalidLineRange("bad".into()), DataError),
        (GitHubError::InvalidPattern("bad".into()), DataError),
        (GitHubError::NonUtf8("bad".into()), DataError),
        (GitHubError::PathIsDirectory("src/".into()), DataError),
        (GitHubError::NotFound("/test".into()), NotFound),
        (GitHubError::Decode("schema".into()), Internal),
        (GitHubError::ResponseTooLarge, Internal),
        (GitHubError::RateLimited { retry_after: None }, TempFailure),
    ]);
    check([
        (
            FetchError::BrowserNotFound("not installed".into()),
            UsageError,
        ),
        (FetchError::InvalidScheme, DataError),
        (FetchError::InternalHost, DataError),
        (
            FetchError::UnsupportedContentType("image/png".into()),
            DataError,
        ),
        (FetchError::RedirectMissingLocation, DataError),
        (FetchError::TooLarge, DataError),
        (FetchError::TooManyRedirects(10), DataError),
        (
            FetchError::NotAnImage(DeclaredType::Media("text/html".into())),
            DataError,
        ),
        (FetchError::ImageSignatureMismatch("image/png"), DataError),
        (FetchError::ImageWithJs, DataError),
        (FetchError::BrowserFailed("CDP error".into()), IoError),
        (FetchError::DnsResolution("failed".into()), TempFailure),
        (FetchError::Timeout("timed out".into()), Timeout),
    ]);
    check([
        (SlackError::TokenNotSet, UsageError),
        (SlackError::TokenWrongType, UsageError),
        (SlackError::Decode("schema".into()), Internal),
        (SlackError::RateLimited { retry_after: None }, TempFailure),
        (SlackError::Timeout("timed out".into()), Timeout),
    ]);
    let parse = serde_json::from_str::<serde_json::Value>("not json").unwrap_err();
    check([
        (BraveError::ApiKeyNotSet, UsageError),
        (BraveError::Unauthorized, UsageError),
        (BraveError::ParseJson(parse), Internal),
        (BraveError::ResponseTooLarge, Internal),
        (BraveError::Server(503), TempFailure),
        (BraveError::RateLimited { retry_after: None }, TempFailure),
    ]);
}

#[tokio::test]
async fn refused_connections_are_retryable_and_service_clients_redact_the_url() {
    use crate::test_support::connection_refused_error;

    async fn check<E: From<reqwest::Error> + Classify>(service: &str, redact: bool) {
        let Some(error) = connection_refused_error(service).await else {
            return;
        };
        assert!(
            error.is_connect() && error.to_string().contains("should-refuse"),
            "{error}"
        );
        let converted = E::from(error);
        if redact {
            assert!(
                !converted.to_string().contains("should-refuse"),
                "{service}: {converted}"
            );
        }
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
        error.assert_kind(ErrorCode::TempFailure);
    }
    check::<BraveError>("brave", true).await;
    check::<GitHubError>("github", true).await;
    check::<ParallelError>("parallel", true).await;
    check::<SlackError>("slack", true).await;
    check::<FetchError>("fetch_error_http_connection_refused", false).await;
}

#[expect(
    clippy::disallowed_methods,
    reason = "the invalid fixture body creates the reqwest decode error"
)]
#[tokio::test]
async fn unclassifiable_reqwest_error_is_unknown_across_backends() {
    use crate::test_support::mock_server_or_skip;
    use wiremock::ResponseTemplate;

    let server = mock_server_or_skip!("errors::unclassifiable");
    let client = test_client();
    for body in ["not json", "{not valid json"] {
        server.reset().await;
        expect_get(
            &server,
            "/",
            5,
            ResponseTemplate::new(200).set_body_string(body),
        )
        .await;
        let decode_error = || async {
            let response = client.get(server.uri()).send().await.unwrap();
            let err = response.json::<serde_json::Value>().await.unwrap_err();
            assert!(
                err.is_decode() && !err.is_timeout() && !err.is_connect(),
                "{err}"
            );
            assert_eq!(Classification::from_reqwest(&err).kind, ErrorCode::Unknown);
            err
        };
        for error in [
            ScoutError::from(FetchError::Http(decode_error().await)),
            GitHubError::Network(decode_error().await).into(),
            BraveError::Network(decode_error().await).into(),
            ParallelError::Network(decode_error().await).into(),
            SlackError::Network(decode_error().await).into(),
        ] {
            error.assert_kind(ErrorCode::Unknown);
        }
        server.verify().await;
    }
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
    error.assert_kind(ErrorCode::TempFailure);
}
