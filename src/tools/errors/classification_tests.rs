use super::*;

/// [T-BRC001] [T-NS001] ApiKeyNotSet sets next_step pointing to the BRAVE_SEARCH_API_KEY
/// env var and to the macOS Keychain item of the same service name
#[test]
fn brave_api_key_not_set_has_next_step() {
    let err = ScoutError::from(BraveError::ApiKeyNotSet);
    let next_step = err.next_step().expect("ApiKeyNotSet carries a next_step");
    assert!(
        next_step.contains("BRAVE_SEARCH_API_KEY environment variable"),
        "{next_step}"
    );
    assert!(
        next_step.contains("security add-generic-password -s BRAVE_SEARCH_API_KEY"),
        "{next_step}"
    );
}

/// [T-GHC001] [T-NS002] GitHubError::Forbidden separates GITHUB_TOKEN hint into next_step (not message)
#[test]
fn github_forbidden_separates_hint_into_next_step() {
    let err = ScoutError::from(github::GitHubError::Forbidden("denied".into()));
    assert_eq!(
        err.next_step(),
        Some("Check that your GITHUB_TOKEN has the required scopes")
    );
}

/// [T-FEC003] [T-NS004]
#[test]
fn fetch_404_has_next_step() {
    let err = ScoutError::from(FetchError::Status(404));
    assert!(
        err.next_step()
            .is_some_and(|h| h.contains("Check that the URL is correct"))
    );
}

/// [T-BRC002] [T-NS005]
#[test]
fn brave_unauthorized_separates_dashboard_hint() {
    let err = ScoutError::from(BraveError::Unauthorized);
    assert!(
        err.next_step()
            .is_some_and(|h| h.contains("api-dashboard.search.brave.com"))
    );
}

/// [T-NS006]
#[test]
fn github_rate_limited_with_retry_after_embeds_duration() {
    let err = ScoutError::from(github::GitHubError::RateLimited {
        retry_after: Some(42),
    });
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert!(
        err.next_step().is_some_and(|h| h.contains("42 seconds")),
        "next_step should mention retry_after seconds, got: {:?}",
        err.next_step()
    );
}

/// [T-NS007] GitHubError::RateLimited without retry_after still suggests setting GITHUB_TOKEN
#[test]
fn github_rate_limited_without_retry_after_suggests_token() {
    let err = ScoutError::from(github::GitHubError::RateLimited { retry_after: None });
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert!(err.next_step().is_some_and(|h| h.contains("GITHUB_TOKEN")));
}

/// [T-NS008]
#[test]
fn display_includes_next_step() {
    let err = ScoutError::from(BraveError::ApiKeyNotSet);
    let next_step = err
        .next_step()
        .expect("fixture premise: a missing key carries a next step");
    let display = err.to_string();
    assert!(display.contains(err.message()), "{display}");
    assert!(display.contains(next_step), "{display}");
}

/// [T-NS009]
#[test]
fn display_omits_next_step_when_absent() {
    let err = ScoutError::io_error("io failure");
    let display = err.to_string();
    assert_eq!(display, "io failure");
}

/// [T-ER034] [T-BRC003] HTTP status through each adapter, including 4xx exceptions and range endpoints.
/// [T-ER023] [T-ER024] [T-ER026] Pin the caller's exit and retry contracts through From.
#[test]
fn http_status_table_is_answered_identically_across_backends() {
    for (statuses, kind, exit, retryable) in [
        (
            &[500, 502, 503, 599, 408, 429][..],
            ErrorCode::TempFailure,
            75,
            true,
        ),
        (&[404][..], ErrorCode::NotFound, 66, false),
        (&[401, 403][..], ErrorCode::UsageError, 64, false),
        (&[400, 410, 422, 499][..], ErrorCode::DataError, 65, false),
        (&[301, 304][..], ErrorCode::Unknown, 104, false),
    ] {
        for &status in statuses {
            for (backend, err) in [
                (
                    "GitHub",
                    ScoutError::from(github::GitHubError::Api {
                        code: status,
                        message: "fixture".into(),
                    }),
                ),
                (
                    "Brave",
                    ScoutError::from(BraveError::Api {
                        code: status,
                        message: "fixture".into(),
                    }),
                ),
                ("fetch", ScoutError::from(FetchError::Status(status))),
            ] {
                assert_eq!(
                    (err.error_kind(), err.exit_code(), err.retryable()),
                    (kind, exit, retryable),
                    "{backend} HTTP {status}"
                );
                assert_eq!(
                    err.to_string().contains("retry may succeed"),
                    retryable,
                    "{backend} HTTP {status}"
                );
            }
        }
    }
}

/// [T-ER030] [T-GHC002] GitHub 401 adds an authentication hint to the HTTP status contract.
#[test]
fn github_401_classifies_as_usage_error_with_auth_hint() {
    let err = ScoutError::from(github::GitHubError::Api {
        code: 401,
        message: "Bad credentials".into(),
    });
    assert_eq!(
        err.next_step(),
        Some("Set GITHUB_TOKEN or run `gh auth login` to authenticate")
    );
}

/// [T-NS003] [T-GHC004] GitHub's not-found hint reaches the JSON field intact.
/// [T-EN001] [T-EN002] [T-EN003] [T-EN004] [T-EN016]
/// Render actual errors with and without optional fields, including escaped message bytes.
#[test]
fn render_json_error_preserves_fields_and_escapes_message() {
    let usage = ScoutError::from_classification(
        Classification::new(ErrorCode::UsageError).with_hint("Pass <QUERY>"),
        "did you mean",
    )
    .with_candidates(vec!["query".into(), "queries".into()]);
    let line = crate::render_json_error(&usage);
    for field in [
        r#""code":"USAGE_ERROR""#,
        r#""next_step":"Pass <QUERY>""#,
        r#""candidates":["query","queries"]"#,
    ] {
        assert!(line.contains(field), "{line}");
    }
    for message in ["Missing query", "invalid"] {
        let line = crate::render_json_error(&ScoutError::user_error(message));
        assert!(line.starts_with(r#"{"error":"#), "{line}");
        assert!(line.contains(r#""code":"USAGE_ERROR""#), "{line}");
        assert!(
            !line.contains("next_step") && !line.contains("candidates"),
            "{line}"
        );
    }

    let missing = ScoutError::from(github::GitHubError::NotFound("/test".into()))
        .with_candidates(vec!["query".into(), "queries".into()]);
    let message = "failed to serialize\nfetch \"result\"\r\npath: C:\\tmp";
    for (err, expected) in [
        (
            missing,
            serde_json::json!({"error": {
                "code": "NOT_FOUND", "message": "Not found: /test", "retryable": false,
                "next_step": "Check that the repository or path exists, and that you have access",
                "candidates": ["query", "queries"]
            }}),
        ),
        (
            ScoutError::internal_bug(message),
            serde_json::json!({"error": {
                "code": "INTERNAL", "message": message, "retryable": false
            }}),
        ),
    ] {
        let line = crate::render_json_error(&err);
        assert!(line.starts_with(r#"{"error":"#), "{line}");
        assert!(!line.contains(['\r', '\n']), "{line}");
        if err.error_kind() == ErrorCode::Internal {
            assert!(
                line.contains(r#"serialize\nfetch \"result\"\r\npath: C:\\tmp"#),
                "{line}"
            );
        }
        let actual: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(actual, expected);
    }
}
