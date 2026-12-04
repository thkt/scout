use super::*;

#[test]
fn complete_output_serializes_with_empty_notes() {
    let data = serde_json::json!({"markdown":"a\nb"});
    for output in [
        CommandOutput::ok("md".into(), data.clone()),
        CommandOutput::with_degradation("md".into(), data.clone(), Degradation::default()),
    ] {
        assert_eq!(output.clone().render(false), "md");
        assert_eq!(
            output.render(true),
            r#"{"data":{"markdown":"a\nb"},"degraded":false,"notes":[]}"#
        );
    }
}

#[test]
fn partial_output_preserves_ordered_notes_and_reasons() {
    let mut degradation = Degradation::default();
    degradation.push("first".into(), DegradedReason::IssuesFetchFailed);
    degradation.push("second".into(), DegradedReason::PullsFetchFailed);
    let output = CommandOutput::with_degradation("md".into(), serde_json::Value::Null, degradation);
    assert_eq!(
        output.render(true),
        r#"{"data":null,"degraded":true,"notes":["first","second"],"degraded_reasons":["ISSUES_FETCH_FAILED","PULLS_FETCH_FAILED"]}"#
    );
}

#[test]
fn degraded_reason_serializes_screaming_snake_case() {
    use DegradedReason::*;
    let pairs = [
        (IssuesFetchFailed, "ISSUES_FETCH_FAILED"),
        (PullsFetchFailed, "PULLS_FETCH_FAILED"),
        (ReleasesFetchFailed, "RELEASES_FETCH_FAILED"),
        (ReadmeFetchFailed, "README_FETCH_FAILED"),
        (ReadmeBlobFetchFailed, "README_BLOB_FETCH_FAILED"),
        (ReadmeDecodeFailed, "README_DECODE_FAILED"),
        (UrlFetchFailed, "URL_FETCH_FAILED"),
        (ReadabilityFallback, "READABILITY_FALLBACK"),
        (BraveSearchFailed, "BRAVE_SEARCH_FAILED"),
        (ParallelSearchFailed, "PARALLEL_SEARCH_FAILED"),
        (SlackThreadTruncated, "SLACK_THREAD_TRUNCATED"),
        (SlackUsersCapped, "SLACK_USERS_CAPPED"),
        (SlackOutputTruncated, "SLACK_OUTPUT_TRUNCATED"),
        (SlackLookupFailed, "SLACK_LOOKUP_FAILED"),
        (DecodeUncertain, "DECODE_UNCERTAIN"),
    ];
    for (reason, expected) in pairs {
        assert_eq!(
            serde_json::to_string(&reason).unwrap(),
            format!(r#""{expected}""#),
            "{reason:?}"
        );
    }
}

impl ErrorCode {
    pub(crate) fn expected_wire(self) -> (u8, &'static str, bool) {
        match self {
            Self::UsageError => (64, "USAGE_ERROR", false),
            Self::DataError => (65, "DATA_ERROR", false),
            Self::NotFound => (66, "NOT_FOUND", false),
            Self::Internal => (70, "INTERNAL", false),
            Self::IoError => (74, "IO_ERROR", false),
            Self::TempFailure => (75, "TEMP_FAILURE", true),
            Self::Unknown => (104, "UNKNOWN", false),
            Self::Timeout => (124, "TIMEOUT", true),
            Self::InterruptedSigint => (130, "INTERRUPTED_SIGINT", false),
            Self::InterruptedSigterm => (143, "INTERRUPTED_SIGTERM", false),
        }
    }
}

#[test]
fn error_codes_match_the_wire_and_both_readmes() {
    use clap::ValueEnum;
    let mut expected = vec![0, 1];
    for &code in ErrorCode::value_variants() {
        let (number, tag, retryable) = code.expected_wire();
        assert_eq!(code.exit_code(), number, "{code:?}");
        assert_eq!(code.is_retryable(), retryable, "{code:?}");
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
