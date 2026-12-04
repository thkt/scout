use super::ssrf::EgressMode;
use super::*;
use crate::test_support::test_client_builder;
use crate::test_support::{
    join_server_thread, no_redirect_client, real_resolver, spawn_forward_proxy,
};
use reqwest::Proxy;
use reqwest::redirect::Policy;
use std::assert_matches;
use std::io;
use std::thread::JoinHandle;

#[tokio::test]
async fn blocks_ssrf_to_localhost() {
    let fetcher = Fetcher::new(no_redirect_client(), real_resolver(), EgressMode::Direct);
    let result = fetcher
        .page("http://127.0.0.1/secret", PageOptions::default())
        .await;
    assert_matches!(result, Err(FetchError::InternalHost));
}

#[tokio::test]
#[tracing_test::traced_test]
async fn fetch_does_not_log_userinfo_credentials_on_blocked_url() {
    let fetcher = Fetcher::new(no_redirect_client(), real_resolver(), EgressMode::Direct);
    let result = fetcher
        .page(
            "http://user:supersecret@127.0.0.1/private",
            PageOptions::default(),
        )
        .await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "should be blocked as InternalHost, got: {result:?}"
    );
    assert!(
        logs_contain("blocked fetch to internal/private host"),
        "expected the SSRF block warning to fire; without it the userinfo assertions below pass vacuously",
    );
    assert!(
        !logs_contain("supersecret"),
        "password fragment must not appear in logs",
    );
    assert!(
        !logs_contain("user:"),
        "userinfo must be stripped from logs",
    );
}

#[tokio::test]
#[tracing_test::traced_test]
async fn a_domain_resolving_public_at_preflight_and_private_at_connect_is_blocked_at_connect() {
    let client = test_client_builder()
        .redirect(Policy::none())
        .dns_resolver(Arc::new(SsrfResolver(Arc::new(StaticDnsResolver::single(
            "10.0.0.1",
        )))))
        .build()
        .unwrap();
    let preflight: Arc<dyn DnsResolver> = Arc::new(StaticDnsResolver::public());
    let fetcher = Fetcher::new(client, preflight, EgressMode::Direct);
    let result = fetcher
        .page("http://rebind.example.com/", PageOptions::default())
        .await;
    assert!(
        result.is_err(),
        "DNS rebind to private IP must be blocked at connect, got: {result:?}"
    );
    assert!(
        logs_contain("blocked connect to private IP"),
        "expected the connect-time SSRF guard to fire",
    );
}

#[cfg(not(feature = "js-rendering"))]
#[tokio::test]
async fn js_flag_without_js_rendering_feature_returns_browser_not_found() {
    let fetcher = Fetcher::new(no_redirect_client(), real_resolver(), EgressMode::Direct);
    let opts = PageOptions {
        js: true,
        ..Default::default()
    };
    let result = fetcher.page("https://example.com/page", opts).await;

    assert_matches!(
        &result,
        Err(FetchError::BrowserNotFound(msg)) if msg.contains("js-rendering"),
        "expected BrowserNotFound error with feature hint, got: {result:?}"
    );
}

#[tokio::test]
async fn with_a_proxy_configured_fetch_page_returns_the_page_body_for_a_public_domain_url_routed_through_a_local_forward_proxy_while_the_dns_resolver_is_never_consulted()
 {
    let rich_body_without_script = "<html><body><h1>Proxied Article</h1><p>proxied body content long \
        enough to clear the thin-body and thin-extract thresholds so the JS \
        rendering fallback path is never taken in this proxied fetch test.</p>\
        </body></html>";
    let Some((proxy_url, handle)) = spawn_forward_proxy(rich_body_without_script) else {
        return;
    };

    let client = test_client_builder()
        .redirect(Policy::none())
        .proxy(Proxy::all(&proxy_url).expect("proxy url"))
        .build()
        .unwrap();

    let resolver_that_fails_if_consulted: Arc<dyn DnsResolver> = Arc::new(FailingDnsResolver(
        "resolver must not be consulted in Proxied mode".to_owned(),
    ));
    let fetcher = Fetcher::new(
        client,
        resolver_that_fails_if_consulted,
        EgressMode::Proxied(proxy_url.clone()),
    );
    let result = fetcher
        .page("http://example.com/page", PageOptions::default())
        .await;

    let page = result.expect("proxied fetch of a public URL should succeed");
    assert!(
        page.markdown().contains("proxied body content"),
        "proxied fetch should return the page body, got: {:?}",
        page.markdown()
    );

    join_server_thread(handle);
}

