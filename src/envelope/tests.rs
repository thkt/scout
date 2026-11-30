use super::*;

/// [T-EN005] [T-EN007] [T-EN009] [T-EN015] [T-RJS001] Both success constructors emit one JSON line with the required fields.
#[test]
fn complete_output_serializes_with_empty_notes() {
    let data = serde_json::json!({"markdown":"a\nb"});
    for output in [
        CommandOutput::ok("md".into(), data.clone()),
        CommandOutput::with_degradation("md".into(), data.clone(), Degradation::default()),
    ] {
        assert_eq!(output.clone().into_markdown(), "md");
        assert_eq!(
            to_json_line(&output.into_envelope()),
            r#"{"data":{"markdown":"a\nb"},"degraded":false,"notes":[]}"#
        );
    }
}

/// [T-EN006] [T-EN008] [T-EN012] [T-EN013] Partial success serializes each note and reason in insertion order.
#[test]
fn partial_output_preserves_ordered_notes_and_reasons() {
    let mut degradation = Degradation::default();
    degradation.push("first".into(), DegradedReason::IssuesFetchFailed);
    degradation.push("second".into(), DegradedReason::PullsFetchFailed);
    let output = CommandOutput::with_degradation("md".into(), serde_json::Value::Null, degradation);
    assert_eq!(
        to_json_line(&output.into_envelope()),
        r#"{"data":null,"degraded":true,"notes":["first","second"],"degraded_reasons":["ISSUES_FETCH_FAILED","PULLS_FETCH_FAILED"]}"#
    );
}

/// [T-EN011] DegradedReason serializes per ADR-0003 SCREAMING_SNAKE_CASE
#[test]
fn degraded_reason_serializes_screaming_snake_case() {
    let pairs = [
        (
            DegradedReason::IssuesFetchFailed,
            r#""ISSUES_FETCH_FAILED""#,
        ),
        (DegradedReason::PullsFetchFailed, r#""PULLS_FETCH_FAILED""#),
        (
            DegradedReason::ReleasesFetchFailed,
            r#""RELEASES_FETCH_FAILED""#,
        ),
        (
            DegradedReason::ReadmeFetchFailed,
            r#""README_FETCH_FAILED""#,
        ),
        (
            DegradedReason::ReadmeBlobFetchFailed,
            r#""README_BLOB_FETCH_FAILED""#,
        ),
        (
            DegradedReason::ReadmeDecodeFailed,
            r#""README_DECODE_FAILED""#,
        ),
        (DegradedReason::UrlFetchFailed, r#""URL_FETCH_FAILED""#),
        (
            DegradedReason::ReadabilityFallback,
            r#""READABILITY_FALLBACK""#,
        ),
        (
            DegradedReason::BraveSearchFailed,
            r#""BRAVE_SEARCH_FAILED""#,
        ),
        (
            DegradedReason::SlackThreadTruncated,
            r#""SLACK_THREAD_TRUNCATED""#,
        ),
        (DegradedReason::SlackUsersCapped, r#""SLACK_USERS_CAPPED""#),
        (
            DegradedReason::SlackOutputTruncated,
            r#""SLACK_OUTPUT_TRUNCATED""#,
        ),
        (
            DegradedReason::SlackLookupFailed,
            r#""SLACK_LOOKUP_FAILED""#,
        ),
        (DegradedReason::DecodeUncertain, r#""DECODE_UNCERTAIN""#),
    ];
    for (reason, expected) in pairs {
        let actual = serde_json::to_string(&reason).unwrap();
        assert_eq!(
            actual, expected,
            "reason {reason:?} should serialize as {expected}"
        );
    }
}

/// [T-EN010] [T-EN014] [T-EN017] Wire tags and process exit codes are public. Both READMEs list every code.
#[test]
fn error_codes_match_the_wire_and_both_readmes() {
    use ErrorCode::*;
    let cases = [
        (UsageError, 64, "USAGE_ERROR"),
        (DataError, 65, "DATA_ERROR"),
        (NotFound, 66, "NOT_FOUND"),
        (Internal, 70, "INTERNAL"),
        (IoError, 74, "IO_ERROR"),
        (TempFailure, 75, "TEMP_FAILURE"),
        (Unknown, 104, "UNKNOWN"),
        (Timeout, 124, "TIMEOUT"),
        (InterruptedSigint, 130, "INTERRUPTED_SIGINT"),
        (InterruptedSigterm, 143, "INTERRUPTED_SIGTERM"),
    ];
    let mut expected = vec![0];
    for (code, number, tag) in cases {
        match code {
            UsageError | DataError | NotFound | Internal | IoError | TempFailure | Unknown
            | Timeout | InterruptedSigint | InterruptedSigterm => {}
        }
        assert_eq!(code.exit_code(), number, "{code:?}");
        assert_eq!(serde_json::to_value(code).unwrap(), tag, "{code:?}");
        expected.push(number);
    }
    expected.sort_unstable();

    for (name, readme, heading) in [
        (
            "README.md",
            include_str!("../../README.md"),
            "## Exit codes",
        ),
        (
            "README.ja.md",
            include_str!("../../README.ja.md"),
            "## 終了コード",
        ),
    ] {
        let section = readme
            .split_once(heading)
            .unwrap_or_else(|| panic!("{name} has no {heading} section"))
            .1;
        let section = section
            .split_once("\n## ")
            .map_or(section, |(body, _)| body);
        let mut listed: Vec<u8> = section
            .lines()
            .filter_map(|line| line.strip_prefix('|'))
            .filter_map(|row| row.split('|').next()?.trim().parse().ok())
            .collect();
        listed.sort_unstable();
        assert_eq!(listed, expected, "{name}");
    }
}
