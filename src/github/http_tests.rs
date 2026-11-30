use std::assert_matches;
use std::sync::atomic::Ordering;

use super::*;
use crate::clock::FixedClock;
use crate::envelope::ErrorCode;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, mount_get, spawn_mid_stream_drop_server, try_spawn_mock_server,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

/// [T-GH021] get_contents on a directory reports the path shape, not a decode fault
///
/// The contents endpoint answers with a JSON array for a directory, which the
/// file-shaped struct cannot parse. Left as `Decode`, that reaches the caller as
/// INTERNAL (70) — telling an agent scout has a bug when it passed a directory,
/// which is the natural next step after `repo-tree`.
#[tokio::test]
async fn get_contents_on_a_directory_is_a_data_error_not_internal() {
    let Some(server) = try_spawn_mock_server("github::get_contents_dir").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo/contents/src",
        ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"name": "lib.rs", "path": "src/lib.rs", "sha": "abc", "type": "file"},
            {"name": "main.rs", "path": "src/main.rs", "sha": "def", "type": "file"},
        ])),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let err = client
        .get_contents(
            parse_repo("owner/repo").unwrap(),
            &RepoPath::parse("src").unwrap(),
            None,
        )
        .await
        .expect_err("a directory path cannot yield file contents");

    assert_matches!(
        err,
        GitHubError::PathIsDirectory(ref p) if p == "src",
        "expected PathIsDirectory carrying the path, got: {err:?}"
    );
    assert_eq!(
        err.classify().kind,
        ErrorCode::DataError,
        "a directory path is caller input, not a scout-side invariant violation"
    );
}

/// [T-GH002] [T-GH003] [T-GH007] [T-GH008] [T-GH010] [T-GH015] [T-GH016]
/// [T-GH022] [T-GH024] A rate-limited response carries its original wait.
/// The retry budget only controls how many requests are sent.
#[tracing_test::traced_test]
#[tokio::test(start_paused = true)]
async fn rate_limit_headers_determine_the_delay_and_request_count() {
    const REMAINING: &str = "x-ratelimit-remaining";
    const RESET: &str = "x-ratelimit-reset";
    const RETRY: &str = "retry-after";
    let Some(server) = try_spawn_mock_server("github::rate_limits").await else {
        return;
    };
    for (status, headers, now, delay, attempts) in [
        (429, &[][..], 1000, None, 2),
        (429, &[(RESET, "1000300")], 1_000_000, Some(300), 2),
        (403, &[(REMAINING, "0")], 1000, None, 2),
        (403, &[], 1000, None, 2),
        (403, &[(REMAINING, "50"), (RETRY, "7")], 1000, Some(7), 2),
        (403, &[(REMAINING, "0"), (RESET, "1060")], 1000, Some(60), 2),
        (429, &[(RESET, "100")], 200, Some(0), 2),
        (429, &[(RETRY, "30")], 1000, Some(30), 2),
        (429, &[(RETRY, "303")], 1000, Some(303), 1),
        (429, &[(RETRY, "2"), (RESET, "1009")], 1000, Some(2), 2),
        (
            403,
            &[(REMAINING, "7"), (RETRY, "2"), (RESET, "1009")],
            1000,
            Some(2),
            2,
        ),
        (
            403,
            &[(REMAINING, "unknown"), (RETRY, "bad"), (RESET, "1009")],
            1000,
            Some(9),
            2,
        ),
    ] {
        server.reset().await;
        let mut response = ResponseTemplate::new(status);
        for &(name, value) in headers {
            response = response.append_header(name, value);
        }
        if status == 403 {
            let message = if headers.contains(&(REMAINING, "0")) {
                "rate limit exceeded"
            } else {
                "secondary rate limit"
            };
            response = response.set_body_json(serde_json::json!({"message":message}));
        }
        mount_get(&server, "/repos/owner/repo", response).await;
        let mut client = GitHubClient::with_base_url(test_client(), &server.uri())
            .with_clock(Arc::new(FixedClock(now)));
        client.max_retries = 1;
        let err = client
            .get_json::<RepoInfo>("/repos/owner/repo")
            .await
            .unwrap_err();
        assert_matches!(
            err,
            GitHubError::RateLimited { retry_after } if retry_after == delay,
            "{status} {headers:?}: {err:?}"
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            attempts,
            "{headers:?}"
        );
    }
    // Network I/O can also advance paused time; inspect the scheduler's duration.
    assert!(logs_contain("delay_ms=30000"));
}

