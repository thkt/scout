use super::fetch_page_tests::fetch_via_proxy;
use super::*;
use crate::test_support::{PROXIED_ARTICLE, real_resolver};
use std::assert_matches;

const SCRIPT_SHELL: &str = "<html><head></head><body><div id=\"root\">Loading shell</div>\
    <script src=\"/bundle.js\"></script></body></html>";

const THIN_ARTICLE: &str = "<html><head><title>T</title><script src=\"/bundle.js\"></script></head><body>\
    <nav hidden>Navigation links and other boilerplate that is long enough to keep this page from being detected as an empty shell.</nav><article><p>Brief note.</p></article></body></html>";

const AGENT_METADATA: &str = r#"<meta name="agent:endpoint" content="http://example.com/search?q={query}"><meta name="agent:method" content="GET">"#;

#[tokio::test]
#[ignore = "requires Lightpanda and access to example.com"]
async fn a_successful_render_supplies_both_the_content_and_the_search_endpoint() {
    for (body, replaced) in [
        (SCRIPT_SHELL, "Loading shell"),
        (THIN_ARTICLE, "Brief note."),
    ] {
        let html = body.replace("</head>", &format!("{AGENT_METADATA}</head>"));
        let opts = PageOptions {
            js: true,
            agent_search: true,
            evidence: true,
            ..Default::default()
        };
        let Some(result) =
            fetch_via_proxy(&html, "http://example.com/", real_resolver(), opts).await
        else {
            continue;
        };
        let page = result.expect("render succeeds");
        let provenance = &page.evidence.as_ref().unwrap().provenance;
        assert!(provenance.render_attempted && provenance.rendered);
        let markdown = page.markdown();
        assert!(
            markdown.contains("Example Domain") && !markdown.contains(replaced),
            "{markdown}"
        );
        assert!(
            !markdown.contains("http://example.com/search?q={query}"),
            "{markdown}"
        );
    }
}

#[tokio::test]
async fn script_shell_and_short_article_keep_the_download_and_endpoint_by_default() {
    for (body, text) in [
        (SCRIPT_SHELL, "Loading shell"),
        (THIN_ARTICLE, "Brief note."),
    ] {
        let html = body.replace("</head>", &format!("{AGENT_METADATA}</head>"));
        for raw in [false, true] {
            let opts = PageOptions {
                raw,
                agent_search: true,
                evidence: true,
                ..Default::default()
            };
            let resolver = Arc::new(StaticDnsResolver::single("10.0.0.1"));
            let page = crate::loopback_or_return!(
                fetch_via_proxy(&html, "http://example.com/", resolver, opts).await
            )
            .unwrap();
            let provenance = &page.evidence.as_ref().unwrap().provenance;
            assert!(!provenance.render_attempted && !provenance.rendered);
            assert!(page.markdown().contains(text));
            assert!(
                page.markdown()
                    .contains("http://example.com/search?q={query}")
            );
        }
    }
}

#[tokio::test]
#[ignore = "requires Lightpanda"]
async fn explicit_render_failure_is_returned() {
    let opts = PageOptions {
        js: true,
        ..Default::default()
    };
    let resolver = Arc::new(StaticDnsResolver::single("10.0.0.1"));
    let result = crate::loopback_or_return!(
        fetch_via_proxy(PROXIED_ARTICLE, "http://example.com/", resolver, opts).await
    );
    assert_matches!(result, Err(FetchError::BrowserFailed(_)));
}

#[tokio::test]
#[ignore = "requires Lightpanda and access to captive.apple.com"]
async fn thin_page_returns_the_rendered_page_even_when_it_is_still_thin() {
    let result = crate::loopback_or_return!(
        fetch_via_proxy(
            THIN_ARTICLE,
            "http://captive.apple.com/",
            real_resolver(),
            PageOptions {
                js: true,
                ..Default::default()
            },
        )
        .await
    );
    let page = result.expect("a rendered page must be returned");
    assert!(
        page.markdown().contains("Success"),
        "the rendered page must be returned: {:?}",
        page.markdown()
    );
    assert!(!page.markdown().contains("Brief note."));
}
