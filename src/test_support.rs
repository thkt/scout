use std::fmt::Debug;
use std::io::Write;
use std::net::TcpStream;
use std::ops::RangeBounds;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockBuilder, MockServer, Respond, ResponseTemplate, Times};

use crate::fetch::{DnsResolver, TokioDnsResolver};

use crate::search::SearchResult;

pub(crate) mod http_fixture;

macro_rules! fixture_endpoint {
    ($field:ident, $invalid:literal) => {
        pub(crate) fn with_test_endpoint(mut self, endpoint: Option<&str>) -> Self {
            if let Some(url) = endpoint {
                self.$field = reqwest::Url::parse(url).expect($invalid);
            }
            self
        }
    };
}
pub(crate) use fixture_endpoint;

pub(crate) fn search_result(url: impl Into<String>, title: &str) -> SearchResult {
    SearchResult {
        url: url.into(),
        title: title.into(),
        description: String::new(),
    }
}

pub(crate) fn repo_metadata(slug: &str) -> serde_json::Value {
    serde_json::json!({
        "full_name": slug,
        "description": null,
        "html_url": format!("https://github.com/{slug}"),
        "default_branch": "main",
        "language": null,
        "stargazers_count": 0,
        "forks_count": 0,
        "open_issues_count": 0,
        "license": null,
    })
}

pub(crate) fn real_resolver() -> Arc<dyn DnsResolver> {
    Arc::new(TokioDnsResolver)
}

#[expect(
    clippy::disallowed_methods,
    reason = "the one test-side constructor every other test client is built from"
)]
pub(crate) fn test_client_builder() -> ClientBuilder {
    Client::builder().no_proxy()
}

pub(crate) async fn https_fixture_client(server: &MockServer, hosts: &[&str]) -> Client {
    https_fixture_client_builder(server, hosts)
        .await
        .build()
        .unwrap()
}

pub(crate) async fn https_fixture_client_builder(
    server: &MockServer,
    hosts: &[&str],
) -> ClientBuilder {
    use reqwest::Certificate;
    use tokio::io::copy_bidirectional;
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer;

    let names: Vec<String> = hosts.iter().map(|host| String::from(*host)).collect();
    let credentials = rcgen::generate_simple_self_signed(names).unwrap();
    let cert = credentials.cert.der();
    let key = PrivatePkcs8KeyDer::from(credentials.signing_key.serialize_der());
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key.into())
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let backend = *server.address();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let mut tls = acceptor.accept(stream).await.unwrap();
                let mut upstream = TcpStream::connect(backend).await.unwrap();
                let _ = copy_bidirectional(&mut tls, &mut upstream).await;
            });
        }
    });
    let mut builder = test_client_builder()
        .redirect(Policy::none())
        .tls_certs_only([Certificate::from_der(cert).unwrap()]);
    for host in hosts {
        builder = builder.resolve(host, addr);
    }
    builder
}

pub(crate) fn test_client() -> Client {
    test_client_builder()
        .build()
        .expect("a test client without a proxy builds")
}

pub(crate) fn no_redirect_client() -> Client {
    test_client_builder()
        .redirect(Policy::none())
        .build()
        .unwrap()
}

pub(crate) async fn connection_refused_error(test_name: &str) -> Option<reqwest::Error> {
    let listener = bind_loopback(test_name)?;
    let addr = listener.local_addr().expect("local_addr");
    drop(listener);

    Some(
        test_client()
            .get(format!("http://{addr}/should-refuse"))
            .send()
            .await
            .expect_err("request to dead port should fail"),
    )
}

pub(crate) fn words_over<const N: usize>(alphabet: [char; N], max_len: usize) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut start = 0;
    for _ in 0..max_len {
        let end = words.len();
        for index in start..end {
            let next = alphabet.map(|ch| format!("{}{ch}", words[index]));
            words.extend(next);
        }
        start = end;
    }
    words
}

