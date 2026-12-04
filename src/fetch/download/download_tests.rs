use std::assert_matches;
use std::io::Write;
use std::sync::Arc;

use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::*;
use crate::fetch::{FETCH_MAX_REDIRECTS, ssrf};
use crate::test_support::{no_redirect_client, try_spawn_mock_server};

fn validated(url: &str) -> ValidatedUrl {
    ValidatedUrl::for_test(url)
}

fn public_resolver() -> ssrf::StaticDnsResolver {
    ssrf::StaticDnsResolver::single("8.8.8.8")
}

fn fetcher(resolver: ssrf::StaticDnsResolver, mode: ssrf::EgressMode) -> Fetcher {
    Fetcher::new(no_redirect_client(), Arc::new(resolver), mode)
}

async fn download_default(
    uri: &str,
    path: &str,
) -> Result<(ValidatedUrl, PageFormat, DecodedBody), FetchError> {
    fetcher(public_resolver(), ssrf::EgressMode::Direct)
        .follow_redirects(
            validated(&format!("{uri}{path}")),
            FETCH_MAX_REDIRECTS,
            false,
        )
        .await?
        .page()
        .await
}

#[tokio::test]
async fn a_successful_html_response_returns_its_url_and_text() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/page"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("<html><body><p>hello</p></body></html>"),
        )
        .mount(&server)
        .await;

    let (url, _, body) = download_default(&server.uri(), "/page").await.unwrap();

    assert!(url.as_str().contains("/page"));
    assert!(body.text.contains("hello"));
}

#[tokio::test]
async fn charset_inside_a_quoted_parameter_does_not_change_the_page_text() {
    let Some(server) = try_spawn_mock_server("fetch::quoted_parameter").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/quoted"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "content-type",
                    r#"text/plain; name="x;charset=windows-1252"; charset=UTF-8"#,
                )
                .set_body_bytes("£".as_bytes().to_vec()),
        )
        .expect(1)
        .mount(&server)
        .await;

    let (_, _, body) = download_default(&server.uri(), "/quoted").await.unwrap();
    assert_eq!(body.text, "£");
    assert!(!body.uncertain);
}

#[tokio::test]
async fn windows_1252_body_labeled_utf8_returns_lossy_text_flagged_decode_uncertain() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    let mut body = b"<html><body><p>It\x92s a fine day, isn\x92t it? ".to_vec();
    body.extend_from_slice(
        b"\x93Quoted\x94 text and an \x97 em dash, with plenty more prose.</p></body></html>",
    );
    Mock::given(method("GET"))
        .and(path("/mojibake"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(body),
        )
        .mount(&server)
        .await;

    let (_, _, body) = download_default(&server.uri(), "/mojibake").await.unwrap();

    assert!(body.uncertain, "undecodable body must set decode_uncertain");
    assert!(
        !body.text.is_empty(),
        "a best-effort body must still be returned"
    );
}

#[tokio::test]
async fn shift_jis_body_labeled_utf8_is_recovered_without_flagging_decode_uncertain() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
        "<html><body><p>これはシフトジスでエンコードされた日本語の本文です。誤ったラベルが付いていても検知で復元されます。十分な長さの文章を用意します。</p></body></html>",
    );
    Mock::given(method("GET"))
        .and(path("/sjis"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(sjis.to_vec()),
        )
        .mount(&server)
        .await;

    let (_, _, body) = download_default(&server.uri(), "/sjis").await.unwrap();

    assert!(
        !body.uncertain,
        "recovered multi-byte body must not be flagged uncertain"
    );
    assert!(
        body.text.contains("日本語の本文"),
        "recovered text should be present, got: {}",
        body.text
    );
}

#[tokio::test]
async fn non_success_status_returns_a_status_error() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/404"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/503"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    assert_matches!(
        download_default(&server.uri(), "/404").await,
        Err(FetchError::Status(404))
    );
    assert_matches!(
        download_default(&server.uri(), "/503").await,
        Err(FetchError::Status(503))
    );
}

#[tokio::test]
async fn initial_http_500_retries_the_same_resource_once_over_https() {
    use crate::test_support::https_fixture_client_builder;
    use wiremock::matchers::query_param;

    let Some(http) = try_spawn_mock_server("fetch::http_upgrade").await else {
        return;
    };
    let Some(https) = try_spawn_mock_server("fetch::https_retry").await else {
        return;
    };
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
        Mock::given(method("GET"))
            .and(path(route))
            .and(query_param("id", "12"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("GET"))
            .and(path(route))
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
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/huge"))
        .respond_with(ResponseTemplate::new(200).set_body_string(oversized))
        .mount(&server)
        .await;

    let result = download_default(&server.uri(), "/huge").await;
    assert_matches!(result, Err(FetchError::TooLarge));
}

#[tokio::test]
async fn binary_content_types_are_rejected_with_the_unsupported_content_type_message() {
    for content_type in ["application/zip", "image/png"] {
        let Some(server) = try_spawn_mock_server("fetch::download").await else {
            return;
        };
        Mock::given(method("GET"))
            .and(path("/binary"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", content_type)
                    .set_body_bytes(b"\x89PNG\r\n\x1a\n".to_vec()),
            )
            .mount(&server)
            .await;

        let err = download_default(&server.uri(), "/binary")
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("unsupported content type: {content_type} (expected text, HTML or PDF)")
        );
    }
}

#[tokio::test]
async fn redirect_to_a_literal_private_ip_is_blocked() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/redir"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1/secret"),
        )
        .mount(&server)
        .await;

    let result = download_default(&server.uri(), "/redir").await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "redirect to 127.0.0.1 should be blocked, got: {result:?}"
    );
}

