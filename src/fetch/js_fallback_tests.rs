use super::fetch_page_tests::fetch_via_proxy;
use super::*;
use crate::test_support::real_resolver;
use std::assert_matches;

const SCRIPT_SHELL: &str = "<html><head></head><body><div id=\"root\">Loading shell</div>\
    <script src=\"/bundle.js\"></script></body></html>";

const THIN_ARTICLE: &str =
    "<html><head><title>T</title></head><body><article><p>Brief note.</p></article></body></html>";

const AGENT_METADATA: &str = r#"<meta name="agent:endpoint" content="http://example.com/search?q={query}"><meta name="agent:method" content="GET">"#;

const RICH_ARTICLE: &str = "<html><body><h1>Proxied Article</h1><p>proxied body content long \
    enough to clear the thin-body and thin-extract thresholds so that only the explicit \
    rendering request reaches the browser.</p></body></html>";

#[tokio::test]
#[ignore = "requires Lightpanda and access to example.com"]
async fn rendering_replaces_the_download_but_only_post_extraction_keeps_its_endpoint() {
    for (body, replaced, keeps_endpoint) in [
        (SCRIPT_SHELL, "Loading shell", false),
        (THIN_ARTICLE, "Brief note.", true),
    ] {
        let html = body.replace("</head>", &format!("{AGENT_METADATA}</head>"));
        let opts = PageOptions {
            agent_search: true,
            ..Default::default()
        };
        let Some(result) =
            fetch_via_proxy(&html, "http://example.com/", real_resolver(), opts).await
        else {
            continue;
        };
        let page = result.expect("render succeeds");
        let markdown = page.markdown();
        assert!(
            markdown.contains("Example Domain") && !markdown.contains(replaced),
            "{markdown}"
        );
        assert_eq!(
            markdown.contains("http://example.com/search?q={query}"),
            keeps_endpoint,
            "{markdown}"
        );
    }
}

#[tokio::test]
#[ignore = "requires Lightpanda"]
#[tracing_test::traced_test]
async fn failed_render_uses_the_original_only_for_automatic_rendering() {
    for (body, js, fallback) in [
        (RICH_ARTICLE, true, None),
        (
            SCRIPT_SHELL,
            false,
            Some(("Loading shell", "JS rendering failed, using original HTML")),
        ),
        (
            THIN_ARTICLE,
            false,
            Some((
                "Brief note.",
                "JS rendering fallback failed, using original extraction",
            )),
        ),
    ] {
        if let Some((_, warning)) = fallback {
            assert!(!logs_contain(warning));
        }
        let opts = PageOptions {
            js,
            ..Default::default()
        };
        let resolver = Arc::new(StaticDnsResolver::single("10.0.0.1"));
        let Some(result) = fetch_via_proxy(body, "http://example.com/", resolver, opts).await
        else {
            continue;
        };
        match fallback {
            Some((kept, warning)) => {
                let page = result.expect("automatic rendering must recover");
                assert!(page.markdown().contains(kept), "{}", page.markdown());
                assert!(logs_contain(warning));
            }
            None => assert_matches!(result, Err(FetchError::BrowserFailed(_))),
        }
    }
}

#[tokio::test]
#[ignore = "requires Lightpanda and access to captive.apple.com"]
async fn thin_page_returns_the_rendered_page_even_when_it_is_still_thin() {
    let result = crate::loopback_or_return!(
        fetch_via_proxy(
            THIN_ARTICLE,
            "http://captive.apple.com/",
            real_resolver(),
            PageOptions::default(),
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