pub(crate) fn markdown_headings(output: &str, rank: HeadingLevel) -> Vec<&str> {
    Parser::new(output)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Start(Tag::Heading { level, .. }) if level == rank => {
                Some(output[range].trim_end())
            }
            _ => None,
        })
        .collect()
}

#[track_caller]
pub(crate) fn split_truncation(output: &str, total: usize) -> (&str, usize) {
    let (body, note) = output
        .rsplit_once("\n\n(truncated: showing ")
        .expect("truncation note");
    let (shown, bytes) = note
        .strip_suffix(" bytes)")
        .unwrap()
        .split_once(" / ")
        .unwrap();
    assert_eq!(bytes, total.to_string());
    let count = shown.parse::<usize>().unwrap();
    assert_eq!(shown, count.to_string());
    assert!(count < total);
    (body, count)
}

pub(crate) fn long_fenced_blocks(
    lines: usize,
) -> impl Iterator<Item = (&'static str, String, &'static str)> {
    let padding = "let x = 1;\n".repeat(lines);
    [
        ("```rust", "~~~", "```"),
        ("~~~~rust", "~~~", "~~~~"),
        ("`````rust", "````", "`````"),
        ("   ```rust", "``` not a close", "```"),
    ]
    .into_iter()
    .map(move |(opening, decoy, closing)| {
        let body = format!("{opening}\n{decoy}\n---\n...\n{padding}\n{closing}\n");
        (opening, body, closing)
    })
}

pub(crate) fn markdown_prose_and_blocks(markdown: &str) -> (String, Vec<String>) {
    let mut prose = String::new();
    let mut blocks = Vec::new();
    let mut block = None;
    for event in Parser::new(markdown) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => block = Some(String::new()),
            Event::End(TagEnd::CodeBlock) => blocks.push(block.take().unwrap()),
            Event::Text(text) => block.as_mut().unwrap_or(&mut prose).push_str(&text),
            _ => {}
        }
    }
    (prose, blocks)
}

pub(crate) fn redirect(location: &'static str) -> ResponseTemplate {
    ResponseTemplate::new(302).insert_header("Location", location)
}

pub(crate) fn ok_after_secs(seconds: u64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_delay(Duration::from_secs(seconds))
}

pub(crate) const WINDOWS_1252_HTML: &[u8] = b"<html><body><p>It\x92s a fine day, isn\x92t it? \
    \x93Quoted\x94 text and an \x97 em dash, with plenty more prose.</p></body></html>";

pub(crate) fn rate_limited_after(seconds: u64) -> ResponseTemplate {
    ResponseTemplate::new(429).insert_header("Retry-After", seconds.to_string())
}

pub(crate) fn bytes_ok(bytes: Vec<u8>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_bytes(bytes)
}

pub(crate) fn body_ok(body: impl Into<Vec<u8>>, content_type: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.into(), content_type)
}

pub(crate) fn json_ok(body: impl serde::Serialize) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

pub(crate) async fn mount_users_info_resolving(server: &MockServer) {
    mount_get(
        server,
        "/users.info",
        json_ok(serde_json::json!({
            "ok": true,
            "user": {"real_name": "Someone"}
        })),
    )
    .await;
}

pub(crate) fn log_event<const N: usize>(
    fields: [&str; N],
) -> impl Fn(&[&str]) -> Result<(), String> {
    log_events(fields, 1..)
}

pub(crate) fn log_events<const N: usize>(
    fields: [&str; N],
    expected: impl RangeBounds<usize> + Debug,
) -> impl Fn(&[&str]) -> Result<(), String> {
    move |lines| {
        let count = lines
            .iter()
            .filter(|line| fields.iter().all(|field| line.contains(field)))
            .count();
        if expected.contains(&count) {
            Ok(())
        } else {
            Err(format!(
                "expected {expected:?} events containing {fields:?}, got {count}: {lines:?}"
            ))
        }
    }
}

