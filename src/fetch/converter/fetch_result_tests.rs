mod access_wall;
mod images;

use super::test_helpers::{article, convert};
use super::*;
use crate::fetch::agent_search;

#[test]
fn frontmatter_includes_present_metadata_in_order() {
    let author = Some("Jane Doe");
    let date = Some("2026-01-15");
    for (title, body) in [("My Title", "Body text"), ("Only Title", "Text")] {
        for (byline, published, fields) in [
            (None, None, ""),
            (author, None, "author: \"Jane Doe\"\n"),
            (None, date, "date: \"2026-01-15\"\n"),
            (author, date, "author: \"Jane Doe\"\ndate: \"2026-01-15\"\n"),
        ] {
            let article = ExtractedArticle {
                title: Some(title.into()),
                byline: byline.map(String::from),
                published_time: published.map(String::from),
                ..article(&format!("<p>{body}</p>"))
            };
            assert_eq!(
                convert(&article).markdown(),
                format!("---\ntitle: \"{title}\"\n{fields}---\n\n{body}")
            );
        }
    }
}

#[test]
fn frontmatter_body_cannot_inject_document_marker() {
    let body = "intro\n---\ninjected: pwned\nreal";
    let result = plain_text_result(body, "https://example.org".into(), false);
    let out = result.markdown();

    let after_fm = out.split("---\n\n").nth(1).expect("body after frontmatter");
    assert!(
        !after_fm.lines().any(|l| l == "---" || l == "..."),
        "page body must not introduce a bare YAML document marker:\n{out}"
    );
    assert!(after_fm.contains("injected: pwned"));
}

#[test]
fn both_html_modes_keep_decoding_status_and_heading_levels() {
    for extraction in [Extraction::Document, Extraction::RawRequested] {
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
                true,
            );
            assert_eq!(result.decode_uncertain, decode_uncertain);
            assert_eq!(result.external_body(), "# x");
        }
    }
}

#[test]
fn a_title_over_the_cap_still_yields_a_closed_frontmatter_and_a_body() {
    let article = ExtractedArticle {
        title: Some("T".repeat(120_000)),
        ..article("<p>body text</p>")
    };

    let result = convert(&article);
    assert_eq!(result.markdown().lines().filter(|l| *l == "---").count(), 2);
    assert_eq!(result.external_body(), "body text");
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

    let body = result.body();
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
    let endpoint = agent_search::endpoint(
        &dom_query::Document::from(html),
        &url::Url::parse("https://example.com/").unwrap(),
    )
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
        true,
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
        assert_eq!(result.external_body(), "# Heading");
        let reasons: Vec<_> = result.degradations().map(|item| item.reason).collect();
        assert_eq!(
            reasons,
            uncertain
                .then_some(DegradedReason::DecodeUncertain)
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            result.into_json().unwrap(),
            serde_json::json!({
                "url":"https://example.com", "markdown":"---\n---\n\n# Heading"
            })
        );
    }
}

fn reasons(result: &FetchResult) -> Vec<DegradedReason> {
    result.degradations().map(|item| item.reason).collect()
}

#[test]
fn only_pdf_text_that_looks_garbled_is_flagged_pdf_text_garbled() {
    let garbled = "\u{FFFD}".repeat(80);
    let ordinary =
        "An ordinary report extracted from a PDF, with enough words to pass eighty characters.";
    let url = || "https://example.com/a.pdf".to_owned();
    let plain = plain_text_result(&garbled, url(), false);
    let pdf = pdf_text_result(garbled, url(), None, None);
    assert_eq!(pdf.markdown(), plain.markdown());
    assert_eq!(reasons(&pdf), [DegradedReason::PdfTextGarbled]);
    assert!(reasons(&plain).is_empty());
    assert!(reasons(&pdf_text_result(ordinary.into(), url(), None, None)).is_empty());
}

fn non_html_results(text: &str) -> [FetchResult; 2] {
    [
        plain_text_result(text, "https://example.org".into(), false),
        pdf_text_result(text.into(), "https://example.org".into(), None, None),
    ]
}

#[test]
fn plain_text_and_pdf_bodies_are_never_flagged_access_wall() {
    for result in non_html_results("Just a moment... Sign in to continue") {
        assert!(reasons(&result).is_empty());
    }
}

#[test]
fn body_boundaries_survive_metadata_multibyte_text_and_literal_markers() {
    let page = convert(&ExtractedArticle {
        title: Some("資料".into()),
        ..article("<h1>題</h1><pre>猫\n---\n\n犬</pre>")
    });
    let body = "# 題\n\n```\n猫\n---\n\n犬\n```";
    assert_eq!(page.external_body(), body);
    assert_eq!(
        page.markdown(),
        format!("---\ntitle: \"資料\"\n---\n\n{body}")
    );
    for text in ["", "# 題\r\n猫"] {
        for page in non_html_results(text) {
            assert_eq!(page.external_body(), text.replace("\r\n", "\n"));
            assert_eq!(page.has_no_body(), text.is_empty());
        }
    }
}
