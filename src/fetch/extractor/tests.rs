mod reading_order;
mod structure;

use super::*;
use crate::fetch::to_fetch_result;
use crate::test_support::readable_article;

fn blog_html() -> String {
    readable_article(
        "Test Blog Post",
        "Understanding Rust Ownership",
        "By John Doe",
        "",
    )
}

#[test]
fn section_names_and_length_do_not_select_which_facts_survive() {
    let references =
        "<p>Smith, A. A longer description of another study and its findings.</p>".repeat(40);
    let source = format!(
        r#"<title>Archive guide</title><main>
            <section id="abstract"><h2>Abstract</h2><p>Retries are possible.</p></section>
            <section id="references"><h2>References</h2>{references}</section>
            <section id="default-behaviors-of-extraction"><h2>Default behavior</h2>
            <p>Extracting twice overwrites files without asking.</p></section></main>"#
    );
    let url = "https://example.org/guide";
    let article = extract_article(&source, url, false);
    let page = to_fetch_result(&article, None, url.into(), false, true);
    let (before, after) = page.external_body().split_once("References").unwrap();
    assert!(before.contains("Retries are possible."));
    assert_eq!(after.matches("Smith, A.").count(), 40);
    assert!(after.contains("overwrites files without asking."));
}

#[test]
fn document_links_use_the_declared_base_without_rewriting_the_source_version() {
    let source = r##"<base href="/v2/"><main><p>Read <a href="manual">the manual</a>
            <a href="#step">here</a>.</p><aside><a href="../v1/guide">Older version</a></aside>
            <aside class="sidebar related"><p>Important condition</p></aside><img src="chart.png"><a href="https://EXAMPLE.org/%7e">original</a></main>"##;
    let url = "https://example.org/other/page";
    let article = extract_article(source, url, false);
    let page = to_fetch_result(&article, None, url.into(), false, true);
    for expected in [
        "Important condition",
        "[the manual](https://example.org/v2/manual)",
        "[here](#step)",
        "[Older version](https://example.org/v1/guide)",
        "![](https://example.org/v2/chart.png)",
        "[original](https://EXAMPLE.org/%7e)",
    ] {
        assert!(page.external_body().contains(expected), "{expected}");
    }
}

#[test]
fn main_takes_priority_over_article_and_keeps_inline_notes() {
    let url = "https://example.com";
    let source = "<header>Menu</header><main><h1>Guide</h1><nav>Contents</nav><article><p>Terms</p></article><aside>Exception</aside></main><footer>Footer</footer>";
    let article = extract_article(source, url, false);
    let page = to_fetch_result(&article, None, url.into(), false, true);
    assert_eq!(page.external_body(), "# Guide\n\nTerms\n\nException");
}

#[test]
fn ambiguous_sections_keep_all_entries_in_document_order() {
    for tag in ["main", "article"] {
        let source = format!("<p>Index</p><{tag}>One</{tag}><{tag}>Two</{tag}>");
        let url = "https://example.com";
        let article = extract_article(&source, url, false);
        let page = to_fetch_result(&article, None, url.into(), false, true);
        assert_eq!(page.external_body(), "Index\n\nOne\n\nTwo");
    }
}

#[test]
fn extracts_article_content() {
    let result = extract_article(&blog_html(), "https://example.com", false);

    assert_eq!(result.extraction, Extraction::Document);
    assert_eq!(result.title.as_deref(), Some("Test Blog Post"));
    assert_eq!(result.byline.as_deref(), Some("By John Doe"));
    assert!(
        result.content_html().contains("ownership system"),
        "{}",
        result.content_html()
    );
    for chrome in ["<nav>", "Navigation links", "Site footer"] {
        assert!(
            !result.content_html().contains(chrome),
            "{chrome} in {}",
            result.content_html()
        );
    }
}

#[test]
fn minimal_documents_keep_their_body_with_and_without_titles() {
    for head in ["", "<head><title>Minimal Page</title></head>"] {
        let html = format!("<html>{head}<body><p>hi</p></body></html>");
        let result = extract_article(&html, "https://example.com", false);
        assert_eq!(result.extraction, Extraction::Document);
        assert!(result.content_html().contains("hi"));
        if !head.is_empty() {
            assert_eq!(result.title.as_deref(), Some("Minimal Page"));
        }
    }
}

#[test]
fn empty_and_script_only_pages_never_yield_a_body() {
    for source in ["", "<script>SCRIPTMARKER</script>"] {
        let url = "https://example.com";
        let article = extract_article(source, url, false);
        let page = to_fetch_result(&article, None, url.into(), false, true);
        assert!(page.has_no_body());
        assert_eq!(page.external_body(), "");
    }
}

#[test]
fn raw_requests_use_the_full_document() {
    let url = "https://example.com";
    let article = extract_article(&blog_html(), url, true);
    let page = to_fetch_result(&article, None, url.into(), false, true);
    assert_eq!(article.extraction, Extraction::RawRequested);
    assert!(page.external_body().starts_with("Site navigation"));
    assert!(page.external_body().ends_with("Site footer"));
    assert_eq!((article.byline, article.published_time), (None, None));
}
