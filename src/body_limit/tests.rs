use super::*;
use crate::test_support::no_redirect_client;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, spawn_close_delimited_body_server, spawn_declared_length_no_body_server,
    try_spawn_mock_server,
};
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

#[derive(Debug, PartialEq)]
enum BodyError {
    TooLarge,
    Network,
}

impl From<reqwest::Error> for BodyError {
    fn from(_: reqwest::Error) -> Self {
        Self::Network
    }
}

#[tokio::test]
async fn declared_and_streamed_sizes_enforce_the_same_cap() {
    const CAP: usize = 16;
    for declared in [None, Some(17)] {
        let server = match declared {
            Some(_) => spawn_declared_length_no_body_server(CAP + 1),
            None => spawn_close_delimited_body_server(CAP + 1),
        };
        let Some((url, handle)) = server else { return };
        let response = test_client().get(url).send().await.unwrap();
        assert_eq!(response.content_length(), declared);
        let result = read_body_capped(response, CAP, || BodyError::TooLarge).await;
        join_server_thread(handle);
        assert_eq!(
            result,
            Err(BodyError::TooLarge),
            "{declared:?}: the declared-length server sends no body, so reading it would fail as network"
        );
    }
}

#[tokio::test]
async fn body_of_exactly_cap_bytes_returns_in_full() {
    const CAP: usize = 16;
    let Some(server) = try_spawn_mock_server("body_limit::exact_cap").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; CAP]))
        .mount(&server)
        .await;

    let resp = test_client().get(server.uri()).send().await.expect("send");

    let result: Result<Vec<u8>, BodyError> =
        read_body_capped(resp, CAP, || BodyError::TooLarge).await;

    assert_eq!(
        result,
        Ok(vec![b'x'; CAP]),
        "a body exactly at cap must be returned in full, not rejected"
    );
}

#[tokio::test]
async fn diagnostic_snippet_of_a_close_delimited_body_stops_at_the_limit() {
    const LIMIT: usize = 32;
    let Some((url, handle)) = spawn_close_delimited_body_server(LIMIT * 100) else {
        return;
    };

    let response = no_redirect_client()
        .get(&url)
        .send()
        .await
        .expect("request to the local server");
    let body = read_body_snippet(response, LIMIT)
        .await
        .expect("snippet read");

    assert_eq!(
        body.len(),
        LIMIT,
        "must return exactly the limit, not the whole body"
    );
    join_server_thread(handle);
}

#[tokio::test]
async fn diagnostic_snippet_returns_exact_prefix_at_each_limit() {
    let Some(server) = try_spawn_mock_server("body_limit::snippet_short").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(400).set_body_string("nope"))
        .mount(&server)
        .await;

    for (limit, expected) in [(0, &b""[..]), (2, b"no"), (4, b"nope"), (1024, b"nope")] {
        let response = test_client()
            .get(server.uri())
            .send()
            .await
            .expect("request");
        assert_eq!(read_body_snippet(response, limit).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn bytes_already_read_count_toward_the_download_limit() {
    const CAP: usize = 16;
    let Some(server) = try_spawn_mock_server("body_limit::rest_after_head").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; CAP - 4]))
        .mount(&server)
        .await;

    for (head, expected) in [
        (
            b"head".to_vec(),
            Ok([b"head".as_slice(), &[b'x'; CAP - 4]].concat()),
        ),
        (b"head!".to_vec(), Err(BodyError::TooLarge)),
    ] {
        let resp = test_client().get(server.uri()).send().await.expect("send");
        let result: Result<Vec<u8>, BodyError> =
            read_rest_capped(resp, head, None, CAP, || BodyError::TooLarge).await;
        assert_eq!(result, expected);
    }
}

#[tokio::test]
async fn bytes_already_read_over_the_limit_are_rejected_without_reading_more() {
    const CAP: usize = 4;
    let Some((url, handle)) = spawn_declared_length_no_body_server(1) else {
        return;
    };
    let resp = test_client().get(&url).send().await.expect("send");

    let result: Result<Vec<u8>, BodyError> =
        read_rest_capped(resp, vec![b'x'; CAP + 1], None, CAP, || BodyError::TooLarge).await;

    assert_eq!(result, Err(BodyError::TooLarge));
    join_server_thread(handle);
}

#[tokio::test]
async fn diagnostic_prefix_finishes_before_a_missing_chunk_terminator() {
    use crate::test_support::spawn_accept_loop;
    use std::io::Write;

    let Some((url, _, server)) = spawn_accept_loop("incomplete chunk", 2, |stream| {
        stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n")
    }) else {
        return;
    };
    let client = no_redirect_client();
    let diagnostic = client.get(&url).send().await.unwrap();
    assert_eq!(read_body_snippet(diagnostic, 5).await.unwrap(), b"hello");
    let success = client.get(url).send().await.unwrap();
    assert_eq!(
        read_body_capped(success, 5, || BodyError::TooLarge).await,
        Err(BodyError::Network)
    );
    join_server_thread(server);
}
