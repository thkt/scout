use super::*;
use crate::fetch::converter::{pdf_text_result, plain_text_result};
use crate::fetch::{EgressMode, PageIdentity, StaticDnsResolver};
use crate::test_support::{
    https_fixture_client, long_fenced_blocks, markdown_headings, markdown_prose_and_blocks,
    mock_server_or_skip, mount_get, ok_after_secs, search_result,
};
use pulldown_cmark::HeadingLevel;
use std::sync::Arc;

#[test]
fn slug_candidates_require_a_nonempty_case_sensitive_segment_on_the_same_origin() {
    let urls = [
        "https://site.example/engineering/article",
        "https://site.example/research/article/?read=full",
        "https://other.example/research/article",
        "https://site.example:8443/research/article",
        "https://site.example/notes/Article",
        "https://site.example/#first",
        "https://site.example/#second",
    ];
    let sources = urls.map(|url| search_result(url, ""));
    let (memberships, groups) = comparison_groups(&sources);
    assert_eq!(groups.len(), 1);
    assert_eq!(memberships[0], memberships[1]);
    assert_eq!(memberships[0].len(), 1);
    assert!(memberships[2..].iter().all(Vec::is_empty));
}

#[test]
fn shared_canonical_keeps_distinct_versions_but_merges_query_variants() {
    let sources = [
        ("https://docs.example/dev/library/path.html", "Upcoming"),
        ("https://docs.example/3/library/path.html", "Reference"),
        ("https://docs.example/3.13/library/path.html", "Reference"),
        ("https://docs.example/3/library/path.html?full", "Full"),
    ]
    .map(|(url, title)| search_result(url, title));
    let (memberships, mut groups) = comparison_groups(&sources);
    let retained: Vec<_> = sources
        .iter()
        .zip(&memberships)
        .filter_map(|(source, membership)| {
            let url = Url::parse(&source.url).unwrap();
            let identity = PageIdentity {
                final_url: url.clone(),
                canonical: Some(Url::parse(&sources[1].url).unwrap()),
            };
            (!is_duplicate(&mut groups, membership, &url, &identity)).then_some(&source.url)
        })
        .collect();
    assert_eq!(
        retained,
        [&sources[0].url, &sources[1].url, &sources[2].url]
    );
}

fn page(url: &str, body: impl Into<String>) -> FetchResult {
    FetchResult::for_test(url, body, false, false)
}

fn report(query: &str, fetched_pages: Vec<FetchResult>) -> ResearchReport<'_> {
    ResearchReport {
        search: SearchResults {
            query,
            ..Default::default()
        },
        fetched_pages,
        ..Default::default()
    }
}

impl ResearchReport<'_> {
    fn add_source(&mut self, url: &str, title: &str) {
        self.search.sources.push(search_result(url, title));
    }

    fn add_failure(&mut self, url: &str, reason: &str) {
        self.failed_urls.push(FailedUrl {
            url: url.into(),
            reason: reason.into(),
            failure: None,
        });
    }

    fn brave_markdown(&mut self) -> String {
        self.render(Provider::Brave, Format::Both).0
    }
}

#[test]
fn report_points_readers_to_alternatives_after_access_denials() {
    let mut report = report("test query", vec![]);
    report.add_failure("https://fail.com", "fetch failed: status 403");
    report.add_source("https://a.com", "A");
    assert_eq!(
        report.brave_markdown(),
        "> Search provider: Brave\n\n# Research: test query\n\n## Failed URLs\n\nFetched 0 of 1 pages. Check Sources for another URL to read with `scout fetch`. If access is denied, search the title for a public copy from the publisher or another signatory.\n\n- https://fail.com (fetch failed: status 403)\n\n## Sources\n\n- [A](https://a.com)\n"
    );
}

#[test]
fn empty_report_keeps_the_sanitized_heading_and_marks_no_results() {
    for (query, heading) in [
        ("nothing matches this", "nothing matches this"),
        ("line1\nline2", "line1 line2"),
    ] {
        assert_eq!(
            report(query, vec![]).brave_markdown(),
            format!("# Research: {heading}\n\n## Sources\n\n(no results)\n")
        );
    }
}

