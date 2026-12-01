use super::*;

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
        assert!(case.classify().kind.is_retryable(), "{case:?}");
    }
}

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
        assert!(!case.classify().kind.is_retryable(), "{case:?}");
    }
}

#[tokio::test]
async fn refused_connection_is_a_temp_failure() {
    use crate::test_support::connection_refused_error;

    let Some(err) = connection_refused_error("brave_reqwest_error_conversion").await else {
        return;
    };
    let c = BraveError::from(err).classify();
    assert_eq!(c.kind, ErrorCode::TempFailure);
}
