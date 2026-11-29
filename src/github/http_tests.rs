use std::sync::atomic::Ordering;

use super::*;
use crate::clock::FixedClock;
use crate::envelope::ErrorCode;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, mount_get, spawn_mid_stream_drop_server, try_spawn_mock_server,
};
use crate::token_source::{StaticTokenSource, TokenSource};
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
        .get_contents(parse_repo("owner/repo").unwrap(), "src", None)
        .await
        .expect_err("a directory path cannot yield file contents");

    assert!(
        matches!(err, GitHubError::PathIsDirectory(ref p) if p == "src"),
        "expected PathIsDirectory carrying the path, got: {err:?}"
    );
    assert_eq!(
        err.classify().kind,
        ErrorCode::DataError,
        "a directory path is caller input, not a scout-side invariant violation"
    );
}

/// [T-GH001]
#[tokio::test]
async fn get_json_404_returns_not_found() {
    let Some(server) = try_spawn_mock_server("github::get_json_404").await else {
        return;
    };
    mount_get(&server, "/repos/owner/repo", ResponseTemplate::new(404)).await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert!(matches!(result, Err(GitHubError::NotFound(_))));
}

/// [T-GH002]
#[tokio::test(start_paused = true)]
async fn get_json_429_returns_rate_limited() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(&server, "/repos/owner/repo", ResponseTemplate::new(429)).await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert!(matches!(result, Err(GitHubError::RateLimited { .. })));
}

/// [T-GH022] a 429 without Retry-After still derives the wait from x-ratelimit-reset
///
/// GitHub sends `Retry-After` on some rate limits and `x-ratelimit-reset` on
/// others and guarantees neither for a given status, so reading only one of them
/// per status left the 429 path with no wait time at all — falling back to
/// jittered backoff while the server had stated when the window reopens.
#[tokio::test]
async fn get_json_429_without_retry_after_uses_ratelimit_reset() {
    let Some(server) = try_spawn_mock_server("github::http_429_reset").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(429).insert_header("x-ratelimit-reset", "1000300"),
    )
    .await;

    // `get_json_once`, not `get_json`: the retry loop honors the returned delay,
    // so driving the full loop here would sleep for the window under test.
    let client = GitHubClient::with_base_url(test_client(), &server.uri())
        .with_clock(Arc::new(FixedClock(1_000_000)));
    let result: Result<RepoInfo, _> = client.get_json_once("/repos/owner/repo").await;
    assert!(
        matches!(
            result,
            Err(GitHubError::RateLimited {
                retry_after: Some(300)
            })
        ),
        "expected the 300s window from x-ratelimit-reset, got: {result:?}"
    );
}

/// [T-GH003]
#[tokio::test(start_paused = true)]
async fn get_json_403_with_zero_remaining_returns_rate_limited() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(403)
            .append_header("x-ratelimit-remaining", "0")
            .set_body_json(serde_json::json!({"message": "rate limit exceeded"})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert!(matches!(result, Err(GitHubError::RateLimited { .. })));
}

/// [T-GH004] get_json maps 403 with non-zero remaining to Forbidden error
#[tokio::test]
async fn get_json_403_with_remaining_returns_forbidden() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(403)
            .append_header("x-ratelimit-remaining", "50")
            .set_body_json(serde_json::json!({"message": "access denied"})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert!(matches!(result, Err(GitHubError::Forbidden(ref msg)) if msg == "access denied"));
}

/// [T-GH024] 403 carrying Retry-After maps to RateLimited even with remaining > 0
#[tokio::test]
async fn get_json_403_with_retry_after_and_remaining_returns_rate_limited() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(403)
            .append_header("x-ratelimit-remaining", "50")
            .append_header("retry-after", "7")
            .set_body_json(serde_json::json!({"message": "secondary rate limit"})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json_once("/repos/owner/repo").await;
    assert!(
        matches!(
            result,
            Err(GitHubError::RateLimited {
                retry_after: Some(7)
            })
        ),
        "got: {result:?}"
    );
}

/// [T-GH010] 403 without x-ratelimit-remaining header maps to RateLimited (ADR-0004 Rule 1)
#[tokio::test(start_paused = true)]
async fn get_json_403_with_missing_remaining_returns_rate_limited() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(403)
            .set_body_json(serde_json::json!({"message": "secondary rate limit"})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert!(matches!(result, Err(GitHubError::RateLimited { .. })));
}

/// [T-GH011a]
#[test]
fn per_page_new_preserves_boundary_values() {
    assert_eq!(super::PerPage::new(1).to_string(), "1");
    assert_eq!(super::PerPage::new(100).to_string(), "100");
}

/// [T-GH011b] ADR-0004 Rule 2; GitHub API's per_page=0 behavior is implementation-defined (empty array or default)
#[test]
#[should_panic(expected = "PerPage must be 1..=100")]
fn per_page_new_panics_on_zero() {
    let _ = super::PerPage::new(0);
}

