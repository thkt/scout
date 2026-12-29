use super::*;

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
    let body = "<p>The service closes in March. Existing subscriptions will expire.</p>".repeat(12);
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
