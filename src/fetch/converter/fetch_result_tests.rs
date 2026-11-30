use super::test_helpers::{article, convert};
use super::*;
use crate::fetch::agent_search;
use crate::search::engine::MAX_PAGE_BYTES;
use crate::yaml::truncate_and_reneutralize;

/// [T-FC001]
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

/// [T-FC002]
#[test]
fn frontmatter_omits_missing_fields() {
    let article = ExtractedArticle {
        title: Some("Only Title".into()),
        ..article("<p>Text</p>")
    };

    let result = convert(&article);

    assert_eq!(result.markdown(), "---\ntitle: \"Only Title\"\n---\n\nText");
}

/// [T-FC008] Neutralize document markers when attaching the body to the frontmatter.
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

/// [T-FC014] Raw-fallback and decode-uncertain flags have different sources;
/// swapping them or dropping either must be observable.
#[test]
fn to_fetch_result_carries_both_flags() {
    for extraction in [
        Extraction::Readability,
        Extraction::RawFallback,
        Extraction::RawRequested,
    ] {
        for decode_uncertain in [false, true] {
            let article = ExtractedArticle {
                extraction,
                ..article("<p>x</p>")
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
        }
    }
}

/// [T-FC104] Field caps must leave a closed frontmatter and body after
/// the caller's output cap, not merely shorten individual fields.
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
    let cut = truncate_and_reneutralize(result.markdown(), MAX_PAGE_BYTES);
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

/// [T-FC109] A lone CR in a plain-text body cannot start a YAML document marker line.
#[test]
fn plain_text_lone_cr_cannot_start_a_yaml_marker_line() {
    let result = plain_text_result(
        "a\r--- evil: true\r\nb\r...\r",
        "https://example.com".into(),
        false,
    );

    assert_eq!(result.markdown(), "---\n---\n\na\n*** evil: true\nb\n***\n");
}

/// [T-FC110] A lone CR inside inline code cannot start a YAML document marker line.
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

/// [T-FC101] Author and date frontmatter values are capped like the title.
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

/// [T-FC114] A template carrying `"` and a line break stays one escaped
/// scalar inside a closed frontmatter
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
