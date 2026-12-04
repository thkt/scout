use std::time::Duration;

use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use crate::test_support::{mock_server_or_skip, test_client_builder};

use super::*;
use crate::tools::ScoutError;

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
    let server = mock_server_or_skip!("slack::classify::timeout");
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
