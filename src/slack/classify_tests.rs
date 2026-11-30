use std::time::Duration;

use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use crate::test_support::{connection_refused_error, try_spawn_mock_server};

use super::*;
use crate::test_support::test_client_builder;
use crate::tools::ScoutError;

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

#[test]
fn each_slack_api_error_code_maps_to_its_exit_code_and_hint() {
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

#[tokio::test]
async fn network_timeout_classifies_as_timeout() {
    let Some(server) = try_spawn_mock_server("slack::classify::timeout").await else {
        return;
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

#[tokio::test]
async fn refused_connection_is_a_retryable_temp_failure_with_a_network_hint() {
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

#[test]
fn non_2xx_status_from_slack_is_always_a_temp_failure() {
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
