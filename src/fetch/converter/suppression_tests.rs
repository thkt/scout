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
        ("<main><video src='clip.mp4'></video></main>", false),
    ] {
        let html = format!("{content}<footer>Site information</footer>");
        for raw in [false, true] {
            let page = convert(&extract_article(&html, "https://example.org", raw));
            assert_eq!(page.has_no_body(), empty, "{html} raw={raw}");
        }
    }
}

#[test]
fn extracted_body_keeps_code_and_links_without_page_chrome() {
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
    assert_eq!(article.extraction, Extraction::Readability);
    let page = convert(&article);
    let text = page.markdown();
    assert!(text.contains("if a < b:\n    print(\"&\")"), "{text}");
    assert!(text.contains("[reference manual](https://example.org/docs/manual)"));
    for excluded in ["Other pages", "Not published", "Contact us"] {
        assert!(!text.contains(excluded));
    }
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
    assert_eq!(article.extraction, Extraction::Readability);
    let page = convert(&article);
    assert!(
        page.markdown().ends_with("1\\. item\n\n\\&lt;"),
        "{}",
        page.markdown()
    );
}

#[test]
fn raw_and_failed_extraction_convert_the_whole_visible_page() {
    let html = r#"<title>Guide</title><nav>Index</nav><p hidden>Draft</p><article><p>Body</p></article><footer>Credits</footer>"#;
    for (raw, url, expected) in [
        (true, "https://example.org/", Extraction::RawRequested),
        (false, "/relative", Extraction::RawFallback),
    ] {
        let article = extract_article(html, url, raw);
        assert_eq!(article.extraction, expected);
        assert_eq!(
            convert(&article).markdown(),
            "---\ntitle: \"Guide\"\n---\n\nIndex\n\nBody\n\nCredits"
        );
    }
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
