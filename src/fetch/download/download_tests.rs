use std::assert_matches;
use std::io::Write;
use std::sync::Arc;

use crate::test_support::{
    WINDOWS_1252_HTML, body_ok, expect_get, expect_route, log_event, mock_server_or_skip,
    mount_get, no_redirect_client, redirect,
};
use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use wiremock::{MockServer, ResponseTemplate};

use super::*;
use crate::fetch::{FETCH_MAX_REDIRECTS, ssrf};

fn public_resolver() -> ssrf::StaticDnsResolver {
    ssrf::StaticDnsResolver::single("8.8.8.8")
}

async fn follow(
    server: &MockServer,
    path: &str,
    resolver: ssrf::StaticDnsResolver,
    mode: ssrf::EgressMode,
    limit: usize,
) -> Result<FinalResponse, FetchError> {
    let url = ValidatedUrl::for_test(&format!("{}{path}", server.uri()));
    Fetcher::new(no_redirect_client(), Arc::new(resolver), mode)
        .follow_redirects(url, limit, DownloadMode::Standard)
        .await
}

async fn get(server: &MockServer, path: &str) -> Result<FinalResponse, FetchError> {
    follow(
        server,
        path,
        public_resolver(),
        ssrf::EgressMode::Direct,
        FETCH_MAX_REDIRECTS,
    )
    .await
}

async fn download_default(
    server: &MockServer,
    path: &str,
) -> Result<(ValidatedUrl, PageFormat, DecodedBody), FetchError> {
    get(server, path).await?.page().await
}

impl FinalResponse {
    async fn read_body_for_test(self, image: bool) -> Result<(), FetchError> {
        if image {
            self.image(false).await.map(drop)
        } else {
            self.page().await.map(drop)
        }
    }
}

#[tokio::test]
async fn page_preserves_the_url_and_body_and_classifies_by_content_type() {
    let server = mock_server_or_skip!("fetch::download");
    let html = "<html><head><link rel='canonical' href='/original'></head><body><p>hello</p></body></html>";
    for (path, mime, expected_format) in [
        ("/plain", "text/plain", PageFormat::SourceText),
        ("/page", "text/html", PageFormat::Html),
    ] {
        for suffix in [b"".as_slice(), b"\xff"] {
            server.reset().await;
            let bytes = [html.as_bytes(), suffix].concat();
            expect_get(&server, path, 1, body_ok(bytes.clone(), mime)).await;
            let (url, format, body) = download_default(&server, path).await.unwrap();
            assert_eq!(url.as_str(), format!("{}{path}", server.uri()));
            assert_eq!(format, expected_format);
            assert_eq!(body.text, String::from_utf8_lossy(&bytes));
            assert_eq!(body.uncertain, !suffix.is_empty());
            let canonical = (path == "/page" && suffix.is_empty())
                .then(|| url.as_url().join("/original").unwrap());
            assert_eq!(body.identity(&url, format).canonical, canonical);
        }
    }
}

#[tokio::test]
async fn response_charset_uses_the_unquoted_parameter_and_recovers_mislabeled_bodies() {
    let server = mock_server_or_skip!("fetch::download_charset");
    let japanese = "<html><body><p>これはシフトジスでエンコードされた日本語の本文です。誤ったラベルが付いていても検知で復元されます。十分な長さの文章を用意します。</p></body></html>";
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(japanese);
    let lossy = String::from_utf8_lossy(WINDOWS_1252_HTML);
    let utf8 = "text/html; charset=utf-8";
    let quoted = r#"text/plain; name="x;charset=windows-1252"; charset=UTF-8"#;
    for (route, response, expected, uncertain) in [
        ("/quoted", body_ok("£".as_bytes(), quoted), "£", false),
        (
            "/mojibake",
            body_ok(WINDOWS_1252_HTML, utf8),
            lossy.as_ref(),
            true,
        ),
        ("/sjis", body_ok(sjis.as_ref(), utf8), japanese, false),
    ] {
        expect_get(&server, route, 1, response).await;
        let (_, _, body) = download_default(&server, route).await.unwrap();
        assert_eq!(body.uncertain, uncertain, "{route}");
        assert_eq!(body.text, expected, "{route}");
    }
}