/// [T-GH001] [T-GH004] [T-GH006] Terminal failures preserve their payload;
/// internal server errors consume the retry budget.
#[tokio::test(start_paused = true)]
async fn http_failures_keep_their_status_path_or_message() {
    let Some(server) = try_spawn_mock_server("github::http_failures").await else {
        return;
    };
    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    for (route, status, body, attempts) in [
        ("/repos/owner/repo", 404, "", 1),
        ("/repos/owner/repo", 403, "access denied", 1),
        ("/test", 500, "internal server error", 3),
    ] {
        server.reset().await;
        let mut response = ResponseTemplate::new(status);
        if !body.is_empty() {
            response = response.set_body_json(serde_json::json!({"message":body}));
        }
        if status == 403 {
            response = response.insert_header("x-ratelimit-remaining", "50");
        }
        mount_get(&server, route, response).await;
        let err = client.get_json::<RepoInfo>(route).await.unwrap_err();
        match (status, err) {
            (404, GitHubError::NotFound(path)) => assert_eq!(path, route),
            (403, GitHubError::Forbidden(msg)) => assert_eq!(msg, "access denied"),
            (500, GitHubError::Api { code: 500, message }) => {
                assert_eq!(message, "internal server error")
            }
            (_, err) => panic!("unexpected {status} error: {err:?}"),
        }
        assert_eq!(server.received_requests().await.unwrap().len(), attempts);
    }
}

/// [T-GH011a]
#[test]
fn per_page_new_preserves_boundary_values() {
    assert_eq!(super::PerPage::new(1).to_string(), "1");
    assert_eq!(super::PerPage::new(100).to_string(), "100");
}

/// [T-GH011b] PerPage rejects 0; GitHub API's per_page=0 behavior is implementation-defined (empty array or default)
#[test]
#[should_panic(expected = "PerPage must be 1..=100")]
fn per_page_new_panics_on_zero() {
    let _ = super::PerPage::new(0);
}

/// [T-GH011c] PerPage rejects values over 100
#[test]
#[should_panic(expected = "PerPage must be 1..=100")]
fn per_page_new_panics_on_over_100() {
    let _ = super::PerPage::new(101);
}

/// [T-GH012] A 2xx response with malformed JSON returns GitHubError::Decode.
///
/// `get_json_once` maps serde parse failures explicitly to Decode, so they
/// surface as Internal(70), non-retryable, rather than an unclassified
/// reqwest decode error routed through Network (Unknown).
#[tokio::test]
async fn get_json_2xx_malformed_body_returns_decode() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(200).set_body_string("{not valid json"),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert_matches!(
        result,
        Err(GitHubError::Decode(_)),
        "expected GitHubError::Decode for 2xx malformed JSON, got: {result:?}"
    );
}

/// [T-GH013] A mid-stream body drop exhausts the default retry budget.
/// Body-read failures map to Network; recognizing the io::Error source in
/// reqwest's decode error makes classification retryable. Paused tokio time
/// advances backoff without delaying the std::thread-driven server.
#[tokio::test(start_paused = true)]
async fn get_json_2xx_mid_stream_drop_exhausts_retries() {
    // Total attempts = 1 (initial) + DEFAULT_MAX_RETRIES (retries).
    let expected_attempts =
        usize::try_from(DEFAULT_MAX_RETRIES + 1).expect("DEFAULT_MAX_RETRIES + 1 fits usize");
    let Some((url, counter, handle)) = spawn_mid_stream_drop_server(expected_attempts) else {
        return;
    };

    let client = GitHubClient::with_base_url(test_client(), &url);
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;

    assert_matches!(
        result,
        Err(GitHubError::Network(_)),
        "expected GitHubError::Network for exhausted mid-stream drop, got: {result:?}"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        expected_attempts,
        "retry loop must consume the full max_retries budget"
    );

    join_server_thread(handle);
}