/// [T-GH011c] ADR-0004 Rule 2
#[test]
#[should_panic(expected = "PerPage must be 1..=100")]
fn per_page_new_panics_on_over_100() {
    let _ = super::PerPage::new(101);
}

/// [T-GH018] A token from the injected `TokenSource` is sent as the bearer
/// token, without spawning `gh auth token`.
#[tokio::test]
async fn from_env_with_static_source_installs_token() {
    let source = StaticTokenSource(Some(
        Redacted::new("injected-token").expect("static literal is non-empty"),
    ));

    let Some(authorization) = authorization_sent_with(&source).await else {
        return; // loopback bind unavailable — skip
    };

    assert_eq!(authorization.as_deref(), Some("Bearer injected-token"));
}

/// [T-GH019] A None source sends requests without an Authorization header.
#[tokio::test]
async fn from_env_with_none_source_leaves_token_empty() {
    let Some(authorization) = authorization_sent_with(&StaticTokenSource(None)).await else {
        return; // loopback bind unavailable — skip
    };

    assert_eq!(authorization, None);
}

/// The Authorization header of the one request a client built from `source`
/// sends, or `None` under the shared bind-skip policy. The response is a 404,
/// so the call itself fails.
async fn authorization_sent_with(source: &dyn TokenSource) -> Option<Option<String>> {
    let server = try_spawn_mock_server("github::authorization").await?;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let client = GitHubClient::from_env_with_source(test_client(), 0, source)
        .await
        .at_base_url(&server.uri());

    let _ = client.get_repo(parse_repo("owner/repo").unwrap()).await;

    let requests = server.received_requests().await.expect("recording is on");
    assert_eq!(requests.len(), 1);
    Some(
        requests[0]
            .headers
            .get("authorization")
            .map(|v| v.to_str().expect("ASCII header").to_owned()),
    )
}

/// [T-GH006]
#[tokio::test(start_paused = true)]
async fn get_json_500_returns_api_error() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/test",
        ResponseTemplate::new(500)
            .set_body_json(serde_json::json!({"message": "internal server error"})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<serde_json::Value, _> = client.get_json("/test").await;
    assert!(matches!(result, Err(GitHubError::Api { code: 500, .. })));
}

/// [T-GH007] get_json_once propagates Retry-After header value on 429
#[tokio::test]
async fn get_json_429_with_retry_after_carries_delay() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(429).append_header("Retry-After", "30"),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri());
    let result: Result<RepoInfo, _> = client.get_json_once("/repos/owner/repo").await;
    assert!(matches!(
        result,
        Err(GitHubError::RateLimited {
            retry_after: Some(30)
        })
    ));
}

/// [T-GH008] A clock injected via `with_clock` reaches the 403 retry_after
/// calculation: a reset 60s after the pinned clock yields exactly 60.
#[tokio::test]
async fn get_json_403_with_ratelimit_reset_carries_delay() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(403)
            .append_header("x-ratelimit-remaining", "0")
            .append_header("x-ratelimit-reset", "1060")
            .set_body_json(serde_json::json!({"message": "rate limit exceeded"})),
    )
    .await;

    let client = GitHubClient::with_base_url(test_client(), &server.uri())
        .with_clock(Arc::new(FixedClock(1000)));
    let result: Result<RepoInfo, _> = client.get_json_once("/repos/owner/repo").await;
    assert!(
        matches!(
            result,
            Err(GitHubError::RateLimited {
                retry_after: Some(60)
            })
        ),
        "expected retry_after = 60 (reset 1060 - clock 1000), got: {result:?}"
    );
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
    assert!(
        matches!(result, Err(GitHubError::Decode(_))),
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

    assert!(
        matches!(result, Err(GitHubError::Network(_))),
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
    assert!(
        matches!(result, Err(GitHubError::ResponseTooLarge)),
        "expected ResponseTooLarge for oversized 2xx body, got: {result:?}"
    );
}

/// [T-GH023] github retries an API that answers HTTP 408 once and returns the second,
/// successful response
///
/// The retryable status set must not be re-tabled in `is_retriable`: 408 is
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

/// [T-GH015] A plain `reset_ts - clock.now_secs()` would wrap to a huge delay
/// here; `saturating_sub` clamps it.
#[test]
fn secs_until_ratelimit_reset_saturates_when_clock_past_reset() {
    use reqwest::header::HeaderValue;
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-reset", HeaderValue::from_static("100"));
    let clock = FixedClock(200);
    assert_eq!(secs_until_ratelimit_reset(&headers, &clock), Some(0));
}

/// [T-GH016] None leaves production callers on jittered backoff.
#[test]
fn secs_until_ratelimit_reset_returns_none_when_header_missing() {
    let headers = HeaderMap::new();
    let clock = FixedClock(1000);
    assert_eq!(secs_until_ratelimit_reset(&headers, &clock), None);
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
