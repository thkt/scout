use std::borrow::Cow;

use super::Extraction;
use super::html::xhtml::close_self_closed_raw_text_tags;
use super::test_helpers::{assert_bodies, convert};
use crate::fetch::extractor::extract_article;

#[test]
fn rendered_body_keeps_visible_siblings_of_suppressed_nodes() {
    assert_bodies(&[
        (
            "<div><p>Visible text</p>\
         <script>var scriptSecret = 'do-not-show';</script>\
         <style>.hiddenStyleRule { color: red; }</style></div>",
            "Visible text",
        ),
        (
            "<div><p>Visible text</p>\
         <noscript>noscript fallback content</noscript>\
         <textarea>textarea leaked content</textarea>\
         <iframe><p>iframe fallback content</p></iframe>\
         <svg><title>svg title content</title><desc>svg desc content</desc></svg>\
         </div>",
            "Visible text",
        ),
        (
            "<div><p>Before script</p><script src=\"app.js\" />\
         <p>After script</p><iframe src=\"embed.html\"/>\
         <p>After iframe</p></div>",
            "Before script\n\nAfter script\n\nAfter iframe",
        ),
        (
            "<div><p>before <desc>html desc content</desc> after</p>\
         <svg><desc>svg desc content</desc></svg></div>",
            "before html desc content after",
        ),
        (
            "<div><p>Visible text</p>\
         <script>document.write('<script src=\"x\" />'); var leaked = 'nestedSecret';</script>\
         </div>",
            "Visible text",
        ),
        (
            "<div><p>Before</p><template id=\"t\"/><p>After template</p></div>",
            "Before\n\nAfter template",
        ),
    ]);
}

#[test]
fn raw_extraction_end_to_end_does_not_leak_script_content_into_the_body() {
    let html = "<html><head><!-- <title>draft</title> --><title data-label='>'>Page</title></head><body>\
         <p>Visible text</p>\
         <script>var rawPathSecret = 'do-not-show';</script>\
         </body></html>";
    let raw_article = extract_article(html, "https://example.com", true);

    assert_eq!(
        convert(&raw_article).markdown(),
        "---\ntitle: \"Page\"\n---\n\nVisible text"
    );
}

#[test]
fn self_closed_tag_rewrite_respects_name_boundaries_and_quoted_attributes() {
    for (html, expected) in [
        (
            "猫<STYLE/>犬<script q='>'/>末",
            "猫<STYLE></style>犬<script q='>'></script>末",
        ),
        (
            "<style>猫</styleX><script/></sTyLe>犬<title/>",
            "<style>猫</styleX><script/></sTyLe>犬<title></title>",
        ),
        (
            "<title/><style>猫</script><iframe/>",
            "<title></title><style>猫</script><iframe/>",
        ),
        (
            r#"<script data-x="a>b" />x"#,
            r#"<script data-x="a>b" ></script>x"#,
        ),
    ] {
        let rewritten = close_self_closed_raw_text_tags(html);
        assert!(matches!(rewritten, Cow::Owned(_)), "{html}");
        assert_eq!(rewritten, expected, "{html}");
    }
    for html in [
        "猫<script>inner<style/></script>犬<style title='>",
        r#"<scriptlet a="b" />x"#,
        "<script>var a = 1;</script>x",
    ] {
        assert!(
            matches!(close_self_closed_raw_text_tags(html), Cow::Borrowed(s) if s == html),
            "{html}"
        );
    }
}

#[test]
fn script_content_is_dropped_when_readability_falls_back_to_raw_html() {
    let html = "<script>SCRIPTMARKER</script>";
    let article = extract_article(html, "https://example.com", false);
    assert_eq!(
        article.extraction,
        Extraction::RawFallback,
        "fixture must take the fallback for this test to cover that path"
    );

    assert_eq!(convert(&article).markdown(), "---\n---\n\n");
}

#[test]
fn hidden_subtrees_are_absent_from_markdown_and_page_diagnostics() {
    for attr in [
        "hidden",
        "aria-hidden='TRUE'",
        "style='display: none !important'",
        "style='VISIBILITY:hidden'",
        "style='opacity: 0'",
        "style='content-visibility:hidden'",
    ] {
        let html = format!(
            "<div {attr}><p>Access denied</p><img src='/figure.png'></div><p aria-hidden='false' style='opacity:0.1'>Visible</p>"
        );
        for raw in [true, false] {
            let page = convert(&extract_article(&html, "https://example.org/", raw));
            assert!(page.markdown().contains("Visible"));
            assert!(!page.markdown().contains("Access denied"), "{attr}");
            assert!(!page.text_in_images && !page.access_wall);
        }
    }
}
