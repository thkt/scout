use super::*;

/// is_degradable is true exactly for TempFailure/Timeout infra faults.
#[test]
fn temp_failure_variants_are_degradable() {
    let cases: Vec<BraveError> = vec![
        BraveError::Server(503),
        BraveError::RateLimited { retry_after: None },
        BraveError::Api {
            code: 502,
            message: "bad gateway".into(),
        },
    ];
    for case in &cases {
        assert!(case.is_degradable(), "{case:?}");
    }
}

/// is_degradable is false for config, data, internal, and Unknown
/// variants. The `Api { code: 304 }` case, which classifies as Unknown per the
/// shared status table (`http_status_table_is_answered_identically_across_backends`),
/// propagates rather than degrading.
#[test]
fn non_temp_failure_variants_are_not_degradable() {
    let cases: Vec<BraveError> = vec![
        BraveError::ApiKeyNotSet,
        BraveError::Unauthorized,
        BraveError::ResponseTooLarge,
        BraveError::Api {
            code: 400,
            message: "bad".into(),
        },
        BraveError::Api {
            code: 304,
            message: "not modified".into(),
        },
    ];
    for case in &cases {
        assert!(!case.is_degradable(), "{case:?}");
    }
}

/// A `reqwest::Error` converts through `From` (which strips the
/// request URL) and a connect-refused error classifies as TempFailure.
#[tokio::test]
async fn reqwest_error_conversion_classifies_as_temp_failure() {
    use crate::test_support::connection_refused_error;

    let Some(err) = connection_refused_error("brave_reqwest_error_conversion").await else {
        return;
    };
    let c = BraveError::from(err).classify();
    assert_eq!(c.kind, ErrorCode::TempFailure);
}
