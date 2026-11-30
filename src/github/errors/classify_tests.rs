use super::*;
use crate::test_support::connection_refused_error;

#[tokio::test]
async fn refused_connection_is_a_temp_failure_with_the_network_hint() {
    let Some(err) = connection_refused_error("github::classify").await else {
        return;
    };

    let c = GitHubError::from(err).classify();

    assert_eq!(
        c.kind,
        ErrorCode::TempFailure,
        "a refused connection is transient, per Classification::from_reqwest"
    );
    assert!(
        c.next_step
            .as_deref()
            .is_some_and(|h| h.contains("network")),
        "expected the shared network hint, got: {:?}",
        c.next_step
    );
}

#[tokio::test]
async fn converted_transport_error_does_not_reveal_the_request_url() {
    let Some(err) = connection_refused_error("github::url_strip").await else {
        return;
    };
    let with_url = err.to_string();

    let converted = GitHubError::from(err).to_string();

    assert!(
        with_url.contains("should-refuse"),
        "the fixture must start out carrying its URL, got: {with_url}"
    );
    assert!(
        !converted.contains("should-refuse"),
        "the converted error must not carry the URL, got: {converted}"
    );
}
