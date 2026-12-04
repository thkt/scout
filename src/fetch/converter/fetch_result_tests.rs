use super::test_helpers::{article, convert};
use super::*;
use crate::fetch::agent_search;
use crate::search::engine::MAX_PAGE_BYTES;
use crate::yaml::truncate_and_reneutralize;

#[test]
fn always_includes_frontmatter() {
    let article = ExtractedArticle {
        title: Some("My Title".into()),
        byline: Some("Jane Doe".into()),
        published_time: Some("2026-01-15".into()),
        content_html: "<p>Body text</p>".into(),
        extraction: Extraction::Readability,
    };

    let result = convert(&article);

    assert_eq!(
        result.markdown(),
        "---\ntitle: \"My Title\"\nauthor: \"Jane Doe\"\ndate: \"2026-01-15\"\n---\n\nBody text"
    );
}

#[test]
fn frontmatter_omits_missing_fields() {
    let article = ExtractedArticle {
        title: Some("Only Title".into()),
        ..article("<p>Text</p>")
    };

    let result = convert(&article);

    assert_eq!(result.markdown(), "---\ntitle: \"Only Title\"\n---\n\nText");
}

#[test]
fn frontmatter_body_cannot_inject_document_marker() {
    let body = "intro\n---\ninjected: pwned\nreal";
    let out = format_body("title: \"T\"\n", body);

    let after_fm = out.split("---\n\n").nth(1).expect("body after frontmatter");
    assert!(
        !after_fm.lines().any(|l| l == "---" || l == "..."),
        "page body must not introduce a bare YAML document marker:\n{out}"
    );
    assert!(after_fm.contains("injected: pwned"));
}

#[test]
fn raw_fallback_and_decode_uncertain_flags_are_reported_independently() {
    for extraction in [
        Extraction::Readability,
        Extraction::RawFallback,
        Extraction::RawRequested,
    ] {
        for decode_uncertain in [false, true] {
            let article = ExtractedArticle {
                extraction,
                ..article("<h1>x</h1>")
            };
            let result = to_fetch_result(
                &article,
                None,
                "https://example.com".into(),
                decode_uncertain,
            );
            assert_eq!(
                result.used_raw_fallback(),
                extraction == Extraction::RawFallback
            );
            assert_eq!(result.decode_uncertain(), decode_uncertain);
            assert!(result.with_heading_offset(2).ends_with("### x"));
        }
    }
}

#[test]
fn a_title_over_the_cap_still_yields_a_closed_frontmatter_and_a_body() {
    let article = ExtractedArticle {
        title: Some("T".repeat(120_000)),
        byline: None,
        published_time: None,
        content_html: "<p>body text</p>".to_owned(),
        extraction: Extraction::Readability,
    };

    let result = convert(&article);
    let cut = truncate_and_reneutralize(result.markdown().into(), MAX_PAGE_BYTES);
    let delimiters = cut.lines().filter(|l| *l == "---").count();

    assert_eq!(
        delimiters, 2,
        "the frontmatter must open and close within the cap:\n{cut}"
    );
    assert!(
        cut.contains("body text"),
        "the body must survive a title that would otherwise fill the cap:\n{cut}"
    );
}

#[test]
fn plain_text_lone_cr_cannot_start_a_yaml_marker_line() {
    let result = plain_text_result(
        "a\r--- evil: true\r\nb\r...\r",
        "https://example.com".into(),
        false,
    );

    assert_eq!(result.markdown(), "---\n---\n\na\n*** evil: true\nb\n***\n");
}

#[test]
fn inline_code_lone_cr_cannot_start_a_yaml_marker_line() {
    let result = convert(&article("<p><code>x&#13;--- evil: true</code></p>"));

    let body = result.markdown().strip_prefix("---\n---\n\n").unwrap();
    assert!(!body.contains('\r'), "{body:?}");
    assert!(
        !body.lines().any(|line| line.starts_with("---")),
        "{body:?}"
    );
}

#[test]
fn frontmatter_caps_byline_and_published_time() {
    let article = ExtractedArticle {
        byline: Some("b".repeat(10_000)),
        published_time: Some(format!("2026-08-16T{}", "0".repeat(10_000))),
        ..article("<p>Text</p>")
    };

    let result = convert(&article);

    for key in ["author: ", "date: "] {
        let line = result
            .markdown()
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap_or_else(|| panic!("frontmatter must carry {key}"));
        assert!(line.len() < 10_000, "{key} is {} bytes", line.len());
    }
}

#[test]
fn quote_and_newline_in_the_template_cannot_break_the_frontmatter() {
    let html = "<html><head><meta name=\"agent:endpoint\" \
        content='https://example.com/search?q={query}&x=a\"b&#10;injected: true&#10;---'>\
        <meta name=\"agent:method\" content=\"GET\"></head><body><p>Body text</p></body></html>";
    let endpoint = agent_search::endpoint(html, &url::Url::parse("https://example.com/").unwrap())
        .expect("the template passes every condition");
    assert!(
        endpoint.contains('"') && endpoint.contains('\n'),
        "{endpoint:?}"
    );
    let result = to_fetch_result(
        &article("<p>Body text</p>"),
        Some(&endpoint),
        "https://example.com/".into(),
        false,
    );
    let markdown = result.markdown();

    let (frontmatter, body) = markdown
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("---\n\n"))
        .unwrap_or_else(|| panic!("frontmatter must open and close: {markdown:?}"));
    assert_eq!(
        frontmatter,
        "agent:\n  \
        endpoint: \"https://example.com/search?q={query}&x=a\\\"b\\ninjected: true\\n---\"\n  \
        method: \"GET\"\n"
    );
    assert_eq!(markdown.lines().filter(|line| *line == "---").count(), 2);
    assert!(body.contains("Body text"));
}

#[test]
fn plain_text_has_no_html_extraction_or_heading_shift() {
    for uncertain in [false, true] {
        let result = plain_text_result("# Heading", "https://example.com".into(), uncertain);
        assert!(
            matches!(result.with_heading_offset(2), Cow::Borrowed(text) if text == result.markdown())
        );
        let reasons: Vec<_> = result.degradations().map(|item| item.reason).collect();
        assert_eq!(
            reasons,
            uncertain
                .then_some(DegradedReason::DecodeUncertain)
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({
                "url":"https://example.com", "markdown":"---\n---\n\n# Heading"
            })
        );
    }
}
