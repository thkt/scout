use super::*;
use crate::fetch::converter::plain_text_result;
use crate::fetch::{EgressMode, StaticDnsResolver};
use crate::test_support::{https_fixture_client, mock_server_or_skip, mount_get};
use std::sync::Arc;
use wiremock::ResponseTemplate;

fn make_source(url: &str, title: &str) -> SearchResult {
    SearchResult {
        url: url.into(),
        title: title.into(),
        description: String::new(),
    }
}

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
    let sources = urls.map(|url| make_source(url, ""));
    let (memberships, groups) = comparison_groups(&sources);
    assert_eq!(groups.len(), 1);
    assert_eq!(memberships[0], memberships[1]);
    assert_eq!(memberships[0].len(), 1);
    assert!(memberships[2..].iter().all(Vec::is_empty));
}

fn page(url: &str, body: impl Into<String>) -> FetchResult {
    FetchResult::for_test(url.into(), body.into(), false)
}

fn report(query: &str, fetched_pages: Vec<FetchResult>) -> ResearchReport<'_> {
    ResearchReport {
        search: SearchResults {
            query,
            sources: vec![],
        },
        fetched_pages,
        failed_urls: vec![],
        search_failure: None,
    }
}

#[test]
fn report_lists_failed_urls_before_sources() {
    let mut report = report("test query", vec![]);
    report.failed_urls.push(FailedUrl {
        url: "https://fail.com".into(),
        reason: "timeout".into(),
    });
    report
        .search
        .sources
        .push(make_source("https://a.com", "A"));
    assert_eq!(
        report.render(Provider::Brave).0,
        "> Search provider: Brave\n\n# Research: test query\n\n## Failed URLs\n\nFetched 0 of 1 pages. Retry the URLs below with `scout fetch`.\n\n- https://fail.com (timeout)\n\n## Sources\n\n- [A](https://a.com)\n"
    );
}

#[test]
fn empty_report_keeps_the_sanitized_heading_and_marks_no_results() {
    for (query, heading) in [
        ("nothing matches this", "nothing matches this"),
        ("line1\nline2", "line1 line2"),
    ] {
        assert_eq!(
            report(query, vec![]).render(Provider::Brave).0,
            format!("# Research: {heading}\n\n## Sources\n\n(no results)\n")
        );
    }
}

#[test]
fn generic_type_names_stay_visible_in_research_headings_and_sources() {
    use pulldown_cmark::{Event, Parser};

    let mut report = report("Vec<T> vs Vec<U>", vec![]);
    report
        .search
        .sources
        .push(make_source("https://example.org", "Using Vec<T>"));
    let markdown = report.render(Provider::Brave).0;
    let visible: String = Parser::new(&markdown)
        .filter_map(|event| match event {
            Event::Text(text) => Some(text.into_string()),
            _ => None,
        })
        .collect();
    assert!(visible.contains("Research: Vec<T> vs Vec<U>"), "{visible}");
    assert!(visible.contains("Using Vec<T>"), "{visible}");
}

#[test]
fn non_http_source_url_is_rendered_as_inert_text() {
    let mut report = report("q", vec![]);
    report
        .search
        .sources
        .push(make_source("javascript:alert(1)", "Evil"));
    let text = report.render(Provider::Brave).0;
    assert!(!text.contains("](javascript:"), "{text}");
    assert!(text.contains("Evil (javascript:"), "{text}");
}

#[test]
fn fetched_page_headings_nest_under_the_page_url() {
    let body = "# Example Page\n\n## Section\n\nSome content here.";
    let text = report("test", vec![page("https://example.com", body)])
        .render(Provider::Brave)
        .0;
    assert!(text.contains("## Fetched Pages\n\n### https://example.com\n\n#### Example Page\n\n##### Section\n\nSome content here."), "{text}");
}