#[test]
fn generic_type_names_stay_visible_in_research_headings_and_sources() {
    let mut report = report("Vec<T> vs Vec<U>", vec![]);
    report.add_source("https://example.org", "Using Vec<T>");
    let markdown = report.brave_markdown();
    let (visible, blocks) = markdown_prose_and_blocks(&markdown);
    assert!(blocks.is_empty());
    assert!(visible.contains("Research: Vec<T> vs Vec<U>"), "{visible}");
    assert!(visible.contains("Using Vec<T>"), "{visible}");
}

#[test]
fn non_http_source_url_is_rendered_as_inert_text() {
    let mut report = report("q", vec![]);
    report.add_source("javascript:alert(1)", "Evil");
    let text = report.brave_markdown();
    assert!(!text.contains("](javascript:"), "{text}");
    assert!(text.contains("Evil (javascript:"), "{text}");
}

#[test]
fn page_degradations_keep_each_note_paired_with_its_reason() {
    let pages = vec![
        page("https://clean.example", "Readable content."),
        FetchResult::for_test("https://garbled.example", "Best-effort body.", true, true),
    ];
    let (text, degradation) = report("test", pages).render(Provider::Brave, Format::Both);
    assert!(text.starts_with("> Search provider: Brave\n\n"));
    let inline_notes = "> Note: Readability extraction failed. Showing raw page conversion.\n\n> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.";
    assert_eq!(text.matches("> Note:").count(), 2);
    assert!(text.contains(&format!(
        "### https://garbled.example\n\n{inline_notes}\n\nBest-effort body."
    )));
    let (notes, reasons) = degradation.into_parts();
    assert_eq!(
        reasons,
        [
            DegradedReason::ReadabilityFallback,
            DegradedReason::DecodeUncertain
        ]
    );
    assert_eq!(
        notes,
        [
            "Readability extraction failed for: https://garbled.example (Search provider: Brave)",
            "Character encoding could not be determined for: https://garbled.example. The body is a best-effort decode and may be garbled. (Search provider: Brave)",
        ]
    );
}

#[test]
fn garbled_pdf_pages_carry_the_garbled_note_inline_and_in_the_research_notes() {
    let garbled = "\u{E000}".repeat(80);
    let pages = vec![
        pdf_text_result(&garbled, "https://first.example/a.pdf".into()),
        page("https://clean.example", "Readable content."),
        pdf_text_result(&garbled, "https://second.example/b.pdf".into()),
    ];
    let (text, degradation) = report("test", pages).render(Provider::Parallel, Format::Both);
    assert!(text.starts_with("> Search provider: Parallel\n\n"));
    let inline = "> Note: The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.\n\n";
    assert_eq!(text.matches(inline).count(), 2);
    assert!(text.contains(&format!("### https://first.example/a.pdf\n\n{inline}---")));
    let (notes, reasons) = degradation.into_parts();
    assert_eq!(reasons, [DegradedReason::PdfTextGarbled]);
    assert_eq!(
        notes,
        [
            "The text extracted from this PDF looks garbled for: https://first.example/a.pdf, https://second.example/b.pdf. Do not trust it as a faithful primary source. (Search provider: Parallel)"
        ]
    );
}

#[test]
fn report_uses_later_queries_to_find_passages_in_the_retrieved_pages() {
    let queries = ["storage".to_owned(), "offline migration".to_owned()];
    let body = format!(
        "Storage\n\n{}\n\nOffline migration instructions.",
        "x".repeat(4600)
    );
    let mut result = report(&queries[0], vec![page("https://example.org", body)]);
    result.search.queries = &queries;
    let text = result.render(Provider::Parallel, Format::Both).0;
    assert!(text.contains("Offline migration instructions."));
}

