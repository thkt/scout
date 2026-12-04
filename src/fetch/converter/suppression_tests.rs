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
    let raw_article = super::super::extractor::extract_article(html, "https://example.com", true);

    assert_eq!(
        convert(&raw_article).markdown(),
        "---\ntitle: \"Page\"\n---\n\nVisible text"
    );
}

#[test]
fn self_closed_tag_rewrite_respects_name_boundaries_and_quoted_attributes() {
    let rewritten = close_self_closed_raw_text_tags("猫<STYLE/>犬<script q='>'/>末");
    assert!(matches!(rewritten, Cow::Owned(_)));
    assert_eq!(rewritten, "猫<STYLE></style>犬<script q='>'></script>末");
    assert_eq!(
        close_self_closed_raw_text_tags("<style>猫</styleX><script/></sTyLe>犬<title/>"),
        "<style>猫</styleX><script/></sTyLe>犬<title></title>"
    );
    assert_eq!(
        close_self_closed_raw_text_tags("<title/><style>猫</script><iframe/>"),
        "<title></title><style>猫</script><iframe/>"
    );
    let untouched = "猫<script>inner<style/></script>犬<style title='>";
    assert!(
        matches!(close_self_closed_raw_text_tags(untouched), Cow::Borrowed(s) if s == untouched)
    );
    assert_eq!(
        close_self_closed_raw_text_tags("<scriptlet a=\"b\" />x"),
        "<scriptlet a=\"b\" />x",
        "a longer tag name starting with a target name must not be rewritten"
    );
    assert_eq!(
        close_self_closed_raw_text_tags("<script data-x=\"a>b\" />x"),
        "<script data-x=\"a>b\" ></script>x",
        "a > inside a quoted attribute value must not end the start tag"
    );
    assert_eq!(
        close_self_closed_raw_text_tags("<script>var a = 1;</script>x"),
        "<script>var a = 1;</script>x",
        "an ordinarily closed tag must pass through unchanged"
    );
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
