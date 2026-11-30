use std::time::Duration;

use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use crate::test_support::{connection_refused_error, try_spawn_mock_server};

use super::*;
use crate::test_support::test_client_builder;
use crate::tools::ScoutError;

/// [T-SLC001]
#[test]
fn token_not_set_is_usage_error_with_token_hint() {
    let c = SlackError::TokenNotSet.classify();
    assert_eq!(c.kind, ErrorCode::UsageError);
    assert!(
        c.next_step
            .as_deref()
            .is_some_and(|h| h.contains("SLACK_TOKEN")
                && h.contains("security add-generic-password -s SLACK_TOKEN")),
        "expected SLACK_TOKEN env and Keychain hint, got: {:?}",
        c.next_step
    );
}

/// [T-SLC011] Same caller-facing treatment as `TokenNotSet`: both are a
/// misconfigured credential the user must fix before retrying.
#[test]
fn token_wrong_type_is_usage_error_with_token_hint() {
    let c = SlackError::TokenWrongType.classify();
    assert_eq!(c.kind, ErrorCode::UsageError);
    assert!(
        c.next_step
            .as_deref()
            .is_some_and(|h| h.contains("SLACK_TOKEN")),
        "expected SLACK_TOKEN hint, got: {:?}",
        c.next_step
    );
}

/// [T-SLC003] [T-SLC010] [T-ER021] [T-ER031] Native and scout-generated not-found messages.
/// [T-SLC004] [T-SLAPI001] [T-SLAPI002] [T-SLAPI003] [T-ER020] Timing and paging hints.
/// [T-SLC012] [T-SLC013] [T-SLC014] [T-SLC015] [T-ER022] Slack's API error vocabulary.
#[test]
fn slack_api_errors_preserve_exit_code_and_hint() {
    let cases: &[(&[&str], ErrorCode, u8, Option<&str>)] = &[
        (
            &[
                "channel_not_found",
                "message_not_found",
                "thread_not_found",
                "message not found",
                "message 1700000000.123456 not found in thread",
            ],
            ErrorCode::NotFound,
            66,
            None,
        ),
        (
            &[
                "internal_error",
                "service_unavailable",
                "fatal_error",
                "team_added_to_org",
            ],
            ErrorCode::TempFailure,
            75,
            Some("Retry after a short delay"),
        ),
        (
            &["org_login_required"],
            ErrorCode::TempFailure,
            75,
            Some("Retry after the workspace's Enterprise migration completes"),
        ),
        (
            &["invalid_cursor"],
            ErrorCode::TempFailure,
            75,
            Some("Re-run to restart thread paging from the first page"),
        ),
        (
            &[
                "access_denied",
                "accesslimited",
                "account_inactive",
                "ekm_access_denied",
                "enterprise_is_restricted",
                "invalid_auth",
                "missing_scope",
                "no_permission",
                "not_allowed_token_type",
                "not_authed",
                "team_access_not_granted",
                "token_expired",
                "token_revoked",
                "two_factor_setup_required",
            ],
            ErrorCode::UsageError,
            64,
            None,
        ),
        (&["invalid_arguments"], ErrorCode::DataError, 65, None),
        (
            &[
                "invalid_arg_name",
                "deprecated_endpoint",
                "method_deprecated",
            ],
            ErrorCode::Internal,
            70,
            None,
        ),
        (
            &["some_future_slack_error_code"],
            ErrorCode::Unknown,
            104,
            None,
        ),
    ];
    for &(names, kind, exit, hint) in cases {
        for &name in names {
            let err = ScoutError::from(SlackError::Api { error: name.into() });
            assert_eq!(
                (err.error_kind(), err.exit_code(), err.next_step()),
                (kind, exit, hint),
                "{name}"
            );
        }
    }
}

/// [T-SLNET001] A reqwest error originating in a connect or read timeout
/// classifies as Timeout(124).
///
/// `classify` delegates `Network` to `Classification::from_reqwest`, which
/// checks `is_timeout()` before the transient check.
#[tokio::test]
async fn reqwest_timeout_error_classifies_as_timeout() {
    let Some(server) = try_spawn_mock_server("slack::classify::timeout").await else {
        return; // loopback bind unavailable — skip
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;

    let client = test_client_builder()
        .timeout(Duration::from_millis(50))
        .build()
        .expect("client build");
    let err = client
        .get(server.uri())
        .send()
        .await
        .expect_err("request must time out");
    assert!(err.is_timeout(), "fixture must be a timeout: {err}");

    let c = SlackError::Network(err).classify();
    assert_eq!(c.kind, ErrorCode::Timeout);
}

/// [T-ER035] [T-SLNET002] A reqwest error originating in a refused connection classifies as
/// TempFailure(75) with the network hint.
///
/// Companion to T-ER009, which drives the same failure through `FetchError`.
#[tokio::test]
async fn reqwest_connection_refused_classifies_as_temp_failure_with_network_hint() {
    let Some(err) = connection_refused_error("reqwest_connection_refused_classifies").await else {
        return;
    };
    let e = ScoutError::from(SlackError::from(err));
    assert_eq!(
        (e.error_kind(), e.exit_code(), e.retryable()),
        (ErrorCode::TempFailure, 75, true)
    );
    assert!(e.next_step().is_some_and(|h| h.contains("network")), "{e}");
    assert!(e.to_string().contains("retry may succeed"), "{e}");
}

/// [T-SLC016] every non-2xx status is transient, including ones the shared
/// table would read as terminal
///
/// This is the one arm that departs from ADR-0003's HTTP-status table, and the
/// variant's doc says why: Slack reports its own failures as `ok: false` inside
/// a 200, so a non-2xx came from something between scout and Slack. Reading 404
/// through the shared table would report a gateway's error as a missing message,
/// and 401/403 as the caller's credentials rather than the proxy's.
///
/// The declaration existed; nothing held it. "Route Server through
/// `from_http_status` like the other backends" is a plausible tidy-up that this
/// now stops.
#[test]
fn server_status_is_always_transient_never_the_shared_table() {
    for status in [400, 401, 403, 404, 408, 500, 502, 503] {
        let c = SlackError::Server(status).classify();
        assert_eq!(
            c.kind,
            ErrorCode::TempFailure,
            "HTTP {status} came from an intermediary, not from Slack, so it must not \
             take its meaning from the shared status table"
        );
    }
}