#[tokio::test]
async fn non_success_status_returns_a_status_error() {
    let server = mock_server_or_skip!("fetch::download");
    for (route, status) in [("/404", 404), ("/503", 503)] {
        mount_get(&server, route, ResponseTemplate::new(status)).await;
        assert_matches!(download_default(&server, route).await, Err(FetchError::Status(code, url,_)) if code == status && url == format!("{}{route}", server.uri()));
    }
}

#[tokio::test]
async fn initial_http_500_retries_the_same_resource_once_over_https() {
    use crate::test_support::{get_route, https_fixture_client_builder};
    use wiremock::matchers::query_param;

    let http = mock_server_or_skip!("fetch::http_upgrade");
    let https = mock_server_or_skip!("fetch::https_retry");
    let client = https_fixture_client_builder(&https, &["article.example"])
        .await
        .proxy(reqwest::Proxy::http(http.uri()).unwrap())
        .build()
        .unwrap();
    let fetcher = Fetcher::new(
        client,
        Arc::new(public_resolver()),
        ssrf::EgressMode::Direct,
    );
    for (route, response) in [
        (
            "/article",
            ResponseTemplate::new(200).set_body_string("HTTPS body"),
        ),
        ("/unavailable", ResponseTemplate::new(500)),
        ("/redirect", redirect("http://article.example/elsewhere")),
    ] {
        for (server, reply) in [(&http, ResponseTemplate::new(500)), (&https, response)] {
            let route = get_route(route).and(query_param("id", "12"));
            expect_route(server, route, 1, reply).await;
        }
        let result = fetcher
            .download(
                &format!("http://article.example{route}?id=12"),
                DownloadMode::Standard,
            )
            .await;
        match route {
            "/article" => {
                let (url, _, body) = result.unwrap().page().await.unwrap();
                assert_eq!(url.as_str(), "https://article.example/article?id=12");
                assert_eq!(body.text, "HTTPS body");
            }
            "/unavailable" => assert_matches!(result, Err(FetchError::Status(500, _, _))),
            _ => assert_matches!(result, Err(FetchError::HttpsRequired)),
        }
    }
    let route = "/at-cap";
    expect_get(&http, route, 1, ResponseTemplate::new(500)).await;
    expect_get(&https, route, 1, redirect("/next")).await;
    expect_get(&https, "/next", 0, ResponseTemplate::new(200)).await;
    let url = ValidatedUrl::for_test("http://article.example/at-cap");
    assert_matches!(
        fetcher
            .follow_redirects(url, 0, DownloadMode::Standard)
            .await,
        Err(FetchError::TooManyRedirects(0))
    );
}

#[tokio::test]
async fn oversized_page_and_png_bodies_are_rejected() {
    let server = mock_server_or_skip!("fetch::download");
    let text = "x".repeat(MAX_RESPONSE_BYTES + 1);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(MAX_RESPONSE_BYTES + 1, 0);
    for (route, body) in [
        ("/huge", ResponseTemplate::new(200).set_body_string(text)),
        ("/huge.png", body_ok(png, "image/png")),
    ] {
        expect_get(&server, route, 1, body).await;
        let response = get(&server, route).await.unwrap();
        let result = response.read_body_for_test(route.ends_with(".png")).await;
        assert_matches!(result, Err(FetchError::TooLarge), "{route}");
    }
}

#[tokio::test]
async fn binary_content_types_are_rejected_with_the_unsupported_content_type_message() {
    for content_type in ["application/zip", "image/png"] {
        let server = mock_server_or_skip!("fetch::download");
        mount_get(
            &server,
            "/binary",
            body_ok(b"\x89PNG\r\n\x1a\n".as_slice(), content_type),
        )
        .await;

        let err = download_default(&server, "/binary").await.unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("unsupported content type: {content_type} (expected text, HTML or PDF)")
        );
    }
}

