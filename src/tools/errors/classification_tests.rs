use super::*;
use crate::github::GitHubError;

#[test]
fn fetch_timeout_advises_longer_backoff_than_a_temporary_failure() {
    let timeout = ScoutError::from(FetchError::Timeout("timed out".into()));
    assert_eq!(timeout.next_step(), Some("Retry after a longer delay"));
    let unavailable = ScoutError::from(FetchError::Status(503, "https://example.com".into(), None));
    assert_eq!(unavailable.next_step(), Some("Retry after a short delay"));
}

#[test]
fn service_errors_render_actionable_hints() {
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
            FetchError::Status(403, "https://example.com/".into(), None).into(),
            "Access denied. Check the site's access policy or search the title for a public copy from the publisher or another signatory",
        ),
        (
            FetchError::Status(404, "https://example.com/".into(), None).into(),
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
        let github = GitHubError::RateLimited { retry_after: delay };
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
        let github = GitHubError::Api {
            code: status,
            message: "fixture".into(),
        };
        for error in [
            ScoutError::from(github),
            brave.into(),
            BraveError::Server(status).into(),
            ParallelError::Http(status).into(),
            FetchError::Status(status, "https://example.com/".into(), None).into(),
        ] {
            error.assert_kind(kind);
        }
    }
}

#[track_caller]
fn assert_json_diagnostic(
    error: &ScoutError,
    code: ErrorCode,
    escaped_message: &str,
    optional_fields: &str,
) {
    let (_, tag, retryable) = code.expected_wire();
    let line = error.diagnostic_line(true);
    assert_eq!(
        line,
        format!(
            r#"{{"error":{{"code":"{tag}","message":"{escaped_message}"{optional_fields},"retryable":{retryable}}}}}"#
        )
    );
    let decoded: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(decoded["error"]["message"], error.message());
}

#[test]
fn diagnostics_preserve_plain_text_and_json_field_order_for_each_error_code() {
    use clap::ValueEnum;
    for (hint, step) in [
        (None, ""),
        (Some(""), r#","next_step":"""#),
        (Some("help"), r#","next_step":"help""#),
    ] {
        for (paths, field) in [
            (&[][..], ""),
            (&[""], r#","candidates":[""]"#),
            (&["猫"], r#","candidates":["猫"]"#),
        ] {
            for &code in ErrorCode::value_variants() {
                let class = hint.map_or_else(|| code.into(), |hint| code.with_hint(hint));
                let candidates = paths.iter().map(|&path| String::from(path)).collect();
                let err = ScoutError::new(class, "oops").with_candidates(candidates);
                assert_json_diagnostic(&err, code, "oops", &format!("{step}{field}"));
                err.assert_kind(code);
            }
        }
    }
}

#[test]
fn json_error_keeps_optional_fields_and_escapes_message_bytes() {
    use ErrorCode::{Internal, NotFound, UsageError};
    let usage = ScoutError::new(UsageError.with_hint("Pass <QUERY>"), "did you mean");
    let missing = ScoutError::from(GitHubError::NotFound("/test".into()));
    for (err, code, msg, hint) in [
        (usage, UsageError, "did you mean", "Pass <QUERY>"),
        (
            missing,
            NotFound,
            "Not found: /test",
            "Check that the repository or path exists, and that you have access",
        ),
    ] {
        let err = err.with_candidates(vec!["query".into(), "queries".into()]);
        let fields = format!(r#","next_step":"{hint}","candidates":["query","queries"]"#);
        assert_json_diagnostic(&err, code, msg, &fields);
    }
    for message in ["Missing query", "invalid"] {
        assert_json_diagnostic(&ScoutError::user_error(message), UsageError, message, "");
    }
    let err = ScoutError::internal_bug("failed to serialize\nfetch \"result\"\r\npath: C:\\tmp");
    assert_json_diagnostic(
        &err,
        Internal,
        r#"failed to serialize\nfetch \"result\"\r\npath: C:\\tmp"#,
        "",
    );
}
