//! `Fetcher::page` with a real browser. The download goes through a local
//! forward proxy that serves the fixture body, while the browser renders the
//! same URL through scout's own SSRF proxy. A resolver that answers with a
//! private address makes that render fail at navigation without a network.

use super::*;
use crate::test_support::{
    join_server_thread, real_resolver, spawn_forward_proxy, test_client_builder,
};
use reqwest::Proxy;
use reqwest::redirect::Policy;
use std::assert_matches;
use std::io;
use std::thread::JoinHandle;

const SCRIPT_SHELL: &str = "<html><body><div id=\"root\">Loading shell</div>\
    <script src=\"/bundle.js\"></script></body></html>";

const THIN_ARTICLE: &str =
    "<html><head><title>T</title></head><body><article><p>Brief note.</p></article></body></html>";

const RICH_ARTICLE: &str = "<html><body><h1>Proxied Article</h1><p>proxied body content long \
    enough to clear the thin-body and thin-extract thresholds so that only the explicit \
    rendering request reaches the browser.</p></body></html>";

fn private_resolver() -> Arc<dyn DnsResolver> {
    Arc::new(StaticDnsResolver::single("10.0.0.1"))
}

async fn fetch_via_proxy(
    body: &str,
    url: &str,
    dns: Arc<dyn DnsResolver>,
    opts: PageOptions,
) -> Option<(Result<FetchResult, FetchError>, JoinHandle<io::Result<()>>)> {
    let (proxy_url, handle) = spawn_forward_proxy(body)?;
    let client = test_client_builder()
        .redirect(Policy::none())
        .proxy(Proxy::all(&proxy_url).expect("proxy url"))
        .build()
        .unwrap();
    let fetcher = Fetcher::new(
        client,
        dns,
        EgressMode::Proxied(proxy_url),
        watch::channel(false).0,
    );
    Some((fetcher.page(url, opts).await, handle))
}

/// [T-F098] A script shell is replaced by the page the browser renders.
/// Requires chromium and access to example.com, like T-F051.
#[tokio::test]
#[ignore = "requires chromium"]
async fn script_shell_page_returns_the_browser_rendered_content() {
    let Some((result, handle)) = fetch_via_proxy(
        SCRIPT_SHELL,
        "http://example.com/",
        real_resolver(),
        PageOptions::default(),
    )
    .await
    else {
        return;
    };
    let page = result.expect("a rendered page must be returned");
    assert!(
        page.markdown().contains("Example Domain"),
        "the rendered page must replace the shell: {:?}",
        page.markdown()
    );
    assert!(!page.markdown().contains("Loading shell"));
    join_server_thread(handle);
}

/// [T-F099] With `--js`, a failed render is returned as a browser failure.
#[tokio::test]
#[ignore = "requires chromium"]
async fn js_flag_with_a_failed_render_returns_browser_failed() {
    let Some((result, handle)) = fetch_via_proxy(
        RICH_ARTICLE,
        "http://example.com/",
        private_resolver(),
        PageOptions {
            js: true,
            ..Default::default()
        },
    )
    .await
    else {
        return;
    };
    let error = result.expect_err("--js must not fall back to the downloaded HTML");
    assert_matches!(
        error,
        FetchError::BrowserFailed(_),
        "expected BrowserFailed, got {error:?}"
    );
    join_server_thread(handle);
}

/// [T-F100] Without `--js`, a script shell whose render fails keeps the
/// downloaded HTML.
#[tokio::test]
#[ignore = "requires chromium"]
#[tracing_test::traced_test]
async fn script_shell_page_with_a_failed_render_returns_the_downloaded_shell() {
    let Some((result, handle)) = fetch_via_proxy(
        SCRIPT_SHELL,
        "http://example.com/",
        private_resolver(),
        PageOptions::default(),
    )
    .await
    else {
        return;
    };
    let page = result.expect("a failed automatic render must not fail the fetch");
    assert!(
        page.markdown().contains("Loading shell"),
        "the downloaded shell must be returned: {:?}",
        page.markdown()
    );
    assert!(logs_contain("JS rendering failed, using original HTML"));
    join_server_thread(handle);
}

/// [T-F101] A thin extract is replaced by the browser-rendered page when that
/// page has enough text. Requires chromium and access to example.com.
#[tokio::test]
#[ignore = "requires chromium"]
async fn thin_page_returns_the_rendered_page_when_it_has_enough_text() {
    let Some((result, handle)) = fetch_via_proxy(
        THIN_ARTICLE,
        "http://example.com/",
        real_resolver(),
        PageOptions::default(),
    )
    .await
    else {
        return;
    };
    let page = result.expect("a rendered page must be returned");
    assert!(
        page.markdown().contains("Example Domain"),
        "the rendered page must replace the thin extract: {:?}",
        page.markdown()
    );
    assert!(!page.markdown().contains("Brief note."));
    join_server_thread(handle);
}

/// [T-F102] A thin extract whose rendered page is also thin returns the
/// rendered page. Requires chromium and access to captive.apple.com, whose
/// body is the single word "Success".
#[tokio::test]
#[ignore = "requires chromium"]
async fn thin_page_returns_the_rendered_page_even_when_it_is_still_thin() {
    let Some((result, handle)) = fetch_via_proxy(
        THIN_ARTICLE,
        "http://captive.apple.com/",
        real_resolver(),
        PageOptions::default(),
    )
    .await
    else {
        return;
    };
    let page = result.expect("a rendered page must be returned");
    assert!(
        page.markdown().contains("Success"),
        "the rendered page must be returned: {:?}",
        page.markdown()
    );
    assert!(!page.markdown().contains("Brief note."));
    join_server_thread(handle);
}

/// [T-F103] A thin extract whose render fails keeps the original extraction.
#[tokio::test]
#[ignore = "requires chromium"]
#[tracing_test::traced_test]
async fn thin_page_with_a_failed_render_returns_the_original_extraction() {
    let Some((result, handle)) = fetch_via_proxy(
        THIN_ARTICLE,
        "http://example.com/",
        private_resolver(),
        PageOptions::default(),
    )
    .await
    else {
        return;
    };
    let page = result.expect("a failed fallback render must not fail the fetch");
    assert!(
        page.markdown().contains("Brief note."),
        "the original extraction must be returned: {:?}",
        page.markdown()
    );
    assert!(logs_contain(
        "JS rendering fallback failed, using original extraction"
    ));
    join_server_thread(handle);
}
