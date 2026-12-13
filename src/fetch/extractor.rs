use dom_query::Document;
use dom_smoothie::{Config, Extracted, Readability, ReadabilityError};
use tracing::warn;

use super::{
    RedactedLogUrl,
    converter::{html, structured},
};

mod byline;

pub(super) struct ExtractedArticle {
    pub(super) title: Option<String>,
    pub(super) byline: Option<String>,
    pub(super) published_time: Option<String>,
    pub(super) document: Document,
    pub(super) extraction: Extraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Extraction {
    Readability,
    JsonLd,
    GithubBlob,
    GithubIssue,
    EmptyMain,
    RawRequested,
    RawFallback,
}

pub(super) fn extract_article(html: &str, url: &str, raw: bool) -> ExtractedArticle {
    let original = |extraction| ExtractedArticle {
        title: None,
        byline: None,
        published_time: None,
        document: html::parse(html),
        extraction,
    };
    if raw {
        return original(Extraction::RawRequested);
    }
    let document = Document::from(html);
    super::converter::prepare_document(&document);
    if super::converter::empty_main(&document) {
        return original(Extraction::EmptyMain);
    }
    let article = url::Url::parse(url)
        .ok()
        .and_then(|url| structured::page_article(&document, &url));
    let publication = structured::publication(&document, article.as_ref());
    let byline = publication
        .author
        .or_else(|| byline::article_signature(&document));
    match extract_body(document, url) {
        Ok(article) => {
            let root = article.document.root();
            root.remove_children();
            root.append_child(&article.root);
            root.normalize();
            ExtractedArticle {
                title: (!article.metadata.title.is_empty()).then_some(article.metadata.title),
                document: article.document,
                byline,
                published_time: publication.date,
                extraction: Extraction::Readability,
            }
        }
        Err(e) => {
            warn!(url = %RedactedLogUrl(url), error = %e, "readability failed, using raw fallback");
            original(Extraction::RawFallback)
        }
    }
}

fn extract_body(document: Document, url: &str) -> Result<Extracted, ReadabilityError> {
    byline::suppress_guess(&document);
    let main = document.select("main, article, [role=main i], [data-pagefind-body]");
    let faq = main.select(
        ":is(div, section, dl, details):is([id*=faq i], [class*=faq i]):has(dt, summary):not(
             :is(nav, aside, [role=navigation i], [role=doc-toc i]) *
         )",
    );
    faq.select("nav, [role=navigation i], [role=doc-toc i]")
        .remove();
    faq.add_class("content");
    faq.select(":is(dt, dd, dt *, dd *, details *):is([id*=faq i], [class*=faq i])")
        .add_class("content");
    for links in main
        .select(
            "aside:is([id*=faq i], [class*=faq i]):has(> a),
             :is([id*=faq i], [class*=faq i]) > div.related:has(> a)",
        )
        .nodes()
    {
        if links
            .children_it(false)
            .all(|node| node.has_name("a") || node.text().trim().is_empty())
        {
            links.remove_from_parent();
        }
    }
    for child in document
        .select(
            "[data-pagefind-body] > div > :is(h1:first-child, p:only-child),
             :is(main, [role=main i], article):has(> div > h1) > div:has(> section > p, > h2:first-child) > :first-child",
        )
        .nodes()
    {
        child.unwrap_node();
    }
    document.select("[data-pagefind-body] > nav").remove();
    for line in document
        .select("[data-pagefind-body] > div:last-child")
        .nodes()
    {
        if line
            .children_it(false)
            .all(|node| node.is_text() || node.has_name("a"))
        {
            line.rename("p");
        }
    }
    for section in document
        .select("div:not([class], [role]) > section:only-child:has(> :is(h1,h2,h3,h4,h5,h6))")
        .nodes()
    {
        section.unwrap_node();
    }
    document
        .select(
            ":is(main, article, section, [role=main]) aside:not(
                [role=navigation], [role=doc-toc], [aria-label=feedback i], [data-pagefind-ignore],
                :is(nav, [role=navigation], [role=doc-toc]) aside,
                :has(nav, [role=navigation], [role=doc-toc])
            )",
        )
        .rename("section");
    document
        .select("summary :is(h1,h2,h3,h4,h5,h6)")
        .remove_attr("class");
    document
        .select(
            "details > div:has(> details), dd > div:has(> p),
             :is(main, article, [role=main i], [data-pagefind-body]) > div:has(> :is(h1,h2,h3,h4,h5,h6):first-child),
             div:has(> :is(h1,h2,h3,h4,h5,h6):first-child + a[href^='#']:last-child)",
        )
        .rename("section");
    let config = Config {
        keep_classes: true,
        disable_json_ld: true,
        ..Config::default()
    };
    Readability::with_document(document, Some(url), Some(config))?.extract()
}

