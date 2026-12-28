use std::borrow::Cow;

use super::Extraction;
use super::html::xhtml::close_self_closed_raw_text_tags;
use super::test_helpers::{assert_bodies, convert};
use crate::envelope::DegradedReason;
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
            assert!(!page.text_in_images && page.access_wall == super::WallSignal::None);
        }
    }
}

#[test]
fn main_content_is_checked_after_removing_hidden_elements() {
    for (content, empty) in [
        (
            "<main><!-- placeholder --><script>load()</script></main>",
            true,
        ),
        (
            "<div role='MAIN'><div aria-hidden='true'>hidden</div></div>",
            true,
        ),
        (
            "<main><img width='1' height='1' src='pixel.gif'></main>",
            true,
        ),
        ("<main>\u{200d}</main>", true),
        ("<p>No landmark</p>", false),
        ("<main hidden></main><article>Article</article>", false),
        ("<main></main><div role='main'>猫</div>", false),
        ("<main><img src='diagram.png'></main>", false),
    ] {
        let html = format!("{content}<footer>Site information</footer>");
        for raw in [false, true] {
            let article = extract_article(&html, "https://example.org", raw);
            assert_eq!(
                article.extraction == Extraction::EmptyMain,
                empty,
                "{html} raw={raw}"
            );
            let page = convert(&article);
            assert_eq!(page.has_no_body(), empty, "{html} raw={raw}");
        }
    }
}

#[test]
fn source_fidelity_video_keeps_footer_but_warns_about_missing_text() {
    let html = "<main><video src='clip.mp4'></video></main><footer>Site information</footer>";
    for raw in [false, true] {
        let page = convert(&extract_article(html, "https://example.org", raw));
        assert!(page.has_no_body());
        assert!(page.markdown().contains("Site information"));
        assert!(
            page.degradations()
                .any(|rule| rule.reason == DegradedReason::EmptyMain)
        );
    }
}

#[test]
fn extracted_body_keeps_code_links_and_visible_page_text() {
    let prose =
        "<p>A guide to using this command with the sample configuration and expected output.</p>"
            .repeat(12);
    let html = format!(
        r#"<head><title>Usage guide</title></head><body><nav>Other pages</nav>
        <article><h1>Usage guide</h1>{prose}
        <pre><code>if a &lt; b:<br>    print(&quot;&amp;&quot;)</code></pre>
        <p>See the <a href="./manual">reference manual</a> for the complete list.</p>
        <p hidden>Not published</p></article><footer>Contact us</footer></body>"#
    );
    let article = extract_article(&html, "https://example.org/docs/start", false);
    assert_eq!(article.extraction, Extraction::Document);
    let page = convert(&article);
    let text = page.markdown();
    assert!(text.contains("if a < b:\n    print(\"&\")"), "{text}");
    assert!(text.contains("[reference manual](https://example.org/docs/manual)"));
    assert!(!text.contains("Other pages"));
    assert!(!text.contains("Contact us"));
    assert!(!text.contains("Not published"));
}

#[test]
fn hidden_boundaries_do_not_turn_literal_text_into_markdown() {
    let prose =
        "<p>A guide to working with complex information and other interesting concepts.</p>"
            .repeat(15);
    let html = format!(
        r#"<article>{prose}<p>1<span hidden>x</span>. item</p><p>&amp;<span hidden>!</span>lt;</p></article>"#
    );
    let article = extract_article(&html, "https://example.org/", false);
    assert_eq!(article.extraction, Extraction::Document);
    let page = convert(&article);
    assert!(
        page.markdown().ends_with("1\\. item\n\n\\&lt;"),
        "{}",
        page.markdown()
    );
}

#[test]
fn raw_conversion_keeps_navigation_while_omitting_hidden_text() {
    let html = r#"<title>Guide</title><nav>Index</nav><p hidden>Draft</p><article><p>Body</p></article><footer>Credits</footer>"#;
    let article = extract_article(html, "https://example.org/", true);
    assert_eq!(
        convert(&article).markdown(),
        "---\ntitle: \"Guide\"\n---\n\nIndex\n\nBody\n\nCredits"
    );
}

