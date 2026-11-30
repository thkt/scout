use super::Extraction;
use super::html::xhtml::close_self_closed_raw_text_tags;
use super::test_helpers::{assert_bodies, convert};
use crate::fetch::extractor::extract_article;

/// [T-FC084] [T-FC085] [T-FC089] [T-FC091] [T-FC092] [T-FC111]
/// Compare the whole body, including visible siblings, HTML desc and text after XHTML tags.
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

/// [T-FC086] Raw extraction bypasses Readability cleanup; suppression must
/// still hold through the real extraction-to-conversion seam.
#[test]
fn raw_extraction_end_to_end_does_not_leak_script_content_into_the_body() {
    let html = "<html><head><title>Page</title></head><body>\
         <p>Visible text</p>\
         <script>var rawPathSecret = 'do-not-show';</script>\
         </body></html>";
    let raw_article = super::super::extractor::extract_raw(html);

    assert_eq!(
        convert(&raw_article).markdown(),
        "---\ntitle: \"Page\"\n---\n\nVisible text"
    );
}

/// [T-FC090] Tag-name prefixes and quoted `>` must not confuse the byte scan;
/// ordinary closing tags must not receive another end tag.
#[test]
fn self_closed_tag_rewrite_respects_name_boundaries_and_quoted_attributes() {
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

/// [T-FC097] Hidden-source suppression must hold through Readability's raw
/// fallback, not only hand-built converter fixtures.
#[test]
fn readability_failure_path_still_drops_script_content() {
    let html = "<script>SCRIPTMARKER</script>";
    let article = extract_article(html, "https://example.com");
    assert_eq!(
        article.extraction,
        Extraction::RawFallback,
        "fixture must take the fallback for this test to cover that path"
    );

    assert_eq!(convert(&article).markdown(), "---\n---\n\n");
}