fn article_page(title: &str, payload: &str) -> String {
    format!(
        "<html><head><title>{title}</title></head><body>\
        <nav>Site navigation: Home About Blog Contact archives categories tags</nav>\
        <article>\
        <h1>{title}</h1>\
        <p>This article walks through the topic in enough depth that the page \
        carries real prose rather than a stub, which is what Readability scores \
        when it decides whether the body is worth extracting at all.</p>\
        <p>The second paragraph continues that discussion so the extracted body \
        stays comfortably above the thin-extract threshold, and the fetch does \
        not take the raw-HTML fallback or the JS-rendering detour.</p>\
        <p>The fragment below is the part under test; everything around it is \
        chrome and filler chosen so that it cannot be the reason extraction \
        succeeds or fails.</p>\
        {payload}\
        <p>A closing paragraph follows the fragment so it sits inside the body \
        rather than at its edge, matching how a real page surrounds the markup \
        a reader came for.</p>\
        </article>\
        <footer>Site footer: copyright notice and additional links</footer>\
        </body></html>"
    )
}

async fn fetch_article_via_proxy(
    html: &str,
    configure_opts: impl FnOnce(PageOptions) -> PageOptions,
) -> Option<(Result<FetchResult, FetchError>, JoinHandle<io::Result<()>>)> {
    let (proxy_url, handle) = spawn_forward_proxy(html)?;
    let client = test_client_builder()
        .redirect(Policy::none())
        .proxy(Proxy::all(&proxy_url).expect("proxy url"))
        .build()
        .unwrap();
    let fetcher = Fetcher::new(client, real_resolver(), EgressMode::Proxied(proxy_url));
    let opts = configure_opts(PageOptions::default());
    let result = fetcher.page("http://example.com/article", opts).await;
    Some((result, handle))
}

#[tokio::test]
async fn default_path_keeps_pre_class_language_and_drops_nav_without_raw_fallback() {
    let Some((result, handle)) = fetch_article_via_proxy(
        &article_page(
            "Understanding Rust Ownership",
            "<pre><code class=\"language-rust\">fn main() {}</code></pre>",
        ),
        |opts| opts,
    )
    .await
    else {
        return;
    };

    let page = result.expect("a rich article page must fetch successfully");
    assert!(
        !page.used_raw_fallback(),
        "a rich article with plenty of paragraph text must not fall back to raw HTML: {:?}",
        page.markdown()
    );
    assert!(
        page.markdown().contains("```rust\nfn main() {}\n```"),
        "the `language-rust` class must reach the fence info string: {:?}",
        page.markdown()
    );
    assert!(
        !page.markdown().contains("Site navigation"),
        "Readability must drop the <nav> chrome on the default path: {:?}",
        page.markdown()
    );

    join_server_thread(handle);
}

#[tokio::test]
async fn raw_path_keeps_pre_class_language_in_the_fence() {
    let Some((result, handle)) = fetch_article_via_proxy(
        &article_page(
            "Understanding Rust Ownership",
            "<pre><code class=\"language-rust\">fn main() {}</code></pre>",
        ),
        |opts| PageOptions { raw: true, ..opts },
    )
    .await
    else {
        return;
    };

    let page = result.expect("a rich article page must fetch successfully in raw mode");
    assert!(
        page.markdown().contains("```rust"),
        "the raw path carries the class attribute through unchanged, so a \
        `rust` fence info string must survive: {:?}",
        page.markdown()
    );

    join_server_thread(handle);
}