#[test]
fn mathml_does_not_append_alternative_notation_to_a_visible_expression() {
    assert_bodies(&[
        (
            "Across <math><semantics><mn>12</mn><annotation encoding='application/x-tex'>12</annotation></semantics></math> repositories.",
            "Across 12 repositories.",
        ),
        (
            "<math><semantics><mrow><mi>x</mi><mo>+</mo><mn>1</mn></mrow><annotation>other</annotation><annotation-xml><mn>99</mn></annotation-xml></semantics></math>",
            "x+1",
        ),
        (
            "<math><semantics><annotation>only</annotation><annotation-xml><mn>42</mn></annotation-xml></semantics></math>",
            "only42",
        ),
        (
            "<math><semantics><mrow></mrow><mn hidden>12</mn><annotation>fallback</annotation></semantics></math>",
            "fallback",
        ),
        (
            "<semantics><span>plain</span><annotation>-text</annotation></semantics>",
            "plain-text",
        ),
    ]);
}

#[test]
fn mathml_keeps_explicit_tex_for_structured_expressions() {
    assert_bodies(&[
        (
            r"Divide by <math><semantics><msqrt><msub><mi>d</mi><mi>k</mi></msub></msqrt><annotation encoding='application/x-tex'>\sqrt{d_{k}}</annotation></semantics></math>.",
            r"Divide by `\sqrt{d_{k}}`.",
        ),
        (
            r"<math><semantics><mrow><mover><mi>δ</mi><mo>^</mo></mover></mrow><annotation encoding='text/plain'>other</annotation><annotation encoding='application/x-tex'>\hat{\delta}</annotation></semantics></math>",
            r"`\hat{\delta}`",
        ),
        (
            "<math><semantics><mfrac><mn>1</mn><mn>2</mn></mfrac><annotation encoding='application/x-tex'>1/\n2</annotation></semantics></math>",
            "`1/ 2`",
        ),
        (
            "<math><semantics><msup><mi>x</mi><mn>2</mn></msup><annotation encoding='text/plain'>other</annotation><annotation encoding='application/x-tex'> </annotation></semantics></math>",
            "x2",
        ),
        (
            "<math><semantics><mn>12</mn><annotation-xml><msup><mi>x</mi><mn>2</mn></msup></annotation-xml><annotation encoding='application/x-tex'>twelve</annotation></semantics></math>",
            "12",
        ),
    ]);
}

#[test]
fn rendered_consent_dialog_preserves_only_the_app_background_boundary() {
    let source = r#"<div aria-hidden="true"><main><article>Documentation
        <span aria-hidden="true">Draft</span><p hidden>Secret</p>
        <p style="display:none">Private</p></article></main></div>
        <div aria-hidden="true">Unrelated</div>
        <aside><div role="dialog" aria-modal="true">Cookie preferences</div></aside>"#;
    let rendered = super::html::parse_page(source, true);
    assert_eq!(
        super::html::markdown(rendered.select("main").nodes()[0]),
        "Documentation"
    );
    assert!(!rendered.root().text().contains("Unrelated"));
    assert!(
        !super::html::parse(source)
            .root()
            .text()
            .contains("Documentation")
    );
    for other in [
        source.replace("Cookie preferences", "Sign in"),
        source.replace(
            "Cookie preferences",
            "Sign in<script>Cookie settings</script>",
        ),
        source.replace("Cookie preferences", "<span hidden>Cookie consent</span>"),
        source.replace("aria-modal", "data-modal"),
        source.replace("<aside>", "<aside hidden>"),
        source.replace("<aside>", "<aside><main>Another main</main>"),
        source.replace("<div aria-hidden", "<div style='display:none' aria-hidden"),
        source.replace("<div aria-hidden", "<div hidden aria-hidden"),
        source.replace("<main>", "<main aria-hidden='true'>"),
    ] {
        assert!(
            !super::html::parse_page(&other, true)
                .root()
                .text()
                .contains("Documentation"),
            "{other}"
        );
    }
}