#[tokio::test]
async fn redirect_policy_blocks_private_hosts_before_page_or_image_download() {
    use ssrf::EgressMode::{Direct, Proxied};

    let local = "http://127.0.0.1/secret";
    let proxy = Proxied("http://proxy.example:8080".into());
    for (location, ip, mode) in [
        (local, "8.8.8.8", Direct),
        ("http://127.0.0.1/secret.png", "8.8.8.8", Direct),
        ("http://evil.com/internal", "10.0.0.1", Direct),
        (local, "8.8.8.8", proxy),
    ] {
        let server = mock_server_or_skip!("fetch::download");
        expect_get(&server, "/redir", 2, redirect(location)).await;
        for image in [false, true] {
            let result = async {
                let dns = ssrf::StaticDnsResolver::single(ip);
                follow(&server, "/redir", dns, mode.clone(), FETCH_MAX_REDIRECTS)
                    .await?
                    .read_body_for_test(image)
                    .await
            }
            .await;
            assert_matches!(
                result,
                Err(FetchError::InternalHost),
                "{location}: {result:?}"
            );
        }
    }
}

#[tokio::test]
#[tracing_test::traced_test]
async fn exceeding_the_redirect_cap_warns_with_chain_length_cap_and_final_url() {
    let server = mock_server_or_skip!("fetch::download");
    mount_get(
        &server,
        "/redir",
        redirect("https://EXAMPLE.com:443/base/../next?q=one#section"),
    )
    .await;

    let at_cap = |resolver| follow(&server, "/redir", resolver, ssrf::EgressMode::Direct, 0);
    let result = at_cap(public_resolver()).await;
    assert_matches!(result, Err(FetchError::TooManyRedirects(0)));
    logs_assert(log_event([
        "redirect cap exceeded",
        "redirect_chain_length=1",
        "max_redirects=0",
        "final_url=https://example.com/next?q=one#section",
    ]));

    let empty_dns = at_cap(ssrf::StaticDnsResolver(Vec::new())).await;
    assert_matches!(empty_dns, Err(FetchError::DnsResolution(detail))
        if detail == "DNS lookup for example.com returned no addresses");

    server.reset().await;
    expect_get(&server, "/redir", 1, ResponseTemplate::new(302)).await;
    let missing_location = at_cap(public_resolver()).await;
    assert_matches!(missing_location, Err(FetchError::RedirectMissingLocation));
}

#[tokio::test]
async fn redirect_without_a_location_header_returns_an_error() {
    let server = mock_server_or_skip!("fetch::download");
    mount_get(&server, "/bad-redir", ResponseTemplate::new(302)).await;

    let result = download_default(&server, "/bad-redir").await;
    assert_matches!(
        result,
        Err(FetchError::RedirectMissingLocation),
        "missing Location header should error, got: {result:?}"
    );
}

#[tokio::test]
async fn gzip_and_deflate_responses_are_decompressed_before_charset_decoding() {
    let server = mock_server_or_skip!("fetch::download");
    let html = "<html><body><p>hello</p></body></html>";
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(html.as_bytes()).unwrap();
    let mut deflate = ZlibEncoder::new(Vec::new(), Compression::default());
    deflate.write_all(html.as_bytes()).unwrap();
    for (route, coding, bytes) in [
        ("/gz", "gzip", gzip.finish().unwrap()),
        ("/df", "deflate", deflate.finish().unwrap()),
    ] {
        mount_get(
            &server,
            route,
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .insert_header("content-encoding", coding)
                .set_body_bytes(bytes),
        )
        .await;
        let (_, _, body) = download_default(&server, route).await.unwrap();
        assert_eq!(body.text, html, "{coding}");
    }
}

#[tokio::test]
async fn only_rendering_prefers_html_on_the_first_request() {
    use crate::test_support::get_route;
    use wiremock::matchers::headers;

    let server = mock_server_or_skip!("fetch::download");
    let fetcher = Fetcher::new(
        no_redirect_client(),
        Arc::new(public_resolver()),
        ssrf::EgressMode::Direct,
    );
    for (path, mode, accept) in [
        ("/plain", DownloadMode::Standard, vec!["*/*"]),
        (
            "/app",
            DownloadMode::Render,
            vec!["text/html", "application/xhtml+xml", "*/*;q=0.8"],
        ),
    ] {
        expect_route(
            &server,
            get_route(path).and(headers("accept", accept)),
            1,
            ResponseTemplate::new(200),
        )
        .await;
        let url = ValidatedUrl::for_test(&format!("{}{path}", server.uri()));
        fetcher.follow_redirects(url, 0, mode).await.unwrap();
    }
}