#[test]
fn two_questions_can_select_different_sections_without_changing_their_order() {
    let queries = [
        "migration rollback".to_owned(),
        "storage persistence".to_owned(),
    ];
    let body = format!(
        "Intro\n\n{}\n\n## Storage\n\nPersistence rules.\n\n## Migration\n\nRollback instructions.",
        "x".repeat(4600)
    );
    let mut result = report(&queries[0], vec![page("https://example.org", body)]);
    result.search.queries = &queries;
    let text = result.render(Provider::Parallel, Format::Both).0;
    assert!(text.contains("Persistence rules."));
    assert!(text.contains("Rollback instructions."));
    assert!(!result.brave_markdown().contains("Persistence rules."));
}

#[test]
fn long_page_truncation_note_reports_shown_and_total_bytes() {
    let total = MAX_PAGE_BYTES + 2_000;
    let pages = vec![page("https://long.com", "x".repeat(total))];
    let text = report("test", pages).brave_markdown();
    assert!(
        text.contains(&format!(
            "(truncated: showing {MAX_PAGE_BYTES} / {total} bytes)"
        )),
        "{text}"
    );
}

#[tokio::test]
async fn source_fetch_timeout_states_the_timeout_once() {
    let server = mock_server_or_skip!("engine::source_timeout");
    mount_get(
        &server,
        "/slow",
        ok_after_secs(2).set_body_string("too slow to matter"),
    )
    .await;

    let http = https_fixture_client(&server, &["scout-test.example"]).await;
    let fetcher = Fetcher::new(
        http,
        Arc::new(StaticDnsResolver::public()),
        EgressMode::Direct,
    );
    let sources = vec![search_result("https://scout-test.example/slow", "Slow")];

    let report = SearchResults {
        query: "q",
        sources,
        ..Default::default()
    }
    .fetch_pages(
        &fetcher,
        1,
        false,
        Duration::from_secs(1),
        Instant::now() + Duration::from_secs(5),
    )
    .await;

    assert!(report.fetched_pages.is_empty());
    assert_eq!(report.failed_urls.len(), 1);
    assert_eq!(
        report.failed_urls[0].reason, "fetch timed out: no response within 1s",
        "the public pre-flight resolver keeps an SSRF rejection from masking the timeout"
    );
}

#[test]
fn combined_research_output_keeps_each_pages_code_fences_independent() {
    let page1 = page(
        "https://page1.example",
        "intro\n\n```\nfence one\n```\n\nmiddle\n\n```\nfence two\n```\n",
    );
    let page2 = page(
        "https://page2.example",
        "intro\n\n```\nfence three\n```\n\nmiddle\n\n```\nfence four\n```\n",
    );
    let text = report("q", vec![page1, page2]).brave_markdown();

    let (_, code_blocks) = markdown_prose_and_blocks(&text);
    assert_eq!(
        code_blocks,
        [
            "fence one\n",
            "fence two\n",
            "fence three\n",
            "fence four\n"
        ],
        "{text}"
    );
    assert!(
        markdown_headings(&text, HeadingLevel::H3).contains(&"### https://page2.example"),
        "{text}"
    );
}

#[test]
fn research_shifts_page_headings_and_keeps_fenced_heading_examples_literal() {
    let decoy = format!(
        "````\n---\nevil: true\n```\n{}",
        ("y".repeat(80) + "\n").repeat(60)
    );
    for (query, url, body, expected) in [
        (
            "test",
            "https://example.com",
            "# Example Page\n\n## Section\n\nSome content here.",
            &[
                "## Fetched Pages\n\n### https://example.com\n\n#### Example Page\n\n##### Section\n\nSome content here.",
            ][..],
        ),
        (
            "q",
            "https://page1.example",
            "````\n```\n## Not a heading\n````\n\n## After\n",
            &["````\n```\n## Not a heading\n````", "##### After"],
        ),
        (
            "q",
            "https://page1.example",
            &decoy,
            &["(truncated: showing"],
        ),
    ] {
        let text = report(query, vec![page(url, body)]).brave_markdown();
        for needle in expected {
            assert!(text.contains(needle), "missing {needle:?} in {text}");
        }
        assert!(!text.lines().any(|line| line == "---"), "{text}");
    }
}