#[test]
fn page_degradations_keep_each_note_paired_with_its_reason() {
    let pages = vec![
        page("https://clean.example", "Readable content."),
        FetchResult::for_test(
            "https://garbled.example".into(),
            "Best-effort body.".into(),
            true,
        )
        .with_decode_uncertain(true),
    ];
    let (text, degradation) = report("test", pages).render(Provider::Brave);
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
fn long_page_truncation_note_reports_shown_and_total_bytes() {
    let total = MAX_PAGE_BYTES + 2_000;
    let pages = vec![page("https://long.com", "x".repeat(total))];
    let text = report("test", pages).render(Provider::Brave).0;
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
        ResponseTemplate::new(200)
            .set_delay(Duration::from_secs(2))
            .set_body_string("too slow to matter"),
    )
    .await;

    let http = https_fixture_client(&server, &["scout-test.example"]).await;
    let fetcher = Fetcher::new(
        http,
        Arc::new(StaticDnsResolver::public()),
        EgressMode::Direct,
    );
    let sources = vec![make_source("https://scout-test.example/slow", "Slow")];

    let report = SearchResults {
        query: "q",
        sources,
    }
    .fetch_pages(
        &fetcher,
        1,
        Duration::from_secs(1),
        Instant::now() + Duration::from_secs(5),
        None,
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
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    let page1 = page(
        "https://page1.example",
        "intro\n\n```\nfence one\n```\n\nmiddle\n\n```\nfence two\n```\n",
    );
    let page2 = page(
        "https://page2.example",
        "intro\n\n```\nfence three\n```\n\nmiddle\n\n```\nfence four\n```\n",
    );
    let text = report("q", vec![page1, page2]).render(Provider::Brave).0;

    let mut code_blocks = Vec::new();
    let mut headings = Vec::new();
    let mut current: Option<(bool, String)> = None;
    for event in Parser::new(&text) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => current = Some((true, String::new())),
            Event::Start(Tag::Heading { .. }) => current = Some((false, String::new())),
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, buf)) = current.as_mut() {
                    buf.push_str(&t);
                }
            }
            Event::End(TagEnd::CodeBlock | TagEnd::Heading(_)) => {
                if let Some((is_code, buf)) = current.take() {
                    if is_code {
                        code_blocks.push(buf);
                    } else {
                        headings.push(buf);
                    }
                }
            }
            _ => {}
        }
    }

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
        headings.iter().any(|h| h == "https://page2.example"),
        "the second page's URL must parse as a heading, got {headings:?}:\n{text}"
    );
}

#[test]
fn combined_research_output_keeps_a_longer_fence_open_across_a_shorter_run() {
    let page = page(
        "https://page1.example",
        "````\n```\n## Not a heading\n````\n\n## After\n",
    );
    let text = report("q", vec![page]).render(Provider::Brave).0;

    assert!(
        text.contains("````\n```\n## Not a heading\n````"),
        "the heading-syntax line inside the 4-backtick fence must stay \
         literal, got:\n{text}"
    );
    assert!(
        text.contains("##### After"),
        "the heading after the matching 4-backtick close sits outside the \
         fence and must take the page-level shift, got:\n{text}"
    );
}

#[test]
fn combined_research_output_reneutralizes_a_marker_past_a_decoy_close_inside_a_longer_fence() {
    let filler = "y".repeat(80) + "\n";
    let markdown = format!("````\n---\nevil: true\n```\n{}", filler.repeat(60));
    let page = page("https://page1.example", markdown);
    let text = report("q", vec![page]).render(Provider::Brave).0;

    assert!(
        text.contains("(truncated: showing"),
        "output must actually be truncated for this scenario to be \
         meaningful, got:\n{text}"
    );
    assert!(
        !text.lines().any(|l| l == "---"),
        "a marker past a 3-backtick line that does not actually close its \
         4-backtick fence must still be re-neutralized once truncation cuts \
         before the fence's real close, got:\n{text}"
    );
}