pub(crate) async fn recorded_requests(server: &MockServer) -> Vec<wiremock::Request> {
    server
        .received_requests()
        .await
        .expect("test server must record all requests")
}

pub(crate) async fn checked_requests(server: &MockServer, total: usize) -> Vec<wiremock::Request> {
    server.verify().await;
    let requests = recorded_requests(server).await;
    assert_eq!(
        requests.len(),
        total,
        "unexpected request count at {}",
        server.uri()
    );
    requests
}

pub(crate) async fn assert_request_targets(server: &MockServer, expected: &[&str]) {
    let requests = checked_requests(server, expected.len()).await;
    let targets: Vec<_> = requests
        .iter()
        .map(|r| &r.url[url::Position::BeforePath..])
        .collect();
    assert_eq!(targets, expected);
}

pub(crate) fn any_path(verb: &'static str) -> MockBuilder {
    Mock::given(method(verb))
}

pub(crate) fn get_route(route: impl Into<String>) -> MockBuilder {
    any_path("GET").and(path(route))
}

pub(crate) async fn expect_sequence(
    server: &MockServer,
    route: impl Fn() -> MockBuilder,
    responses: impl IntoIterator<Item = ResponseTemplate>,
) {
    for response in responses {
        route()
            .respond_with(response)
            .up_to_n_times(1)
            .expect(1)
            .mount(server)
            .await;
    }
}

pub(crate) async fn expect_retried_get(
    server: &MockServer,
    path: &str,
    first: ResponseTemplate,
    success: serde_json::Value,
) {
    expect_sequence(server, || get_route(path), [first, json_ok(success)]).await;
}

pub(crate) async fn mount_get(
    server: &MockServer,
    path: impl Into<String>,
    response: impl Respond + 'static,
) {
    expect_get(server, path, .., response).await;
}

pub(crate) async fn expect_get(
    server: &MockServer,
    path: impl Into<String>,
    count: impl Into<Times>,
    response: impl Respond + 'static,
) {
    expect_route(server, get_route(path), count, response).await;
}

pub(crate) async fn expect_route(
    server: &MockServer,
    route: MockBuilder,
    count: impl Into<Times>,
    response: impl Respond + 'static,
) {
    route
        .respond_with(response)
        .expect(count)
        .mount(server)
        .await;
}

mod loopback;
use loopback::bind_loopback;
pub(crate) use loopback::{join_server_thread, spawn_accept_loop};

fn warn_loopback_skip(test_name: &str) {
    tracing::warn!("[network-guard] {test_name}: loopback bind unavailable, early return");
}

macro_rules! mock_server_or_skip {
    ($name:expr) => {
        $crate::loopback_or_return!($crate::test_support::try_spawn_mock_server($name).await)
    };
}
pub(crate) use mock_server_or_skip;

pub(crate) async fn try_spawn_mock_server(test_name: &str) -> Option<MockServer> {
    let listener = bind_loopback(test_name)?;
    Some(MockServer::builder().listener(listener).start().await)
}

pub(crate) fn spawn_raw_response(
    name: &str,
    connections: usize,
    response: impl AsRef<[u8]> + Send + 'static,
) -> Option<loopback::CountedServer> {
    spawn_accept_loop(name, connections, move |stream| {
        stream.write_all(response.as_ref())
    })
}

pub(crate) async fn with_dropped_body(attempts: usize, check: impl AsyncFnOnce(String)) {
    let (url, counter, handle) = crate::loopback_or_return!(spawn_raw_response(
        "mid-stream body drop",
        attempts,
        b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nhello",
    ));
    check(url).await;
    assert_eq!(counter.load(Ordering::SeqCst), attempts);
    join_server_thread(handle);
}

mod article;
pub(crate) use article::readable_article;

pub(crate) const PROXIED_ARTICLE: &str = "<html><body><h1>Proxied Article</h1><p>proxied body content long \
        enough to clear the thin-body and thin-extract thresholds so the JS \
        rendering fallback path is never taken in this proxied fetch test.</p>\
        </body></html>";

