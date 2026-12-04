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