#[cfg(test)]
impl ExtractedArticle {
    fn content_html(&self) -> String {
        self.document.root().html().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::to_fetch_result;
    use crate::test_support::{log_event, readable_article};

    fn blog_html() -> String {
        readable_article(
            "Test Blog Post",
            "Understanding Rust Ownership",
            "By John Doe",
            "",
        )
    }

    #[test]
    fn syntax_highlighting_does_not_hide_code_comments() {
        let intro = "The following configuration controls the cache and build process. ".repeat(15);
        let html = format!(
            r#"<article><p>{intro}</p><pre><div><span class="token comment"># Cache files</span></div><div><span>  path: data</span></div></pre><pre><code><span class="token comment"># Next example</span></code></pre></article>"#
        );
        let result = extract_article(&html, "https://example.com", false);
        assert!(result.content_html().contains("# Next example"));
        assert_eq!(result.extraction, Extraction::Readability);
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
        assert_eq!(result.extraction, Extraction::Readability);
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
        assert_eq!(article.extraction, Extraction::Readability);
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
    fn navigation_asides_inside_the_article_stay_out_of_the_body() {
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
        for text in [
            "Table of contents",
            "Jump to rule",
            "Other guides",
            "Page index",
            "Send feedback",
            "Hidden hint",
        ] {
            assert!(!article.content_html().contains(text), "{text}");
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
        let text = article.document.root().text();
        assert!(text.contains("What about refunds?"));
        assert!(text.contains("Annual plans qualify."));
        assert!(!text.contains("Latest news"));
    }

    #[test]
    fn inline_faq_keeps_questions_and_exceptions_without_related_navigation() {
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
        for text in ["Question index", "Related stories", "More FAQs"] {
            assert!(!body.contains(text), "{body}");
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
        assert_eq!(result.extraction, Extraction::Readability);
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
        for excluded in ["Outside navigation", "Breadcrumbs", "Site footer"] {
            assert!(!body.contains(excluded));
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

        assert_eq!(result.extraction, Extraction::Readability);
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
    fn readability_extracts_minimal_documents_with_and_without_titles() {
        for head in ["", "<head><title>Minimal Page</title></head>"] {
            let html = format!("<html>{head}<body><p>hi</p></body></html>");
            let result = extract_article(&html, "https://example.com", false);
            assert_eq!(result.extraction, Extraction::Readability);
            assert!(result.content_html().contains("hi"));
            if !head.is_empty() {
                assert_eq!(result.title.as_deref(), Some("Minimal Page"));
            }
        }
    }

    #[tracing_test::traced_test]
    #[test]
    fn fallback_logs_warn_with_redacted_url() {
        let html_readability_cannot_parse = "";
        let result = extract_article(
            html_readability_cannot_parse,
            "https://user:s3cret@example.com/page",
            false,
        );

        assert_eq!(result.extraction, Extraction::RawFallback);
        logs_assert(log_event(["WARN", "using raw fallback", "example.com"]));
        assert!(
            !logs_contain("s3cret"),
            "url credentials must be redacted before logging"
        );
    }

    #[test]
    fn raw_requests_and_readability_failures_use_the_full_document() {
        let blog = blog_html();
        for (html, url, raw, visible) in [
            (blog.as_str(), "https://example.com", true, "Site footer"),
            (
                "<p hidden>Draft</p><p>Public</p>",
                "https://example.com",
                true,
                "Public",
            ),
            (
                "<script>SCRIPTMARKER</script>",
                "https://example.com",
                false,
                "",
            ),
            ("<article><p>body</p></article>", "/relative", false, "body"),
        ] {
            let result = extract_article(html, url, raw);
            let expected = if raw {
                Extraction::RawRequested
            } else {
                Extraction::RawFallback
            };
            assert_eq!(result.extraction, expected, "{url}");
            let page = to_fetch_result(&result, None, url.into(), false, true);
            if html == blog {
                assert!(page.external_body().starts_with("Site navigation"));
                assert!(page.external_body().ends_with(visible));
            } else {
                assert_eq!(page.external_body(), visible);
            }
            assert_eq!(
                (result.title, result.byline, result.published_time),
                (None, None, None)
            );
        }
    }
}
