use super::*;
use crate::test_support::connection_refused_error;

/// A transport failure delegates to the shared reqwest classifier.
/// Complements `reqwest_timeout_error_classifies_as_timeout`,
/// `reqwest_connection_refused_classifies_as_temp_failure_with_network_hint`,
/// `unclassifiable_reqwest_error_is_unknown_across_backends`, and the fetch/Brave
/// classification suites.
#[tokio::test]
async fn network_delegates_to_shared_reqwest_classification() {
    let Some(err) = connection_refused_error("github::classify").await else {
        return; // loopback bind unavailable — skip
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

/// The reqwest conversion strips the request URL so Display
/// cannot expose query-string credentials.
#[tokio::test]
async fn reqwest_conversion_drops_the_url() {
    let Some(err) = connection_refused_error("github::url_strip").await else {
        return; // loopback bind unavailable — skip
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
