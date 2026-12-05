use crate::test_support::{expect_get, test_client};

use super::*;
use crate::fetch::RejectedImageType;
use crate::github::GitHubError;
use crate::parallel::ParallelError;

#[test]
fn service_failures_keep_their_exit_codes_and_json_diagnostics() {
    use ErrorCode::{DataError, Internal, IoError, NotFound, TempFailure, Timeout, UsageError};

    fn check<E: Classify>(cases: impl IntoIterator<Item = (E, ErrorCode)>) {
        for (source, kind) in cases {
            let message = source.to_string();
            let error = ScoutError::from(source);
            error.assert_diagnostic(kind, &message, error.next_step(), &[]);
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
        (GitHubError::NotFound("retry may succeed".into()), NotFound),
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
            FetchError::NotAnImage(RejectedImageType::Media("text/html".into())),
            DataError,
        ),
        (FetchError::ImageSignatureMismatch("image/png"), DataError),
        (FetchError::ImageWithJs, DataError),
        (FetchError::BrowserFailed("CDP error".into()), IoError),
        (FetchError::DnsResolution("failed".into()), TempFailure),
        (FetchError::Timeout("timed out".into()), Timeout),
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
        let error = crate::loopback_or_return!(connection_refused_error(service).await);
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
            4,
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
        ] {
            error.assert_kind(ErrorCode::Unknown);
        }
        server.verify().await;
    }
}
