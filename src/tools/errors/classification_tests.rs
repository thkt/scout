use super::*;

#[test]
fn missing_brave_key_points_to_the_env_var_and_keychain_item() {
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

#[test]
fn github_forbidden_puts_the_token_scope_hint_in_next_step() {
    let err = ScoutError::from(github::GitHubError::Forbidden("denied".into()));
    assert_eq!(
        err.next_step(),
        Some("Check that your GITHUB_TOKEN has the required scopes")
    );
}

#[test]
fn fetch_404_has_next_step() {
    let err = ScoutError::from(FetchError::Status(404));
    assert!(
        err.next_step()
            .is_some_and(|h| h.contains("Check that the URL is correct"))
    );
}

#[test]
fn brave_unauthorized_separates_dashboard_hint() {
    let err = ScoutError::from(BraveError::Unauthorized);
    assert!(
        err.next_step()
            .is_some_and(|h| h.contains("api-dashboard.search.brave.com"))
    );
}

#[test]
fn github_rate_limited_with_retry_after_embeds_duration() {
    let err = ScoutError::from(github::GitHubError::RateLimited {
        retry_after: Some(42),
    });
    assert!(matches!(err.next_step, Some(Cow::Owned(_))));
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert!(
        err.next_step().is_some_and(|h| h.contains("42 seconds")),
        "next_step should mention retry_after seconds, got: {:?}",
        err.next_step()
    );
}

#[test]
fn github_rate_limited_without_retry_after_suggests_token() {
    let err = ScoutError::from(github::GitHubError::RateLimited { retry_after: None });
    assert_eq!(err.error_kind(), ErrorCode::TempFailure);
    assert!(matches!(
        err.next_step,
        Some(Cow::Borrowed("Set GITHUB_TOKEN to increase rate limit"))
    ));
}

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

#[test]
fn display_omits_next_step_when_absent() {
    let err = ScoutError::io_error("io failure");
    let display = err.to_string();
    assert_eq!(display, "io failure");
}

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

#[test]
fn github_401_carries_an_authentication_hint() {
    let err = ScoutError::from(github::GitHubError::Api {
        code: 401,
        message: "Bad credentials".into(),
    });
    assert_eq!(
        err.next_step(),
        Some("Set GITHUB_TOKEN or run `gh auth login` to authenticate")
    );
}

#[test]
fn json_diagnostics_preserve_wire_field_order_for_each_optional_field() {
    for hint in [None, Some("help")] {
        for candidates in [vec![], vec!["猫".to_owned()]] {
            for code in [ErrorCode::UsageError, ErrorCode::Timeout] {
                let mut class = Classification::from(code);
                if let Some(hint) = hint {
                    class = class.with_hint(hint);
                }
                let error = ScoutError::new(class, "oops").with_candidates(candidates.clone());
                let step = hint.map_or("", |_| r#","next_step":"help""#);
                let paths = if candidates.is_empty() {
                    ""
                } else {
                    r#","candidates":["猫"]"#
                };
                let code_json = serde_json::to_string(&code).unwrap();
                assert_eq!(
                    error.json_line(),
                    format!(
                        r#"{{"error":{{"code":{code_json},"message":"oops"{step}{paths},"retryable":{}}}}}"#,
                        code.is_retryable()
                    )
                );
            }
        }
    }
}

#[test]
fn json_error_keeps_optional_fields_and_escapes_message_bytes() {
    let usage = ScoutError::new(
        Classification::from(ErrorCode::UsageError).with_hint("Pass <QUERY>"),
        "did you mean",
    )
    .with_candidates(vec!["query".into(), "queries".into()]);
    let line = usage.json_line();
    for field in [
        r#""code":"USAGE_ERROR""#,
        r#""next_step":"Pass <QUERY>""#,
        r#""candidates":["query","queries"]"#,
    ] {
        assert!(line.contains(field), "{line}");
    }
    for message in ["Missing query", "invalid"] {
        let line = ScoutError::user_error(message).json_line();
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
        let line = err.json_line();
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
