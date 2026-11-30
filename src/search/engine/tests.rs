use super::*;
use crate::fetch::converter::plain_text_result;
use crate::fetch::{EgressMode, StaticDnsResolver};
use crate::test_support::test_client_builder;
use crate::test_support::try_spawn_mock_server;
use reqwest::redirect::Policy;
use std::sync::Arc;
use tokio::sync::watch;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

fn make_source(url: &str, title: &str) -> SearchResult {
    SearchResult {
        url: url.into(),
        title: title.into(),
        description: String::new(),
    }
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

/// [T-SE003] Failed URLs precede sources.
#[test]
fn format_report_includes_sections() {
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
        report.render().0,
        "# Research: test query\n\n## Failed URLs\n\n- https://fail.com (timeout)\n\n## Sources\n\n- [A](https://a.com)\n"
    );
}

/// [T-SE007] [T-SE013] Empty reports retain the sanitized heading and zero-result marker.
#[test]
fn format_report_marks_zero_results_in_sources() {
    for (query, heading) in [
        ("nothing matches this", "nothing matches this"),
        ("line1\nline2", "line1 line2"),
    ] {
        assert_eq!(
            report(query, vec![]).render().0,
            format!("# Research: {heading}\n\n## Sources\n\n(no results)\n")
        );
    }
}

/// [T-SE010] A source URL with a non-http scheme stays inert.
#[test]
fn format_report_neutralizes_javascript_source_url() {
    let mut report = report("q", vec![]);
    report
        .search
        .sources
        .push(make_source("javascript:alert(1)", "Evil"));
    let text = report.render().0;
    assert!(!text.contains("](javascript:"), "{text}");
    assert!(text.contains("Evil (javascript:"), "{text}");
}

/// [T-SE004] Fetched pages nest both heading levels.
#[test]
fn format_report_includes_fetched_pages() {
    let body = "# Example Page\n\n## Section\n\nSome content here.";
    let text = report("test", vec![page("https://example.com", body)])
        .render()
        .0;
    assert!(text.contains("## Fetched Pages\n\n### https://example.com\n\n#### Example Page\n\n##### Section\n\nSome content here."), "{text}");
}

/// [T-SE011] [T-F070] A flagged page contributes one inline note and one envelope reason.
#[test]
fn format_report_prepends_decode_uncertain_note() {
    let note = "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.";
    for (query, clean, uncertain) in [
        ("test", "Readable content.", "Best-effort body."),
        ("", "Readable.", "Best-effort."),
    ] {
        let pages = vec![
            page("https://clean.example", clean),
            page("https://garbled.example", uncertain).with_decode_uncertain(true),
        ];
        let (text, degradation) = report(query, pages).render();
        assert_eq!(text.matches(note).count(), 1, "{text}");
        assert!(
            text.contains(&format!(
                "### https://garbled.example\n\n{note}\n\n{uncertain}"
            )),
            "{text}"
        );
        let (notes, reasons) = degradation.into_parts();
        assert_eq!(reasons, [DegradedReason::DecodeUncertain]);
        assert_eq!(
            notes,
            [
                "Character encoding could not be determined for: https://garbled.example. The body is a best-effort decode and may be garbled."
            ]
        );
    }
}

/// [T-SE005] The truncation note reports both byte counts.
#[test]
fn format_report_truncates_long_pages() {
    let total = MAX_PAGE_BYTES + 2_000;
    let pages = vec![page("https://long.com", "x".repeat(total))];
    let text = report("test", pages).render().0;
    assert!(
        text.contains(&format!(
            "(truncated: showing {MAX_PAGE_BYTES} / {total} bytes)"
        )),
        "{text}"
    );
}

/// [T-SE015] Research timeouts must not repeat the error prefix.
/// A public pre-flight resolver and loopback HTTP client bypass only the mock
/// connection guard; otherwise SSRF rejection would mask the timeout.
#[tokio::test]
async fn source_fetch_timeout_states_the_timeout_once() {
    let Some(server) = try_spawn_mock_server("engine::source_timeout").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(2))
                .set_body_string("too slow to matter"),
        )
        .mount(&server)
        .await;

    let addr = *server.address();
    let http = test_client_builder()
        .redirect(Policy::none())
        .resolve("scout-test.example", addr)
        .build()
        .expect("test client builds");
    let fetcher = Fetcher::new(
        http,
        Arc::new(StaticDnsResolver::public()),
        EgressMode::Direct,
        watch::channel(false).0,
    );
    let sources = vec![make_source(
        &format!("http://scout-test.example:{}/slow", addr.port()),
        "Slow",
    )];

    let report = SearchResults {
        query: "q",
        sources,
    }
    .fetch_pages(&fetcher, 1, Duration::from_secs(1))
    .await;

    assert!(report.fetched_pages.is_empty());
    assert_eq!(report.failed_urls.len(), 1);
    assert_eq!(
        report.failed_urls[0].reason,
        "fetch timed out: no response within 1s"
    );
}

/// [T-SE019] Two hand-built pages keep their four fenced blocks as four code
/// blocks with their own text, and the second page's URL heading parses as a
/// heading rather than as text inside the first page's fence.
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
    let text = report("q", vec![page1, page2]).render().0;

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

/// [T-SE020] Preserve a heading inside a wider fence and shift the one after it.
#[test]
fn combined_research_output_keeps_a_longer_fence_open_across_a_shorter_run() {
    let page = page(
        "https://page1.example",
        "````\n```\n## Not a heading\n````\n\n## After\n",
    );
    let text = report("q", vec![page]).render().0;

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

/// [T-FC088] A hand-built unclosed four-backtick fence with a shorter decoy
/// is truncated and contains no bare YAML marker afterward.
/// The fixture bypasses initial neutralization and has no matching close.
#[test]
fn combined_research_output_reneutralizes_a_marker_past_a_decoy_close_inside_a_longer_fence() {
    let filler = "y".repeat(80) + "\n";
    let markdown = format!("````\n---\nevil: true\n```\n{}", filler.repeat(60));
    let page = page("https://page1.example", markdown);
    let text = report("q", vec![page]).render().0;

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

/// [T-SE018] Failed URL and reason both require inline escaping; neither is
/// a link target where `|` could safely remain unescaped.
#[test]
fn failed_url_line_escapes_url_and_reason_alike() {
    let mut report = report("q", vec![]);
    report.failed_urls.push(FailedUrl {
        url: "https://example.com/a|b".into(),
        reason: "gateway said a|b".into(),
    });
    let text = report.render().0;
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

/// [T-SE023] Literal close/next-page/Failed URLs/Sources boundaries after a cut;
/// both fence characters, widths, decoy closes and YAML markers.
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
        let output = report.render().0;
        assert!(output.contains("(truncated: showing"));
        assert!(!output.lines().any(|line| matches!(line, "---" | "...")));
        assert!(output.contains(&format!(")\n{closing}\n\n### https://second.example\n\nSecond body\n\n## Failed URLs\n\n- https://failed.example (failed)\n\n## Sources\n\n- [Source](https://source.example)")), "sections must follow a standalone closing fence: {opening:?}");
    }
}

/// [T-SE021] Research must not reinterpret plain-text headings or consume blank lines.
#[test]
fn format_report_preserves_plain_text_literals() {
    let text = report(
        "test",
        vec![plain_text_result(
            "Title\n=====\n# comment\nbody\n\n",
            "https://example.com".into(),
            false,
        )],
    )
    .render()
    .0;
    assert!(
        text.contains("---\n---\n\nTitle\n=====\n# comment\nbody\n\n\n\n## Sources"),
        "{text}"
    );
}