/// [T-GH020] A 2xx response whose body exceeds `MAX_GITHUB_RESPONSE_BYTES`
/// returns `ResponseTooLarge` instead of buffering the whole body.
/// The variant is non-retriable, so the mock is hit exactly once.
#[tokio::test]
async fn get_json_2xx_oversized_body_returns_too_large() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    // One byte past the cap. wiremock sets a matching Content-Length, so this
    // exercises the pre-check arm (the chunk-loop arm guards a lying/absent header).
    let body = vec![b'x'; MAX_GITHUB_RESPONSE_BYTES + 1];
    Mock::given(method("GET"))
        .and(path("/repos/owner/repo"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .expect(1)
        .mount(&server)
        .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert_matches!(
        result,
        Err(GitHubError::ResponseTooLarge),
        "expected ResponseTooLarge for oversized 2xx body, got: {result:?}"
    );
}

/// [T-GH023] github retries an API that answers HTTP 408 once and returns the second,
/// successful response
///
/// The retry loop must follow the shared status classification: 408 is
/// retried only because `Classification::from_http_status` calls it
/// TempFailure.
#[tokio::test(start_paused = true)]
async fn get_json_408_retries_once_then_succeeds() {
    let Some(server) = try_spawn_mock_server("github::http_408_retry").await else {
        return;
    };
    Mock::given(method("GET"))
        .and(path("/repos/owner/repo"))
        .respond_with(
            ResponseTemplate::new(408).set_body_json(serde_json::json!({"message": "timeout"})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 1})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<serde_json::Value, _> = client.get_json("/repos/owner/repo").await;
    assert!(
        result.is_ok(),
        "408 should retry once and return the second call's success, got: {result:?}"
    );
}

/// [T-GHH026] extract_error_message pulls the message field from GitHub JSON payloads
#[test]
fn extract_error_message_from_json() {
    assert_eq!(
        extract_error_message(r#"{"message": "Not Found"}"#),
        "Not Found"
    );
    assert_eq!(extract_error_message("plain text"), "plain text");
}

/// [T-GHH032] `API_BASE` parses to an `https` URL on `api.github.com`.
#[test]
fn production_base_url_is_https() {
    let url = api_base();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("api.github.com"));
}

/// [T-GHH033] `request_url` keeps percent-encoded segments as written, splits
/// the query at the first `?`, resolves dot segments, and appends to a test
/// base without doubling the `/`.
#[test]
fn request_url_appends_path_and_query_to_the_base() {
    let base = api_base();
    let path = encode_path("dir/a b#c%.rs");
    let ref_ = encode_path("feature/x y#%+é@[];=&\\");
    assert_eq!(
        request_url(&base, &format!("/repos/o/r/contents/{path}?ref={ref_}")).as_str(),
        "https://api.github.com/repos/o/r/contents/dir/a%20b%23c%25.rs?ref=feature/x%20y%23%25%2B%C3%A9%40%5B%5D%3B%3D%26%5C"
    );
    assert_eq!(
        request_url(&base, &format!("/repos/o/r/git/trees/{ref_}?recursive=1")).as_str(),
        "https://api.github.com/repos/o/r/git/trees/feature/x%20y%23%25%2B%C3%A9%40%5B%5D%3B%3D%26%5C?recursive=1"
    );
    assert_eq!(
        request_url(
            &base,
            "/repos/o/r/issues?state=open&sort=updated&direction=desc&per_page=30"
        )
        .as_str(),
        "https://api.github.com/repos/o/r/issues?state=open&sort=updated&direction=desc&per_page=30"
    );
    assert_eq!(
        request_url(&base, "/repos/o/r/contents/a/../b/./c").as_str(),
        "https://api.github.com/repos/o/r/contents/b/c"
    );
    let test_base = Url::parse("http://127.0.0.1:1234").expect("literal parses");
    assert_eq!(
        request_url(&test_base, "/repos/o/r").as_str(),
        "http://127.0.0.1:1234/repos/o/r"
    );
}
