use super::*;
use crate::test_support::no_redirect_client;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, spawn_close_delimited_body_server, spawn_declared_length_no_body_server,
    try_spawn_mock_server,
};
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

/// [T-R013][T-BL001] Oversize is detected in the header or while reading chunks.
#[tokio::test]
async fn declared_and_streamed_sizes_enforce_the_same_cap() {
    const CAP: usize = 16;
    for declared in [None, Some(17)] {
        // The declared-length server sends no body. Reading it would return
        // a transport error, so this case proves rejection before the read.
        let server = match declared {
            Some(_) => spawn_declared_length_no_body_server(CAP + 1),
            None => spawn_close_delimited_body_server(CAP + 1),
        };
        let Some((url, handle)) = server else { return };
        let response = test_client().get(url).send().await.unwrap();
        assert_eq!(response.content_length(), declared);
        let result = read_body_capped(response, CAP, || "too_large", |_| "network").await;
        join_server_thread(handle);
        assert_eq!(result, Err("too_large"), "{declared:?}");
    }
}

/// [T-BL002] A body of exactly cap bytes returns in full
#[tokio::test]
async fn body_of_exactly_cap_bytes_returns_in_full() {
    const CAP: usize = 16;
    let Some(server) = try_spawn_mock_server("body_limit::exact_cap").await else {
        return; // loopback bind unavailable — skip
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; CAP]))
        .mount(&server)
        .await;

    let resp = test_client().get(server.uri()).send().await.expect("send");

    let result: Result<Vec<u8>, &str> =
        read_body_capped(resp, CAP, || "too_large", |_e| "network").await;

    assert_eq!(
        result,
        Ok(vec![b'x'; CAP]),
        "a body exactly at cap must be returned in full, not rejected"
    );
}

/// [T-R016] A close-delimited response returns only the diagnostic prefix.
/// This checks returned length, not bytes consumed; the uncapped-read lint
/// separately prevents replacing the bounded reader with Response::text().
#[tokio::test]
async fn read_body_snippet_stops_at_the_limit() {
    const LIMIT: usize = 32;
    let Some((url, handle)) = spawn_close_delimited_body_server(LIMIT * 100) else {
        return; // loopback bind unavailable — skip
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

/// [T-R017] a body shorter than the limit comes back whole
#[tokio::test]
async fn read_body_snippet_returns_a_short_body_intact() {
    let Some(server) = try_spawn_mock_server("body_limit::snippet_short").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(400).set_body_string("nope"))
        .mount(&server)
        .await;

    let response = test_client()
        .get(server.uri())
        .send()
        .await
        .expect("request");
    let body = read_body_snippet(response, 1024)
        .await
        .expect("snippet read");

    assert_eq!(body, b"nope");
}

/// [T-BL003] The leading bytes the caller already read come first in the
/// result, and the cap counts them: head plus rest at cap returns whole, one
/// byte more is rejected.
#[tokio::test]
async fn bytes_already_read_count_toward_the_download_limit() {
    const CAP: usize = 16;
    let Some(server) = try_spawn_mock_server("body_limit::rest_after_head").await else {
        return; // loopback bind unavailable — skip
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
        (b"head!".to_vec(), Err("too_large")),
    ] {
        let resp = test_client().get(server.uri()).send().await.expect("send");
        let result: Result<Vec<u8>, &str> =
            read_rest_capped(resp, head, None, CAP, || "too_large", |_e| "network").await;
        assert_eq!(result, expected);
    }
}

/// [T-BL004] A head already longer than the cap is rejected without reading
/// the rest.
#[tokio::test]
async fn bytes_already_read_over_the_limit_are_rejected_without_reading_more() {
    const CAP: usize = 4;
    let Some((url, handle)) = spawn_declared_length_no_body_server(1) else {
        return; // loopback bind unavailable — skip
    };
    let resp = test_client().get(&url).send().await.expect("send");

    let result: Result<Vec<u8>, &str> = read_rest_capped(
        resp,
        vec![b'x'; CAP + 1],
        None,
        CAP,
        || "too_large",
        |_e| "network",
    )
    .await;

    assert_eq!(result, Err("too_large"));
    join_server_thread(handle);
}