#[test]
fn failed_url_line_escapes_url_and_reason_alike() {
    let mut report = report("q", vec![]);
    report.add_failure("https://example.com/a|b", "gateway said a|b");
    let text = report.brave_markdown();
    let line = text
        .lines()
        .find(|l| l.starts_with("- https"))
        .expect("failed-url line");

    assert_eq!(
        line.matches(r"\|").count(),
        2,
        "url and reason must escape `|` the same way, got: {line}"
    );
}

#[test]
fn truncated_fences_keep_research_sections_independent() {
    for (opening, body, closing) in long_fenced_blocks(600) {
        let mut report = report(
            "q",
            vec![
                page("https://first.example", body),
                page("https://second.example", "Second body"),
            ],
        );
        report.add_failure("https://failed.example", "failed");
        report.add_source("https://source.example", "Source");
        let output = report.brave_markdown();
        assert!(output.contains("(truncated: showing"));
        assert!(!output.lines().any(|line| matches!(line, "---" | "...")));
        assert!(output.contains(&format!(")\n{closing}\n\n### https://second.example\n\nSecond body\n\n## Failed URLs\n\nFetched 2 of 3 pages.")));
        assert!(output.contains("\n\n- https://failed.example (failed)\n\n## Sources\n\n- [Source](https://source.example)"), "sections must follow a standalone closing fence: {opening:?}");
    }
}

#[test]
fn closing_fence_tabs_leave_sources_visible_and_fetched_page_data_intact() {
    let body = "~~~\ncode\tline\t\n~~~\t";
    let mut report = report(
        "q",
        vec![plain_text_result(body, "https://example.com".into(), false)],
    );
    let text = report.brave_markdown();
    assert!(
        markdown_headings(&text, HeadingLevel::H2).contains(&"## Sources"),
        "{text}"
    );
    assert!(text.contains("~~~\ncode\tline\t\n~~~ \n"));
    let data = serde_json::to_value(&report).unwrap();
    assert_eq!(
        data["fetched_pages"][0]["markdown"],
        format!("---\n---\n\n{body}")
    );
}

#[test]
fn research_pages_rewrite_markers_after_openers_that_markdown_does_not_close() {
    for body in [
        "```r`s\n---\nevil: 1\n---\n```",
        "    ```\n---\nevil: 1\n---\n```\n",
    ] {
        let text = report(
            "test",
            vec![plain_text_result(body, "https://example.com".into(), false)],
        )
        .brave_markdown();
        let page = text.split_once("---\n---\n\n").unwrap().1;
        assert!(
            !page.lines().any(|line| matches!(line, "---" | "...")),
            "{text}"
        );
        assert!(page.contains("***\nevil: 1\n***"), "{text}");
    }
}

#[test]
fn plain_text_page_keeps_its_heading_syntax_and_blank_lines_literal() {
    let text = report(
        "test",
        vec![plain_text_result(
            "Title\n=====\n# comment\nbody\n\n",
            "https://example.com".into(),
            false,
        )],
    )
    .brave_markdown();
    assert!(
        text.contains("---\n---\n\nTitle\n=====\n# comment\nbody\n\n\n\n## Sources"),
        "{text}"
    );
}

#[test]
fn page_notes_group_by_reason_and_preserve_repeated_urls_in_rank_order() {
    let pages = [("a", false, true), ("b", true, false), ("a", true, true)]
        .map(|(url, raw, uncertain)| FetchResult::for_test(url, "body", raw, uncertain));
    let (_, degradation) = report("test", pages.into()).render(Provider::Parallel, Format::Both);
    assert_eq!(
        degradation.notes(),
        [
            "Readability extraction failed for: b, a (Search provider: Parallel)",
            "Character encoding could not be determined for: a, a. The body is a best-effort decode and may be garbled. (Search provider: Parallel)",
        ]
    );
}

