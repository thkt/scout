use super::*;

#[test]
fn syntax_highlighting_does_not_hide_code_comments() {
    let intro = "The following configuration controls the cache and build process. ".repeat(15);
    let html = format!(
        r#"<article><p>{intro}</p><pre><div><span class="token comment"># Cache files</span></div><div><span>  path: data</span></div></pre><pre><code><span class="token comment"># Next example</span></code></pre></article>"#
    );
    let result = extract_article(&html, "https://example.com", false);
    assert!(result.content_html().contains("# Next example"));
    assert_eq!(result.extraction, Extraction::Document);
    assert!(
        result.content_html().contains("# Cache files"),
        "{}",
        result.content_html()
    );
}

#[test]
fn disclosure_headings_identify_the_operation_even_with_header_styling() {
    let explanation =
        "A detailed explanation of this operation and its input parameters. ".repeat(15);
    let html = format!(
        r#"<main><article><details open><summary><section><h4 class="code-header">Function signature</h4><h4 hidden>Hidden operation</h4></section></summary><p>{explanation}</p></details></article></main>"#
    );
    let result = extract_article(&html, "https://example.com", false);
    assert_eq!(result.extraction, Extraction::Document);
    assert!(result.content_html().contains("Function signature"));
    assert!(!result.content_html().contains("Hidden operation"));
}

#[test]
fn main_introduction_before_the_sidebar_keeps_its_definition() {
    let body =
        "<p>Use this function with a sequence of values to obtain a sorted result.</p>".repeat(12);
    let html = format!(
        r#"<main><div class="layout-header"><span></span><h1>Sorted copy</h1>
            <section><p>Returns a copy without altering the <a href="/input">original</a>.</p></section></div>
            <aside><nav>Other methods</nav></aside><div><h2>Syntax</h2>{body}</div></main>"#
    );
    let article = extract_article(&html, "https://example.org/", false);
    let content = article.content_html();
    let (intro, _) = content.split_once("Syntax").unwrap();
    assert!(intro.contains("Returns a copy"));
    assert!(intro.contains("https://example.org/input"));
    assert!(!intro.contains("Other methods"));
}

#[test]
fn nested_headings_with_permalinks_stay_with_their_explanation() {
    let body =
        "<p>Use this function with a sequence of values to obtain a sorted result.</p>".repeat(12);
    let html = format!(
        r##"<main><div><div>{body}
            <div><h4 id="limit"><code>limit</code> option</h4><a href="#limit">Section titled limit option</a></div>
            <p>Maximum number of items.</p></div></div></main>"##
    );
    let article = extract_article(&html, "https://example.org/", false);
    let content = article.content_html();
    let (before, _) = content.split_once("Maximum number").unwrap();
    assert!(before.contains("<h4"));
    assert!(before.contains("<code>limit</code>"));
}

#[test]
fn linked_headings_do_not_hide_nested_disclosure_bodies() {
    let intro =
        "A detailed explanation of this collection and its associated operations. ".repeat(15);
    let html = format!(
        r#"<article><p>{intro}</p><details open><summary>Operations</summary><div><details open><summary><h4 class="api-header">fn <a href="/api">convert_to_longer_representation</a>()</h4></summary><p>Returns a copy.</p></details></div></details></article>"#
    );
    let result = extract_article(&html, "https://example.com", false);
    assert!(result.content_html().contains("Returns a copy."));
    assert!(
        result
            .content_html()
            .contains("convert_to_longer_representation")
    );
}

