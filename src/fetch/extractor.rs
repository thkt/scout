use dom_query::{Document, NodeId, NodeRef};
use serde::Serialize;
use url::Url;

use super::converter::{html, structured};

mod byline;
mod toc;

pub(super) struct ExtractedArticle {
    pub(super) title: Option<String>,
    pub(super) byline: Option<String>,
    pub(super) published_time: Option<String>,
    pub(super) body: ArticleBody,
    pub(super) extraction: Extraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Extraction {
    PlainText,
    PdfText,
    Document,
    JsonLd,
    GithubBlob,
    GithubIssue,
    #[serde(rename = "raw")]
    EmptyMain,
    #[serde(rename = "raw")]
    RawRequested,
}

pub(super) fn extract_document(
    document: Document,
    url: &Url,
    raw: bool,
    publication: &structured::Publication,
) -> ExtractedArticle {
    let title = html::document_title(&document);
    let empty = super::converter::empty_main(&document);
    if raw || empty {
        return ExtractedArticle {
            title,
            byline: None,
            published_time: None,
            body: if raw {
                ArticleBody::whole(document)
            } else {
                ArticleBody::select(document)
            },
            extraction: if empty {
                Extraction::EmptyMain
            } else {
                Extraction::RawRequested
            },
        };
    }
    let byline = publication
        .author
        .clone()
        .or_else(|| byline::article_signature(&document));

    document.select("nav").remove();
    let base = super::document_base(&document, url);
    let base = base.as_ref().unwrap_or(url);
    let body = ArticleBody::select(document);
    let area = body.reading_area();
    area.normalize();
    let mut links = Vec::new();
    let mut indexes = Vec::new();
    for node in area.descendants_it() {
        let Some(name) = node.qual_name_ref() else {
            continue;
        };
        match name.local.as_ref() {
            "ol" | "ul" => indexes.extend(toc::sidebar_index(node)),
            "a" => links.push((node, "href")),
            "img" => links.push((node, "src")),
            _ => {}
        }
    }
    toc::remove_repeated_indexes(area, indexes);
    for (node, attr) in links {
        if let Some(value) = node.attr(attr)
            && !value.starts_with('#')
            && !value.is_empty()
            && Url::parse(&value).is_err()
            && let Ok(target) = base.join(&value)
            && matches!(target.scheme(), "http" | "https")
        {
            node.set_attr(attr, target.as_str());
        }
    }
    ExtractedArticle {
        title,
        byline,
        published_time: publication.date.clone(),
        body,
        extraction: Extraction::Document,
    }
}

#[cfg(test)]
pub(super) fn extract_article(html: &str, url: &str, raw: bool) -> ExtractedArticle {
    let doc = html::parse(html);
    let url = Url::parse(url).unwrap();
    let publication = structured::publication(&doc, &url);
    extract_document(doc, &url, raw, &publication)
}

pub(super) struct ArticleBody {
    document: Document,
    area: NodeId,
}

impl ArticleBody {
    pub(super) fn whole(document: Document) -> Self {
        Self {
            area: document.root().id,
            document,
        }
    }

    pub(super) fn select(document: Document) -> Self {
        for selector in ["main, [role=main i]", "article"] {
            match document.select(selector).nodes() {
                [node] => {
                    return Self {
                        area: node.id,
                        document,
                    };
                }
                [] => continue,
                _ => break,
            }
        }
        Self::whole(document)
    }

    pub(super) fn reading_area(&self) -> NodeRef<'_> {
        self.document
            .tree
            .get(&self.area)
            .expect("selected reading area")
    }
}

impl ExtractedArticle {
    pub(super) fn document(&self) -> &Document {
        &self.body.document
    }

    pub(super) fn content(&self) -> NodeRef<'_> {
        if matches!(
            self.extraction,
            Extraction::RawRequested | Extraction::EmptyMain
        ) {
            self.document().root()
        } else {
            self.body.reading_area()
        }
    }

    #[cfg(test)]
    fn content_html(&self) -> String {
        self.content().html().to_string()
    }
}

#[cfg(test)]
mod tests {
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
        let body = "<p>Use this function with a sequence of values to obtain a sorted result.</p>"
            .repeat(12);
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
        let body = "<p>Use this function with a sequence of values to obtain a sorted result.</p>"
            .repeat(12);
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
    fn source_fidelity_keeps_visible_terms_in_document_order() {
        let url = "https://example.org/terms";
        let html = r#"<nav>対象は国内のみ。</nav><main><p>Refunds available.</p>
            <section class="related"><h2>Exceptions</h2><a href="/terms">No refunds after 30 days.</a></section>
            <div class="related"><div class="card"><p>送料は除く。</p><a href="/more">Details</a></div></div>
            </main><footer>Updated 2026-12-13</footer>"#;
        for raw in [false, true] {
            let article = extract_article(html, url, raw);
            let page = to_fetch_result(&article, None, url.into(), false, true);
            let mut rest = page.external_body();
            assert_eq!(rest.starts_with("対象は国内のみ。"), raw);
            assert_eq!(rest.ends_with("Updated 2026-12-13"), raw);
            for text in [
                "Refunds available.",
                "Exceptions",
                "No refunds after 30 days.",
                "送料は除く。",
                "Details",
            ] {
                assert_eq!(
                    page.external_body().matches(text).count(),
                    1,
                    "{text}: {rest}"
                );
                rest = rest.split_once(text).unwrap().1;
            }
        }
    }

