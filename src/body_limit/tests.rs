use super::*;
use crate::fetch::FetchError;
use crate::test_support::{
    bytes_ok, expect_get, join_server_thread, mock_server_or_skip, no_redirect_client,
    spawn_raw_response,
};
use std::assert_matches;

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

async fn capped(
    response: reqwest::Response,
    head: Option<&[u8]>,
    cap: usize,
) -> Result<Vec<u8>, FetchError> {
    match head {
        Some(bytes) => {
            read_rest_capped(response, bytes.to_vec(), None, cap, || FetchError::TooLarge).await
        }
        None => read_body_capped(response, cap, || FetchError::TooLarge).await,
    }
}

#[tokio::test]
async fn declared_streamed_and_already_read_bytes_enforce_the_same_cap() {
    const CAP: usize = 16;
    for (declared, raw, cap, head) in [
        (None, close_delimited(CAP + 1), CAP, None),
        (Some(17), declared_without_body(CAP + 1), CAP, None),
        (
            Some(1),
            declared_without_body(1),
            4,
            Some(b"xxxxx".as_slice()),
        ),
    ] {
        let (url, _, handle) =
            crate::loopback_or_return!(spawn_raw_response("body_limit::over_cap", 1, raw));
        let response = get(&url).await;
        assert_eq!(response.content_length(), declared);
        let result = capped(response, head, cap).await;
        join_server_thread(handle);
        assert_matches!(result, Err(FetchError::TooLarge), "{declared:?}");
    }
}

#[tokio::test]
async fn body_limit_counts_the_head_and_preserves_all_bytes_through_the_cap() {
    const CAP: usize = 16;
    for n in [CAP - 4, CAP] {
        let server = mock_server_or_skip!("body_limit::exact_cap");
        let tail = vec![b'x'; n];
        let response = bytes_ok(tail.clone());
        expect_get(&server, "/", 3, response).await;

        for head in [None, Some(b"head".as_slice()), Some(b"head!")] {
            let result = capped(get(&server.uri()).await, head, CAP).await;
            let bytes = [head.unwrap_or_default(), &tail].concat();
            if bytes.len() <= CAP {
                assert_eq!(result.unwrap(), bytes);
            } else {
                assert_matches!(result, Err(FetchError::TooLarge));
            }
        }
    }
}

#[tokio::test]
async fn diagnostic_snippets_return_only_the_prefix_for_fixed_and_close_delimited_bodies() {
    let short = "HTTP/1.1 400 Bad Request\r\nContent-Length: 4\r\n\r\nnope".to_owned();
    let long = "x".repeat(3200);
    for (raw, body, limits) in [
        (short, "nope", &[0, 2, 4, 1024][..]),
        (close_delimited(long.len()), long.as_str(), &[32]),
    ] {
        let server = spawn_raw_response("diagnostic prefix", limits.len(), raw);
        let (url, _, handle) = crate::loopback_or_return!(server);
        for &limit in limits {
            let prefix = read_body_snippet(get(&url).await, limit).await.unwrap();
            assert_eq!(prefix, &body.as_bytes()[..limit.min(body.len())]);
        }
        join_server_thread(handle);
    }
}

#[tokio::test]
async fn diagnostic_prefix_finishes_before_a_missing_chunk_terminator() {
    for chunks in ["5\r\nhello\r\n", "2\r\nhe\r\n3\r\nllo\r\n"] {
        let raw = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}");
        let (url, _, server) =
            crate::loopback_or_return!(spawn_raw_response("incomplete chunk", 9, raw));
        for limit in 0..=6 {
            let result = read_body_snippet(get(&url).await, limit).await;
            assert_eq!(
                result.as_deref().ok(),
                b"hello".get(..limit),
                "limit {limit}"
            );
        }
        let complete = capped(get(&url).await, None, 5).await;
        assert_matches!(complete, Err(FetchError::Http(_)));
        let json = read_json_capped::<serde_json::Value, _>(
            get(&url).await,
            5,
            || FetchError::TooLarge,
            |_| panic!("JSON decoding must wait for the whole body"),
        )
        .await;
        assert_matches!(json, Err(FetchError::Http(_)));
        join_server_thread(server);
    }
}