#[tokio::test]
async fn default_path_keeps_two_by_two_theaded_table_with_separator_row() {
    let html = article_page(
        "City Population Overview",
        "<table><thead><tr><th>City</th><th>Population</th></tr></thead>\
        <tbody><tr><td>Springfield</td><td>150000</td></tr></tbody></table>",
    );
    let Some((result, handle)) = fetch_article_via_proxy(&html, |opts| opts).await else {
        return;
    };

    let page = result.expect("a rich article page with a table must fetch successfully");
    assert!(
        !page.used_raw_fallback(),
        "a rich article with plenty of paragraph text must not fall back to raw HTML: {:?}",
        page.markdown()
    );
    let markdown = page.markdown();
    let lines: Vec<&str> = markdown.lines().collect();
    let header_idx = lines
        .iter()
        .position(|line| {
            line.starts_with('|') && line.contains("City") && line.contains("Population")
        })
        .unwrap_or_else(|| panic!("header row must survive the default path: {markdown:?}"));
    let separator_line = lines
        .get(header_idx + 1)
        .unwrap_or_else(|| panic!("a line must immediately follow the header row: {markdown:?}"));
    assert!(
        !separator_line.is_empty()
            && separator_line.contains('-')
            && separator_line
                .chars()
                .all(|c| c == '|' || c == '-' || c == ' '),
        "the line right after the header row must be a dash separator row: {markdown:?}"
    );
    assert!(
        markdown.contains("Springfield") && markdown.contains("150000"),
        "the data row must survive the default path: {markdown:?}"
    );

    join_server_thread(handle);
}

#[tokio::test]
async fn with_a_proxy_configured_fetch_page_to_a_literal_loopback_url_is_blocked_before_any_request_reaches_the_proxy()
 {
    let unreachable_proxy = "http://127.0.0.1:9";
    let fetcher = Fetcher::new(
        no_redirect_client(),
        Arc::new(TokioDnsResolver),
        EgressMode::Proxied(unreachable_proxy.to_owned()),
    );
    let result = fetcher
        .page("http://127.0.0.1/secret", PageOptions::default())
        .await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "loopback URL must be blocked before reaching the proxy, got: {result:?}"
    );
}

// why-not: with js-rendering this test launches Lightpanda, whose profile directory interferes with the concurrent CDP cleanup test
#[cfg(not(feature = "js-rendering"))]
#[tokio::test]
#[tracing_test::traced_test]
async fn a_page_whose_extracted_body_is_below_the_threshold_warns_that_extraction_was_thin() {
    let thin_page_without_script_or_spa_root =
        "<html><head><title>T</title></head><body><article><p>x</p></article></body></html>";
    let Some((result, handle)) =
        fetch_article_via_proxy(thin_page_without_script_or_spa_root, |opts| opts).await
    else {
        return;
    };

    assert!(
        result.is_ok(),
        "a thin page must still return a body, not an error: {result:?}"
    );
    assert!(
        logs_contain("extraction yielded too little content"),
        "Fetcher::page must warn when is_thin_extract gates the CDP fallback"
    );
    join_server_thread(handle);
}

#[test]
fn x_login_detection_distinguishes_posts_from_the_login_screen() {
    for (url, html, blocked) in [
        (
            "https://x.com/i/flow/login?redirect_after_login=%2Fa",
            "",
            true,
        ),
        (
            "https://x.com/a/status/1",
            "<title>Log in to X / X</title>",
            true,
        ),
        (
            "https://x.com/a/status/1",
            "<article>My post: Log in to X</article>",
            false,
        ),
        (
            "https://example.com/login",
            "<title>Log in to X / X</title>",
            false,
        ),
    ] {
        assert_eq!(
            x_page_content(&url.parse().unwrap(), html.into()).is_err(),
            blocked
        );
    }
}

#[test]
fn x_sidebar_is_excluded_when_the_requested_post_is_present() {
    let url = "https://x.com/awilkinson/status/2127434438682542350"
        .parse()
        .unwrap();
    let login = "<h2>Log in or sign up for X</h2>";
    assert_matches!(
        x_page_content(&url, login.into()),
        Err(FetchError::LoginRequired)
    );
    let html = format!(
        "{login}<article>Unrelated reply</article><article><a href='/awilkinson/status/2127434438682542350'>Timestamp</a>Original article</article>"
    );
    let post = x_page_content(&url, html).unwrap();
    assert!(post.contains("Original article"));
    assert!(!post.contains("Log in") && !post.contains("Unrelated reply"));
}