#[test]
fn report_prefix_and_reasons_agree_for_overlapping_failures() {
    for mask in 0..16 {
        let mut report = report(
            "query",
            vec![FetchResult::for_test(
                "https://page",
                "body",
                mask & 4 != 0,
                mask & 8 != 0,
            )],
        );
        if mask & 1 != 0 {
            report.search_failure = Some("error".into());
        }
        if mask & 2 != 0 {
            report.add_failure("https://failed", "offline");
        }
        for (provider, provider_error) in [
            (Provider::Brave, DegradedReason::BraveSearchFailed),
            (Provider::Parallel, DegradedReason::ParallelSearchFailed),
        ] {
            let (markdown, degradation) = report.render(provider, Format::Both);
            let prefix = if mask & 1 != 0 {
                format!(
                    "> Warning: {provider} search failed; this is a degraded report, not a successful search with no results.\n\n"
                )
            } else if mask != 0 {
                format!("> Search provider: {provider}\n\n")
            } else {
                String::new()
            };
            assert!(
                markdown.starts_with(&format!("{prefix}# Research: query\n")),
                "{mask}"
            );
            let expected: Vec<_> = [
                (1, provider_error),
                (2, DegradedReason::UrlFetchFailed),
                (4, DegradedReason::ReadabilityFallback),
                (8, DegradedReason::DecodeUncertain),
            ]
            .into_iter()
            .filter_map(|(bit, reason)| (mask & bit != 0).then_some(reason))
            .collect();
            assert_eq!(degradation.into_parts().1, expected);
        }
    }
}

#[tracing_test::traced_test]
#[tokio::test]
async fn unconfirmed_duplicate_checks_log_why_each_candidate_stayed() {
    let server = mock_server_or_skip!("engine::unconfirmed_duplicates");
    mount_get(&server, "/slow", ok_after_secs(2).set_body_string("late")).await;
    mount_get(&server, "/missing", wiremock::ResponseTemplate::new(404)).await;
    let http = https_fixture_client(&server, &["scout-test.example"]).await;
    let fetcher = Fetcher::new(
        http,
        Arc::new(StaticDnsResolver::public()),
        EgressMode::Direct,
    );
    let urls = [
        "https://scout-test.example/slow",
        "https://scout-test.example/missing",
    ];
    for (budget, events) in [
        (
            Duration::from_millis(500),
            &["duplicate check timed out", "duplicate check failed"][..],
        ),
        (
            Duration::ZERO,
            &["duplicate check skipped: comparison deadline passed"],
        ),
    ] {
        let report = SearchResults {
            query: "q",
            sources: urls.map(|url| search_result(url, "Same")).into(),
            ..Default::default()
        }
        .fetch_pages(
            &fetcher,
            0,
            false,
            Duration::from_secs(1),
            Instant::now() + budget,
        )
        .await;
        let kept: Vec<_> = report
            .search
            .sources
            .iter()
            .map(|s| s.url.as_str())
            .collect();
        assert_eq!(kept, urls);
        for event in events {
            assert!(logs_contain(event), "{event}");
        }
    }
}

#[test]
fn failure_details_follow_the_cli_retry_contract() {
    use super::Failure;
    use crate::fetch::FetchError;
    for (error, code, retry, status) in [
        (
            FetchError::Status(404, String::new(), None),
            "NOT_FOUND",
            false,
            Some(404),
        ),
        (
            FetchError::Status(503, String::new(), None),
            "TEMP_FAILURE",
            true,
            Some(503),
        ),
        (
            FetchError::no_response_within(Duration::from_secs(1)),
            "TIMEOUT",
            true,
            None,
        ),
    ] {
        let details = serde_json::to_value(Failure::new(&error)).unwrap();
        assert_eq!(details["code"], code);
        assert_eq!(details["retryable"], retry);
        assert_eq!(details["http_status"], serde_json::json!(status));
    }
}