#[test]
fn failed_url_line_escapes_url_and_reason_alike() {
    let mut report = report("q", vec![]);
    report.failed_urls.push(FailedUrl {
        url: "https://example.com/a|b".into(),
        reason: "gateway said a|b".into(),
    });
    let text = report.render(Provider::Brave).0;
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
    for (opening, decoy, closing) in [
        ("```rust", "~~~", "```"),
        ("~~~~rust", "~~~", "~~~~"),
        ("`````rust", "````", "`````"),
        ("   ```rust", "``` not a close", "```"),
    ] {
        let body = format!(
            "{opening}\n{decoy}\n---\n...\n{}\n{closing}\n",
            "let x = 1;\n".repeat(600)
        );
        let mut report = report(
            "q",
            vec![
                page("https://first.example", body),
                page("https://second.example", "Second body"),
            ],
        );
        report.failed_urls.push(FailedUrl {
            url: "https://failed.example".into(),
            reason: "failed".into(),
        });
        report
            .search
            .sources
            .push(make_source("https://source.example", "Source"));
        let output = report.render(Provider::Brave).0;
        assert!(output.contains("(truncated: showing"));
        assert!(!output.lines().any(|line| matches!(line, "---" | "...")));
        assert!(output.contains(&format!(")\n{closing}\n\n### https://second.example\n\nSecond body\n\n## Failed URLs\n\nFetched 2 of 3 pages. Retry the URLs below with `scout fetch`.\n\n- https://failed.example (failed)\n\n## Sources\n\n- [Source](https://source.example)")), "sections must follow a standalone closing fence: {opening:?}");
    }
}

#[test]
fn closing_fence_tabs_leave_sources_visible_and_fetched_page_data_intact() {
    use pulldown_cmark::{Event, HeadingLevel, Parser, Tag};

    let body = "~~~\ncode\tline\t\n~~~\t";
    let report = report(
        "q",
        vec![plain_text_result(body, "https://example.com".into(), false)],
    );
    let text = report.render(Provider::Brave).0;
    assert!(
        Parser::new(&text).into_offset_iter().any(|(event, range)| {
            matches!(
                event,
                Event::Start(Tag::Heading {
                    level: HeadingLevel::H2,
                    ..
                })
            ) && text[range].trim_end() == "## Sources"
        }),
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
fn plain_text_page_keeps_its_heading_syntax_and_blank_lines_literal() {
    let text = report(
        "test",
        vec![plain_text_result(
            "Title\n=====\n# comment\nbody\n\n",
            "https://example.com".into(),
            false,
        )],
    )
    .render(Provider::Brave)
    .0;
    assert!(
        text.contains("---\n---\n\nTitle\n=====\n# comment\nbody\n\n\n\n## Sources"),
        "{text}"
    );
}

#[test]
fn page_notes_group_by_reason_and_preserve_repeated_urls_in_rank_order() {
    let pages =
        [("a", false, true), ("b", true, false), ("a", true, true)].map(|(url, raw, uncertain)| {
            FetchResult::for_test(url.into(), "body".into(), raw).with_decode_uncertain(uncertain)
        });
    let (_, degradation) = report("test", pages.into()).render(Provider::Parallel);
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
            vec![
                FetchResult::for_test("https://page".into(), "body".into(), mask & 4 != 0)
                    .with_decode_uncertain(mask & 8 != 0),
            ],
        );
        if mask & 1 != 0 {
            report.search_failure = Some("error".into());
        }
        if mask & 2 != 0 {
            report.failed_urls.push(FailedUrl {
                url: "https://failed".into(),
                reason: "offline".into(),
            });
        }
        for (provider, provider_error) in [
            (Provider::Brave, DegradedReason::BraveSearchFailed),
            (Provider::Parallel, DegradedReason::ParallelSearchFailed),
        ] {
            let (markdown, degradation) = report.render(provider);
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