    #[test]
    fn inline_faq_preserves_disclosures_in_a_long_article() {
        let body =
            "<p>The service closes in March. Existing subscriptions will expire.</p>".repeat(12);
        let html = format!(
            r#"<main>{body}<section class="related FAQ"><details><summary>What about refunds?</summary>
            <p>Annual plans qualify.</p></details></section>
            <section class="related"><h2>Related articles</h2><a href="/news">Latest news</a></section></main>"#
        );
        let article = extract_article(&html, "https://example.org/news", false);
        let text = article.document().root().text();
        assert!(text.contains("What about refunds?"));
        assert!(text.contains("Annual plans qualify."));
        assert!(text.contains("Latest news"));
    }

    #[test]
    fn inline_faq_keeps_answers_and_related_links_but_omits_the_index() {
        let html = readable_article(
            "Service update",
            "Closing dates",
            "Editor",
            r##"<p>Before the questions.</p>
            <div id="related-faq">
              <h2>Exceptions</h2>
              <dl class="related-faq__list">
                <dt id="related-faq_01"><span class="related-faq__q">What stays available?</span></dt>
                <dt class="related-faq__a">The <a href="/archive">archive</a> remains open.</dt>
                <dt class="related-faq__q">Until when?</dt>
                <dd class="related-faq__a">Until December.</dd>
              </dl>
              <nav class="related-faq"><a href="#related-faq_01">Question index</a></nav>
              <div class="related"><a href="/other">Related stories</a></div>
            </div>
            <p>After the questions.</p>
            <aside class="related-faq"><a href="/more">More FAQs</a></aside>"##,
        );
        let url = "https://example.org/news";
        let article = extract_article(&html, url, false);
        let page = to_fetch_result(&article, None, url.into(), false, true);
        let body = page.external_body();
        let mut rest = body;
        for text in [
            "Before the questions.",
            "Exceptions",
            "What stays available?",
            "[archive](https://example.org/archive) remains open.",
            "Until when?",
            "Until December.",
            "After the questions.",
        ] {
            assert_eq!(body.matches(text).count(), 1, "{text}: {body}");
            rest = rest.split_once(text).unwrap().1;
        }
        assert!(!body.contains("Question index"));
        for text in ["Related stories", "More FAQs"] {
            assert!(body.contains(text), "{body}");
        }
    }

    #[test]
    fn definition_keeps_linked_changes_between_paragraphs() {
        let explanation = "<p>This operation waits for completion and returns the result of the task when it finishes.</p>".repeat(8);
        let html = format!(
            r#"<main><dl><dt>wait</dt><dd>{explanation}
            <div><p>Before the change.</p></div>
            <div><p>Since 2.0, raises <a href="/new">TimeoutError</a> instead of <a href="/old">LegacyTimeoutError</a>.</p></div>
            <div><p>Note</p><p>Catch <a href="/new">TimeoutError</a> only outside
            the <a href="/scope">timeout scope</a>.</p></div>
            <div><p>After the change.</p></div>
        </dd></dl></main>"#
        );
        let article = extract_article(&html, "https://example.org/docs/", false);
        let content = article.content_html();
        let (_, changes) = content.split_once("Before the change.").unwrap();
        let (changes, _) = changes.split_once("After the change.").unwrap();
        assert!(changes.contains("Since 2.0"));
        assert!(changes.contains("only outside"));
        assert!(changes.contains("https://example.org/scope"));
        assert!(changes.contains("https://example.org/new"));
        assert!(changes.contains("https://example.org/old"));
    }

    #[test]
    fn indexed_body_keeps_notices_and_revision_links_in_source_order() {
        let paragraphs = "<p>This manual describes how to configure the application, select the right options, and verify the result.</p>".repeat(40);
        let html = format!(
            r#"<nav>Outside navigation</nav>
            <main data-pagefind-body>
              <nav>Breadcrumbs</nav>
              <div><p>Translation may be stale. <a href="/original">Read the original</a></p></div>
              <div class="content"><h1>Manual</h1>{paragraphs}
                <div class="page-meta">Updated June 8 <a href="/history">Review the changes to the deployment instructions in this revision</a></div>
              </div>
            </main><footer>Site footer</footer>"#
        );
        let result = extract_article(&html, "https://example.org/guide/", false);
        let body = &result.content_html();
        assert_eq!(result.extraction, Extraction::Document);
        let start = body.find("This manual").unwrap();
        let end = body.rfind("This manual").unwrap();
        assert!(
            body[..start].contains("Translation may be stale"),
            "{}",
            &body[..start]
        );
        assert!(body[..start].contains("https://example.org/original"));
        assert!(body[end..].contains("Updated June 8"));
        assert!(body[end..].contains("https://example.org/history"));
        assert_eq!(body.matches("This manual").count(), 40);
        for text in ["Outside navigation", "Breadcrumbs", "Site footer"] {
            assert!(!body.contains(text));
        }
    }

    #[test]
    fn a_long_options_section_does_not_replace_the_other_sections_of_a_manual() {
        let options = "<p>Configure the remote repository and the local branch with this argument, then confirm the selected operation.</p>".repeat(10);
        for area in ["main", "div data-pagefind-body"] {
            let end = area.split_whitespace().next().unwrap();
            let html = format!(
                "<nav>Navigation</nav><{area}><div><h2>Commands</h2><div><p>Instructions for resolving conflicts and keeping the local changes in the working directory.</p></div></div><div><h2>Options</h2><div>{options}</div></div></{end}>"
            );
            let result = extract_article(&html, "https://example.com", false);
            assert!(
                result.content_html().contains("resolving conflicts"),
                "{area}"
            );
            assert!(result.content_html().contains("Configure the remote"));
            assert!(!result.content_html().contains("Navigation"));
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
}