#[test]
fn inline_asides_keep_notes_examples_and_footnotes_in_reading_order() {
    let html = readable_article(
        "Guide",
        "Syntax",
        "Editor",
        &format!(
            r#"
            <p>{}</p><div id="http-headers"><section><h2>Rules</h2><p>First rule.</p>
            <aside><p>Exception to the rule.</p></aside>
            <aside><pre><code>render("sample")</code></pre></aside>
            <aside role="doc-footnote"><a href="/proof">Supporting reference</a></aside>
            <p>Second rule.</p></section></div>"#,
            "Another paragraph in the body. ".repeat(20)
        ),
    );
    let article = extract_article(&html, "https://example.org/guide", false);
    assert_eq!(article.extraction, Extraction::Document);
    let content = article.content_html();
    let mut rest = content.as_str();
    for text in [
        "First rule.",
        "Exception to the rule.",
        "render(\"sample\")",
        "Supporting reference",
        "Second rule.",
    ] {
        assert_eq!(article.content_html().matches(text).count(), 1, "{text}");
        rest = rest.split_once(text).unwrap().1;
    }
    assert!(article.content_html().contains("https://example.org/proof"));
}

#[test]
fn only_repeated_sidebar_indexes_are_omitted() {
    let url = "https://example.org/guide";
    let links = r##"<li><a href="#one">One</a></li><li><a href="#two">Two</a></li>"##;
    let source = format!(
        r#"<main><h2 id="one">One</h2><p>First rule</p>
            <h2 id="two">Two</h2><aside><p>Exception</p><div>目次</div>
            <div><ol>{links}</ol></div></aside></main>"#
    );
    let render = |html: &str, raw| {
        let article = extract_article(html, url, raw);
        to_fetch_result(&article, None, url.into(), false, true)
    };
    let page = render(&source, false);
    assert_eq!(page.external_body().matches("One").count(), 1);
    assert!(page.external_body().contains("Exception"));
    assert!(!page.external_body().contains("目次"));
    assert!(
        render(&source, true)
            .external_body()
            .contains("[One](#one)")
    );
    for other in [
        source.replace("Two</a>", "Additional rule</a>"),
        source.replace("#two", "#missing"),
        source.replace("#two", "https://example.org/#two"),
        source.replace("<a href", "<a title='Details' href"),
        source.replace("Two</a>", "<em>Two</em></a>"),
        source.replace("<div><ol>", "<div>Important<ol>"),
        source.replace(r##"<li><a href="#two">Two</a></li>"##, ""),
        source.replace("</li>", " condition</li>"),
        source.replace("aside>", "section>"),
        source.replace("目次", "Related"),
        source.replace("Two</h2>", "Other</h2>"),
        source.replace("<ol>", "<ol><li><img src='diagram.png'></li>"),
    ] {
        assert!(
            render(&other, false)
                .external_body()
                .contains("[One](#one)"),
            "{other}"
        );
    }
}

#[test]
fn nested_index_with_an_adjacent_label_keeps_the_original_headings() {
    let url = "https://example.org/guide";
    let html = r##"<article><aside><span>Table of contents</span>
            <ul><li><a href="#a">A</a><ul><li><a href="#b">B</a></li></ul></li></ul>
            </aside><h2 id="a">A</h2><h3 id="b">B</h3></article>"##;
    let article = extract_article(html, url, false);
    let page = to_fetch_result(&article, None, url.into(), false, true);
    assert_eq!(page.external_body(), "## A\n\n### B");
}

#[test]
fn visible_asides_stay_in_the_body() {
    let html = readable_article(
        "Guide",
        "Syntax",
        "Editor",
        r#"
            <aside><nav><p>Table of contents</p><a href="/one">Jump to rule</a></nav></aside>
            <aside role="navigation"><p>Other guides</p></aside>
            <aside role="doc-toc"><p>Page index</p></aside>
            <aside aria-label="feedback"><p>Send feedback</p></aside>
            <aside hidden><p>Hidden hint</p></aside>
            <p>Visible rule.</p>"#,
    );
    let article = extract_article(&html, "https://example.org/guide", false);
    assert!(article.content_html().contains("Visible rule."));
    assert!(!article.content_html().contains("Hidden hint"));
    assert!(!article.content_html().contains("Table of contents"));
    assert!(!article.content_html().contains("Jump to rule"));
    for text in ["Other guides", "Page index", "Send feedback"] {
        assert!(article.content_html().contains(text), "{text}");
    }
}
