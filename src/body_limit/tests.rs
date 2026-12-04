use super::*;
use crate::test_support::{
    expect_get, join_server_thread, mock_server_or_skip, no_redirect_client, spawn_raw_response,
};
use wiremock::ResponseTemplate;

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

async fn get(url: &str) -> reqwest::Response {
    no_redirect_client().get(url).send().await.unwrap()
}

fn close_delimited(size: usize) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
        "x".repeat(size)
    )
}

fn declared_without_body(size: usize) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n")
}

#[tokio::test]
async fn declared_and_streamed_sizes_enforce_the_same_cap() {
    const CAP: usize = 16;
    for (declared, raw) in [
        (None, close_delimited(CAP + 1)),
        (Some(17), declared_without_body(CAP + 1)),
    ] {
        let Some((url, _, handle)) = spawn_raw_response("body_limit::over_cap", 1, raw) else {
            return;
        };
        let response = get(&url).await;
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
async fn body_limit_counts_the_head_and_preserves_all_bytes_through_the_cap() {
    const CAP: usize = 16;
    for n in [CAP - 4, CAP] {
        let server = mock_server_or_skip!("body_limit::exact_cap");
        let tail = vec![b'x'; n];
        let response = ResponseTemplate::new(200).set_body_bytes(tail.clone());
        expect_get(&server, "/", 3, response).await;

        for head in [None, Some(b"head".as_slice()), Some(b"head!")] {
            let response = get(&server.uri()).await;
            let too_large = || BodyError::TooLarge;
            let result = match head {
                None => read_body_capped(response, CAP, too_large).await,
                Some(bytes) => {
                    read_rest_capped(response, bytes.to_vec(), None, CAP, too_large).await
                }
            };
            let bytes = [head.unwrap_or_default(), &tail].concat();
            let expected = (bytes.len() <= CAP)
                .then_some(bytes)
                .ok_or(BodyError::TooLarge);
            assert_eq!(result, expected, "head {head:?}, tail of {n} bytes");
        }
    }
}

#[tokio::test]
async fn diagnostic_snippet_of_a_close_delimited_body_stops_at_the_limit() {
    const LIMIT: usize = 32;
    let Some((url, _, handle)) = spawn_raw_response(
        "body_limit::diagnostic_prefix",
        1,
        close_delimited(LIMIT * 100),
    ) else {
        return;
    };

    let body = read_body_snippet(get(&url).await, LIMIT).await.unwrap();
    assert_eq!(body, vec![b'x'; LIMIT]);
    join_server_thread(handle);
}

#[tokio::test]
async fn diagnostic_snippet_returns_exact_prefix_at_each_limit() {
    let server = mock_server_or_skip!("body_limit::snippet_short");
    expect_get(
        &server,
        "/",
        4,
        ResponseTemplate::new(400).set_body_string("nope"),
    )
    .await;

    for (limit, expected) in [(0, &b""[..]), (2, b"no"), (4, b"nope"), (1024, b"nope")] {
        let response = get(&server.uri()).await;
        assert_eq!(read_body_snippet(response, limit).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn bytes_already_read_over_the_limit_are_rejected_without_reading_more() {
    const CAP: usize = 4;
    let Some((url, _, handle)) =
        spawn_raw_response("body_limit::oversized_head", 1, declared_without_body(1))
    else {
        return;
    };
    let resp = get(&url).await;

    let result: Result<Vec<u8>, BodyError> =
        read_rest_capped(resp, vec![b'x'; CAP + 1], None, CAP, || BodyError::TooLarge).await;

    assert_eq!(result, Err(BodyError::TooLarge));
    join_server_thread(handle);
}

#[tokio::test]
async fn diagnostic_prefix_finishes_before_a_missing_chunk_terminator() {
    let Some((url, _, server)) = spawn_raw_response(
        "incomplete chunk",
        5,
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n",
    ) else {
        return;
    };
    let client = no_redirect_client();
    for (limit, expected) in [
        (0, Some(&b""[..])),
        (4, Some(b"hell")),
        (5, Some(b"hello")),
        (6, None),
    ] {
        let diagnostic = client.get(&url).send().await.unwrap();
        let result = read_body_snippet(diagnostic, limit).await;
        assert_eq!(result.as_deref().ok(), expected, "limit {limit}");
    }
    let success = client.get(url).send().await.unwrap();
    assert_eq!(
        read_body_capped(success, 5, || BodyError::TooLarge).await,
        Err(BodyError::Network)
    );
    join_server_thread(server);
}