#[tokio::test]
async fn redirect_to_a_domain_resolving_to_a_private_ip_is_blocked() {
    let private_resolver = ssrf::StaticDnsResolver::single("10.0.0.1");

    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/redir"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://evil.com/internal"),
        )
        .mount(&server)
        .await;

    let result = fetcher(private_resolver, ssrf::EgressMode::Direct)
        .follow_redirects(
            validated(&format!("{}/redir", server.uri())),
            FETCH_MAX_REDIRECTS,
            false,
        )
        .await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "redirect to domain resolving to private IP should be blocked, got: {result:?}"
    );
}

#[tokio::test]
#[tracing_test::traced_test]
async fn exceeding_the_redirect_cap_warns_with_chain_length_cap_and_final_url() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/redir"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            "location",
            "https://EXAMPLE.com:443/base/../next?q=one#section",
        ))
        .mount(&server)
        .await;

    let max_redirects = 0;
    let result = fetcher(public_resolver(), ssrf::EgressMode::Direct)
        .follow_redirects(
            validated(&format!("{}/redir", server.uri())),
            max_redirects,
            false,
        )
        .await;
    assert_matches!(result, Err(FetchError::TooManyRedirects(0)));
    assert!(logs_contain("redirect cap exceeded"));
    assert!(logs_contain("redirect_chain_length"));
    assert!(logs_contain("max_redirects"));
    assert!(logs_contain("final_url"));
    assert!(logs_contain("https://example.com/next?q=one#section"));

    let empty_dns = fetcher(
        ssrf::StaticDnsResolver(Vec::new()),
        ssrf::EgressMode::Direct,
    )
    .follow_redirects(
        validated(&format!("{}/redir", server.uri())),
        max_redirects,
        false,
    )
    .await;
    assert_matches!(empty_dns, Err(FetchError::DnsResolution(detail))
        if detail == "DNS lookup for example.com returned no addresses");

    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/redir"))
        .respond_with(ResponseTemplate::new(302))
        .expect(1)
        .mount(&server)
        .await;
    let missing_location = fetcher(public_resolver(), ssrf::EgressMode::Direct)
        .follow_redirects(
            validated(&format!("{}/redir", server.uri())),
            max_redirects,
            false,
        )
        .await;
    assert_matches!(missing_location, Err(FetchError::RedirectMissingLocation));
}

#[tokio::test]
async fn redirect_without_a_location_header_returns_an_error() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/bad-redir"))
        .respond_with(ResponseTemplate::new(302))
        .mount(&server)
        .await;

    let result = download_default(&server.uri(), "/bad-redir").await;
    assert_matches!(
        result,
        Err(FetchError::RedirectMissingLocation),
        "missing Location header should error, got: {result:?}"
    );
}

#[tokio::test]
async fn gzip_and_deflate_responses_are_decompressed_before_charset_decoding() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    let html = "<html><body><p>hello</p></body></html>";
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(html.as_bytes()).unwrap();
    let mut deflate = ZlibEncoder::new(Vec::new(), Compression::default());
    deflate.write_all(html.as_bytes()).unwrap();
    for (route, coding, bytes) in [
        ("/gz", "gzip", gzip.finish().unwrap()),
        ("/df", "deflate", deflate.finish().unwrap()),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/html; charset=utf-8")
                    .insert_header("content-encoding", coding)
                    .set_body_bytes(bytes),
            )
            .mount(&server)
            .await;
        let (_, _, body) = download_default(&server.uri(), route).await.unwrap();
        assert_eq!(body.text, html, "{coding}");
    }
}

#[tokio::test]
async fn proxied_mode_blocks_a_redirect_hop_whose_location_is_a_literal_private_ip_url() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/redir"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1/secret"),
        )
        .mount(&server)
        .await;

    let result = fetcher(
        public_resolver(),
        ssrf::EgressMode::Proxied("http://proxy.example:8080".to_owned()),
    )
    .follow_redirects(
        validated(&format!("{}/redir", server.uri())),
        FETCH_MAX_REDIRECTS,
        false,
    )
    .await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "proxied mode must block a redirect hop to a literal private IP, got: {result:?}"
    );
}

async fn download_image_default(uri: &str, path: &str) -> Result<DownloadedImage, FetchError> {
    fetcher(public_resolver(), ssrf::EgressMode::Direct)
        .follow_redirects(
            validated(&format!("{uri}{path}")),
            FETCH_MAX_REDIRECTS,
            false,
        )
        .await?
        .image(false)
        .await
}

#[tokio::test]
async fn image_body_over_the_response_cap_is_rejected_as_too_large() {
    let mut oversized = b"\x89PNG\r\n\x1a\n".to_vec();
    oversized.resize(MAX_RESPONSE_BYTES + 1, 0);
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/huge.png"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(oversized),
        )
        .mount(&server)
        .await;

    let result = download_image_default(&server.uri(), "/huge.png").await;
    assert_matches!(result, Err(FetchError::TooLarge));
}

#[tokio::test]
async fn image_redirect_to_a_literal_private_ip_is_blocked() {
    let Some(server) = try_spawn_mock_server("fetch::download").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/redir"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1/secret.png"),
        )
        .mount(&server)
        .await;

    let result = download_image_default(&server.uri(), "/redir").await;
    assert_matches!(
        result,
        Err(FetchError::InternalHost),
        "redirect to 127.0.0.1 should be blocked, got: {result:?}"
    );
}
