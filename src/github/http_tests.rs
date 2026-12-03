use crate::classify::Classify;
use std::assert_matches;
use std::sync::atomic::Ordering;

use super::*;
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, mount_get, spawn_mid_stream_drop_server, try_spawn_mock_server,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client_at(server: &MockServer) -> GitHubClient {
    GitHubClient::with_base_url(test_client(), &server.uri(), Clock::System)
}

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

    let client = client_at(&server);
    let err = client
        .get_contents(
            parse_repo("owner/repo").unwrap(),
            RepoPath::parse("src").unwrap(),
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
        (
            429,
            &[(RESET, "18446744073709551615")],
            u64::MAX,
            Some(0),
            2,
        ),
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
        let mut client =
            GitHubClient::with_base_url(test_client(), &server.uri(), Clock::Fixed(now));
        client.retry.max_retries = 1;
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
    assert!(
        logs_contain("delay_ms=30000"),
        "the scheduler's own delay is checked because network I/O can also advance paused time"
    );
}

#[tokio::test(start_paused = true)]
async fn http_failures_keep_their_payload_and_only_server_errors_are_retried() {
    let Some(server) = try_spawn_mock_server("github::http_failures").await else {
        return;
    };
    let client = client_at(&server);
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

#[tokio::test]
async fn success_response_with_malformed_json_is_a_decode_error() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    mount_get(
        &server,
        "/repos/owner/repo",
        ResponseTemplate::new(200).set_body_string("{not valid json"),
    )
    .await;

    let client = client_at(&server);
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert_matches!(
        result,
        Err(GitHubError::Decode(_)),
        "expected GitHubError::Decode for 2xx malformed JSON, got: {result:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn success_response_dropped_mid_body_is_retried_until_the_budget_is_spent() {
    let expected_attempts =
        usize::try_from(DEFAULT_MAX_RETRIES + 1).expect("DEFAULT_MAX_RETRIES + 1 fits usize");
    let Some((url, counter, handle)) = spawn_mid_stream_drop_server(expected_attempts) else {
        return;
    };

    let client = GitHubClient::with_base_url(test_client(), &url, Clock::System);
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

#[tokio::test]
async fn success_response_over_the_size_cap_is_rejected_after_one_request() {
    let Some(server) = try_spawn_mock_server("github::http").await else {
        return;
    };
    let one_byte_past_the_cap_with_a_matching_content_length =
        vec![b'x'; MAX_GITHUB_RESPONSE_BYTES + 1];
    Mock::given(method("GET"))
        .and(path("/repos/owner/repo"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(one_byte_past_the_cap_with_a_matching_content_length),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(&server);
    let result: Result<RepoInfo, _> = client.get_json("/repos/owner/repo").await;
    assert_matches!(
        result,
        Err(GitHubError::ResponseTooLarge),
        "expected ResponseTooLarge for oversized 2xx body, got: {result:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn request_timeout_408_is_retried_and_the_next_success_is_returned() {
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

    let client = client_at(&server);
    let result: Result<serde_json::Value, _> = client.get_json("/repos/owner/repo").await;
    assert!(
        result.is_ok(),
        "408 should retry once and return the second call's success, got: {result:?}"
    );
}

#[test]
fn error_message_is_the_json_message_field_or_the_plain_body() {
    assert_eq!(
        extract_error_message(r#"{"message": "Not Found"}"#),
        "Not Found"
    );
    assert_eq!(extract_error_message("plain text"), "plain text");
    let long = "猫".repeat(201);
    assert_eq!(extract_error_message(&long), "猫".repeat(200));
    assert_eq!(
        extract_error_message(&serde_json::json!({"message": long}).to_string()),
        long
    );
    for body in [r#"["message"]"#, r#"{"message":false}"#, "null"] {
        assert_eq!(extract_error_message(body), body);
    }
    assert_eq!(
        extract_error_message(r#"{"message":"first","message":"last"}"#),
        "last"
    );
}

#[test]
fn production_base_url_is_https() {
    let url =
        GitHubClient::from_secret(test_client(), None, RetryPolicy::new(0, Clock::System)).base_url;
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("api.github.com"));
}

#[test]
fn request_url_appends_path_and_query_to_the_base() {
    let base = Url::parse(API_BASE).unwrap();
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

#[test]
fn github_path_extension_preserves_base_fragment_and_replaces_query() {
    let base = Url::parse("https://example.org/v3///?stale=1#part").unwrap();
    for (input, wire) in [
        ("A%2FB/雪", "A%252FB/%E9%9B%AA"),
        ("dir/file name", "dir/file%20name"),
        ("x+y&z", "x%2By%26z"),
    ] {
        let encoded = encode_path(input);
        let path = format!("/repos/o/r/contents/{encoded}");
        assert_eq!(
            request_url(&base, &path).as_str(),
            format!("https://example.org/v3{path}#part")
        );
        assert_eq!(
            request_url(&base, &format!("{path}?ref={encoded}")).as_str(),
            format!("https://example.org/v3/repos/o/r/contents/{wire}?ref={wire}#part")
        );
        assert_ne!(base.join(&path).unwrap(), request_url(&base, &path));
    }
}

#[tokio::test]
async fn tree_without_ref_validates_metadata_before_requesting_the_tree() {
    let Some(server) = try_spawn_mock_server("github::tree_metadata").await else {
        return;
    };
    let client = client_at(&server);
    for metadata in [
        r#"{"default_branch":"main"}"#,
        r#"{"full_name":"o/r","html_url":"u","default_branch":"main","stargazers_count":0,"forks_count":0,"open_issues_count":0,"topics":[1]}"#,
        r#"["main"]"#,
    ] {
        server.reset().await;
        mount_get(
            &server,
            "/repos/o/r",
            ResponseTemplate::new(200).set_body_string(metadata),
        )
        .await;
        let (stage, error) = client
            .get_tree(parse_repo("o/r").unwrap(), None)
            .await
            .unwrap_err();
        assert_eq!(stage, "get_repo");
        assert_eq!(error.classify().kind, ErrorCode::Internal);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    let metadata = r#"["o/r",null,"url","main",null,0,0,0,[],null]"#;
    for explicit in [false, true] {
        server.reset().await;
        mount_get(
            &server,
            "/repos/o/r",
            ResponseTemplate::new(200).set_body_string(metadata),
        )
        .await;
        mount_get(
            &server,
            "/repos/o/r/git/trees/main",
            ResponseTemplate::new(200).set_body_string(r#"{"truncated":false,"tree":[]}"#),
        )
        .await;
        let requested = explicit.then(|| GitRef::parse("main".into()).unwrap());
        let (resolved, _) = client
            .get_tree(parse_repo("o/r").unwrap(), requested)
            .await
            .unwrap();
        assert_eq!(resolved.as_str(), "main");
        let requests = server.received_requests().await.unwrap();
        let paths: Vec<_> = requests.iter().map(|r| r.url.path()).collect();
        let expected = ["/repos/o/r", "/repos/o/r/git/trees/main"];
        assert_eq!(paths, &expected[usize::from(explicit)..]);
    }
}