pub(crate) fn spawn_forward_proxy(body: &str) -> Option<loopback::CountedServer> {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    spawn_raw_response("spawn_forward_proxy", 1, response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use tracing_test::traced_test;

    #[test]
    fn exhaustive_words_include_each_width_and_symbol_order() {
        assert_eq!(
            words_over(['x', '猫'], 2),
            ["", "x", "猫", "xx", "x猫", "猫x", "猫猫"]
        );
    }

    #[tokio::test]
    async fn successful_loopback_bind_yields_a_mock_server_on_127_0_0_1() {
        let server = mock_server_or_skip!("normal_env");

        let uri = server.uri();
        assert!(
            uri.starts_with("http://127.0.0.1:"),
            "MockServer URI should be on loopback: {uri}"
        );
    }

    #[traced_test]
    #[tokio::test]
    async fn bind_failure_without_scout_network_tests_skips_and_warns_naming_the_test() {
        let bind_err = Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "mock bind failure",
        ));

        let result = loopback::guard_loopback_bind("permission_denied", bind_err, false);

        assert!(result.is_none(), "guard should return None on bind failure");
        assert!(logs_contain("permission_denied"));
    }

    #[tokio::test]
    #[should_panic(
        expected = "forced_panic: bind failed and SCOUT_NETWORK_TESTS is set: mock bind failure"
    )]
    async fn bind_failure_with_scout_network_tests_panics_naming_the_test() {
        let bind_err = Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "mock bind failure",
        ));

        let _result = loopback::guard_loopback_bind("forced_panic", bind_err, true);
    }

    #[test]
    fn accept_loop_keeps_accepting_after_a_failed_response_and_returns_the_first_error() {
        let attempt = Cell::new(0);
        let (addr, counter, handle) =
            crate::loopback_or_return!(spawn_accept_loop("first response error", 3, move |_| {
                let n = attempt.get();
                attempt.set(n + 1);
                match n {
                    0 => Err(io::Error::other("first response failed")),
                    1 => Ok(()),
                    _ => Err(io::Error::other("last response failed")),
                }
            },));
        let host = addr.strip_prefix("http://").unwrap();
        for _ in 0..3 {
            drop(TcpStream::connect(host).unwrap());
        }
        let error = handle.join().unwrap().unwrap_err();
        assert_eq!(error.to_string(), "first response failed");
        assert_eq!(counter.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn accept_count_exceeding_client_connections_panics_naming_accept_count_after_deadline() {
        let (addr, _, handle) =
            crate::loopback_or_return!(spawn_accept_loop("accept deadline", 2, |_| Ok(())));
        let host = addr.strip_prefix("http://").unwrap();
        drop(TcpStream::connect(host).unwrap());
        let deadline = Duration::from_millis(200);
        let started = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            loopback::wait_for_server(&handle, deadline)
        }));
        let elapsed = started.elapsed();
        drop(TcpStream::connect(host).unwrap());
        join_server_thread(handle);
        assert!(elapsed >= deadline);
        assert!(
            result
                .unwrap_err()
                .downcast_ref::<String>()
                .unwrap()
                .contains("accept_count")
        );
    }

    #[test]
    fn completed_servers_report_success_or_the_write_error_before_the_deadline() {
        for fails in [false, true] {
            let handle = thread::spawn(move || {
                if fails {
                    Err(io::Error::other("respond failed"))
                } else {
                    Ok(())
                }
            });
            let started = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| join_server_thread(handle)));
            assert!(started.elapsed() < Duration::from_millis(500));
            if fails {
                let error = result.unwrap_err();
                let message = error.downcast_ref::<String>().unwrap();
                assert!(
                    message.contains("server thread should not fail while writing the response")
                );
            } else {
                result.unwrap();
            }
        }
    }
}

#[cfg(feature = "js-rendering")]
pub(crate) mod browser_fixture;

#[cfg(feature = "js-rendering")]
mod browser_fixture_tests;
