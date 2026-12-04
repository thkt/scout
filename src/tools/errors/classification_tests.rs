use super::*;

#[test]
fn service_errors_render_actionable_hints() {
    use crate::github::GitHubError;
    for (error, hint) in [
        (
            ScoutError::from(BraveError::ApiKeyNotSet),
            "Set the BRAVE_SEARCH_API_KEY environment variable, or on macOS add it to the Keychain: security add-generic-password -s BRAVE_SEARCH_API_KEY -a \"$USER\" -U -w",
        ),
        (
            BraveError::Unauthorized.into(),
            "Verify BRAVE_SEARCH_API_KEY (env var, or the macOS Keychain item of that service name) at https://api-dashboard.search.brave.com/",
        ),
        (
            FetchError::Status(404).into(),
            "Check that the URL is correct and the resource exists",
        ),
        (
            GitHubError::Forbidden("denied".into()).into(),
            "Check that your GITHUB_TOKEN has the required scopes",
        ),
        (
            GitHubError::Api {
                code: 401,
                message: "Bad credentials".into(),
            }
            .into(),
            "Set GITHUB_TOKEN or run `gh auth login` to authenticate",
        ),
    ] {
        assert_eq!(error.next_step(), Some(hint));
        assert_eq!(error.to_string(), format!("{} — {hint}", error.message()));
    }
    assert_eq!(ScoutError::io_error("io failure").to_string(), "io failure");
}

#[test]
fn rate_limits_preserve_the_delay_and_the_service_specific_hint() {
    use crate::parallel::ParallelError;
    for delay in [None, Some(0), Some(42), Some(u64::MAX)] {
        let github = github::GitHubError::RateLimited { retry_after: delay };
        let class = github.classify();
        assert_eq!(class.retry_after, delay);
        let error = ScoutError::from(github);
        error.assert_kind(ErrorCode::TempFailure);
        let hint = match delay {
            Some(seconds) => Cow::Owned(format!(
                "Retry after {seconds} seconds, or set GITHUB_TOKEN to increase rate limit"
            )),
            None => Cow::Borrowed("Set GITHUB_TOKEN to increase rate limit"),
        };
        assert_eq!(error.next_step(), Some(hint.as_ref()));
        assert_eq!(
            matches!(error.next_step, Some(Cow::Owned(_))),
            delay.is_some()
        );
        for class in [
            BraveError::RateLimited { retry_after: delay }.classify(),
            ParallelError::RateLimited { retry_after: delay }.classify(),
            SlackError::RateLimited { retry_after: delay }.classify(),
        ] {
            assert_eq!(class.kind, ErrorCode::TempFailure);
            assert_eq!(class.retry_after, delay);
            assert_eq!(
                class.next_step.as_deref(),
                Some("Retry after a short delay")
            );
        }
    }
}

#[test]
fn http_status_table_is_answered_identically_across_backends() {
    use crate::parallel::ParallelError;

    let statuses = (u16::MIN..=u16::MAX).map(|status| (status, "fixture"));
    for (status, message) in
        statuses.chain([(502, "bad gateway"), (400, "bad"), (304, "not modified")])
    {
        let kind = match status {
            401 | 403 => ErrorCode::UsageError,
            404 => ErrorCode::NotFound,
            408 | 429 | 500..=599 => ErrorCode::TempFailure,
            400..=499 => ErrorCode::DataError,
            _ => ErrorCode::Unknown,
        };
        assert_eq!(
            Classification::from_http_status(status).kind,
            kind,
            "{status}"
        );
        let brave = BraveError::Api {
            code: status,
            message: message.into(),
        };
        assert_eq!(brave.classify().kind, kind);
        let github = github::GitHubError::Api {
            code: status,
            message: "fixture".into(),
        };
        for error in [
            ScoutError::from(github),
            brave.into(),
            BraveError::Server(status).into(),
            ParallelError::Http(status).into(),
            FetchError::Status(status).into(),
        ] {
            error.assert_kind(kind);
        }
        if !(200..300).contains(&status) {
            assert_eq!(
                SlackError::Server(status).classify().kind,
                ErrorCode::TempFailure,
                "{status}"
            );
        }
    }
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
