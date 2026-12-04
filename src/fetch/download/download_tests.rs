use std::assert_matches;
use std::io::Write;
use std::sync::Arc;

use crate::test_support::{expect_get, mock_server_or_skip, mount_get, no_redirect_client};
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
        .follow_redirects(url, limit, false)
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

#[tokio::test]
async fn a_successful_html_response_returns_its_url_and_text() {
    let server = mock_server_or_skip!("fetch::download");
    mount_get(
        &server,
        "/page",
        ResponseTemplate::new(200).set_body_string("<html><body><p>hello</p></body></html>"),
    )
    .await;

    let (url, _, body) = download_default(&server, "/page").await.unwrap();

    assert!(url.as_str().contains("/page"));
    assert!(body.text.contains("hello"));
}

#[tokio::test]
async fn response_charset_uses_the_unquoted_parameter_and_recovers_mislabeled_bodies() {
    let server = mock_server_or_skip!("fetch::download_charset");
    let japanese = "<html><body><p>これはシフトジスでエンコードされた日本語の本文です。誤ったラベルが付いていても検知で復元されます。十分な長さの文章を用意します。</p></body></html>";
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(japanese);
    let mut windows = b"<html><body><p>It\x92s a fine day, isn\x92t it? ".to_vec();
    windows.extend_from_slice(
        b"\x93Quoted\x94 text and an \x97 em dash, with plenty more prose.</p></body></html>",
    );
    let lossy = String::from_utf8_lossy(&windows);
    let utf8 = "text/html; charset=utf-8";
    let quoted = r#"text/plain; name="x;charset=windows-1252"; charset=UTF-8"#;
    for (route, content_type, bytes, expected, uncertain) in [
        ("/quoted", quoted, "£".as_bytes(), "£", false),
        ("/mojibake", utf8, &windows, lossy.as_ref(), true),
        ("/sjis", utf8, sjis.as_ref(), japanese, false),
    ] {
        expect_get(
            &server,
            route,
            1,
            ResponseTemplate::new(200).set_body_raw(bytes.to_vec(), content_type),
        )
        .await;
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
        assert_matches!(download_default(&server, route).await, Err(FetchError::Status(code)) if code == status);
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
        (
            "/redirect",
            ResponseTemplate::new(302)
                .insert_header("location", "http://article.example/elsewhere"),
        ),
    ] {
        get_route(route)
            .and(query_param("id", "12"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&http)
            .await;
        get_route(route)
            .and(query_param("id", "12"))
            .respond_with(response)
            .expect(1)
            .mount(&https)
            .await;
        let result = fetcher
            .download(&format!("http://article.example{route}?id=12"), false)
            .await;
        match route {
            "/article" => {
                let (url, _, body) = result.unwrap().page().await.unwrap();
                assert_eq!(url.as_str(), "https://article.example/article?id=12");
                assert_eq!(body.text, "HTTPS body");
            }
            "/unavailable" => assert_matches!(result, Err(FetchError::Status(500))),
            _ => assert_matches!(result, Err(FetchError::HttpsRequired)),
        }
    }
}

#[tokio::test]
async fn body_over_the_response_cap_is_rejected_as_too_large() {
    let oversized = "x".repeat(MAX_RESPONSE_BYTES + 1);
    let server = mock_server_or_skip!("fetch::download");
    mount_get(
        &server,
        "/huge",
        ResponseTemplate::new(200).set_body_string(oversized),
    )
    .await;

    let result = download_default(&server, "/huge").await;
    assert_matches!(result, Err(FetchError::TooLarge));
}

#[tokio::test]
async fn binary_content_types_are_rejected_with_the_unsupported_content_type_message() {
    for content_type in ["application/zip", "image/png"] {
        let server = mock_server_or_skip!("fetch::download");
        mount_get(
            &server,
            "/binary",
            ResponseTemplate::new(200)
                .insert_header("content-type", content_type)
                .set_body_bytes(b"\x89PNG\r\n\x1a\n".to_vec()),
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
        let redirect = ResponseTemplate::new(302).insert_header("location", location);
        expect_get(&server, "/redir", 2, redirect).await;
        for image in [false, true] {
            let result = async {
                let dns = ssrf::StaticDnsResolver::single(ip);
                let response =
                    follow(&server, "/redir", dns, mode.clone(), FETCH_MAX_REDIRECTS).await?;
                if image {
                    response.image(false).await.map(|_| ())
                } else {
                    response.page().await.map(|_| ())
                }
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
        ResponseTemplate::new(302).insert_header(
            "location",
            "https://EXAMPLE.com:443/base/../next?q=one#section",
        ),
    )
    .await;

    let max_redirects = 0;
    let result = follow(
        &server,
        "/redir",
        public_resolver(),
        ssrf::EgressMode::Direct,
        max_redirects,
    )
    .await;
    assert_matches!(result, Err(FetchError::TooManyRedirects(0)));
    assert!(logs_contain("redirect cap exceeded"));
    assert!(logs_contain("redirect_chain_length"));
    assert!(logs_contain("max_redirects"));
    assert!(logs_contain("final_url"));
    assert!(logs_contain("https://example.com/next?q=one#section"));

    let empty_dns = follow(
        &server,
        "/redir",
        ssrf::StaticDnsResolver(Vec::new()),
        ssrf::EgressMode::Direct,
        max_redirects,
    )
    .await;
    assert_matches!(empty_dns, Err(FetchError::DnsResolution(detail))
        if detail == "DNS lookup for example.com returned no addresses");

    server.reset().await;
    expect_get(&server, "/redir", 1, ResponseTemplate::new(302)).await;
    let missing_location = follow(
        &server,
        "/redir",
        public_resolver(),
        ssrf::EgressMode::Direct,
        max_redirects,
    )
    .await;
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

async fn download_image_default(
    server: &MockServer,
    path: &str,
) -> Result<DownloadedImage, FetchError> {
    get(server, path).await?.image(false).await
}

#[tokio::test]
async fn image_body_over_the_response_cap_is_rejected_as_too_large() {
    let mut oversized = b"\x89PNG\r\n\x1a\n".to_vec();
    oversized.resize(MAX_RESPONSE_BYTES + 1, 0);
    let server = mock_server_or_skip!("fetch::download");
    mount_get(
        &server,
        "/huge.png",
        ResponseTemplate::new(200)
            .insert_header("content-type", "image/png")
            .set_body_bytes(oversized),
    )
    .await;

    let result = download_image_default(&server, "/huge.png").await;
    assert_matches!(result, Err(FetchError::TooLarge));
}
