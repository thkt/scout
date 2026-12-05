use crate::classify::Classify;
use crate::test_support::{
    assert_request_targets, bytes_ok, checked_requests, expect_retried_get, json_ok,
    mock_server_or_skip, mount_get, test_client, with_dropped_body,
};
use std::assert_matches;

use super::*;
use crate::envelope::ErrorCode;
use wiremock::{MockServer, ResponseTemplate};

fn client_at(server: &MockServer) -> GitHubClient {
    GitHubClient::with_base_url(test_client(), &server.uri(), RetryPolicy::DEFAULT)
}

#[tokio::test]
async fn get_contents_on_a_directory_is_a_data_error_not_internal() {
    let server = mock_server_or_skip!("github::get_contents_dir");
    mount_get(
        &server,
        "/repos/owner/repo/contents/src",
        json_ok(serde_json::json!([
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
    let server = mock_server_or_skip!("github::rate_limits");
    for (status, headers, now, delay) in [
        (429, &[][..], 1000, None),
        (429, &[(RESET, "1000300")], 1_000_000, Some(300)),
        (403, &[(REMAINING, "0")], 1000, None),
        (403, &[], 1000, None),
        (403, &[(REMAINING, "50"), (RETRY, "7")], 1000, Some(7)),
        (403, &[(REMAINING, "0"), (RESET, "1060")], 1000, Some(60)),
        (429, &[(RESET, "100")], 200, Some(0)),
        (429, &[(RESET, "18446744073709551615")], u64::MAX, Some(0)),
        (429, &[(RETRY, "30")], 1000, Some(30)),
        (429, &[(RETRY, "303")], 1000, Some(303)),
        (429, &[(RETRY, "2"), (RESET, "1009")], 1000, Some(2)),
        (
            403,
            &[(REMAINING, "7"), (RETRY, "2"), (RESET, "1009")],
            1000,
            Some(2),
        ),
        (
            403,
            &[(REMAINING, "unknown"), (RETRY, "bad"), (RESET, "1009")],
            1000,
            Some(9),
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
        let retry = RetryPolicy::new(1).at_time(now);
        let client = GitHubClient::with_base_url(test_client(), &server.uri(), retry);
        let err = client
            .get_json::<RepoInfo>("/repos/owner/repo")
            .await
            .unwrap_err();
        assert_matches!(
            err,
            GitHubError::RateLimited { retry_after } if retry_after == delay,
            "{status} {headers:?}: {err:?}"
        );
        let attempts = if delay.is_some_and(|seconds| seconds > 300) {
            1
        } else {
            2
        };
        checked_requests(&server, attempts).await;
    }
    assert!(
        logs_contain("delay_ms=30000"),
        "the scheduler's own delay is checked because network I/O can also advance paused time"
    );
}

#[tokio::test(start_paused = true)]
async fn http_failures_keep_their_payload_and_only_server_errors_are_retried() {
    let server = mock_server_or_skip!("github::http_failures");
    let client = client_at(&server);
    const REPO: &str = "/repos/owner/repo";
    let message = |code, body| {
        ResponseTemplate::new(code).set_body_json(serde_json::json!({"message": body}))
    };
    let malformed = ResponseTemplate::new(200).set_body_string("{not valid json");
    let oversized = bytes_ok(vec![b'x'; MAX_GITHUB_RESPONSE_BYTES + 1]);
    for (route, response, attempts, kind) in [
        (REPO, ResponseTemplate::new(404), 1, "missing"),
        (
            REPO,
            message(403, "access denied").insert_header("x-ratelimit-remaining", "50"),
            1,
            "forbidden",
        ),
        ("/test", message(500, "internal server error"), 3, "server"),
        (REPO, malformed, 1, "decode"),
        (REPO, oversized, 1, "size"),
    ] {
        server.reset().await;
        mount_get(&server, route, response).await;
        let err = client.get_json::<RepoInfo>(route).await.unwrap_err();
        match (kind, err) {
            ("missing", GitHubError::NotFound(path)) => assert_eq!(path, route),
            ("forbidden", GitHubError::Forbidden(msg)) => assert_eq!(msg, "access denied"),
            ("server", GitHubError::Api { code: 500, message }) => {
                assert_eq!(message, "internal server error")
            }
            ("decode", GitHubError::Decode(_)) | ("size", GitHubError::ResponseTooLarge) => {}
            (_, err) => panic!("unexpected {kind} error: {err:?}"),
        }
        let requests = checked_requests(&server, attempts).await;
        assert!(
            requests
                .iter()
                .all(|r| r.method == reqwest::Method::GET && r.url.path() == route)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn success_response_dropped_mid_body_is_retried_until_the_budget_is_spent() {
    let expected_attempts = usize::try_from(RetryPolicy::DEFAULT.max_retries + 1)
        .expect("default attempt count fits usize");
    with_dropped_body(expected_attempts, async |url| {
        let client = GitHubClient::with_base_url(test_client(), &url, RetryPolicy::DEFAULT);
        let result = client.get_json::<RepoInfo>("/repos/owner/repo").await;
        assert_matches!(result, Err(GitHubError::Network(_)));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn request_timeout_408_is_retried_and_the_next_success_is_returned() {
    let server = mock_server_or_skip!("github::http_408_retry");
    let timeout =
        ResponseTemplate::new(408).set_body_json(serde_json::json!({"message": "timeout"}));
    let success = serde_json::json!({"id": 1});
    let path = "/repos/owner/repo";
    expect_retried_get(&server, path, timeout, success.clone()).await;
    let payload: serde_json::Value = client_at(&server).get_json(path).await.unwrap();
    assert_eq!(payload, success);
}

#[test]
fn error_message_is_the_json_message_field_or_the_plain_body() {
    let long = "猫".repeat(201);
    let object = serde_json::json!({"message": long}).to_string();
    for (body, message) in [
        (r#"{"message": "Not Found"}"#, "Not Found"),
        (r#"{"message":"first","message":"last"}"#, "last"),
        (&object, long.as_str()),
        (&long, &"猫".repeat(200)),
    ] {
        assert_eq!(extract_error_message(body), message);
    }
    for body in [
        "plain text",
        r#"["message"]"#,
        r#"{"message":false}"#,
        "null",
    ] {
        assert_eq!(extract_error_message(body), body);
    }
}

#[test]
fn production_base_url_is_https() {
    let url = GitHubClient::from_secret(test_client(), None, RetryPolicy::new(0)).base_url;
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("api.github.com"));
}

#[test]
fn request_url_appends_path_and_query_to_the_base() {
    let base = Url::parse(API_BASE).unwrap();
    let path = encode_path("dir/a b#c%.rs");
    let ref_ = encode_path("feature/x y#%+é@[];=&\\");
    let wire_ref = "feature/x%20y%23%25%2B%C3%A9%40%5B%5D%3B%3D%26%5C";
    let issues = "issues?state=open&sort=updated&direction=desc&per_page=30";
    for (input, expected) in [
        (
            format!("contents/{path}?ref={ref_}"),
            format!("contents/dir/a%20b%23c%25.rs?ref={wire_ref}"),
        ),
        (
            format!("git/trees/{ref_}?recursive=1"),
            format!("git/trees/{wire_ref}?recursive=1"),
        ),
        (issues.into(), issues.into()),
        ("contents/a/../b/./c".into(), "contents/b/c".into()),
    ] {
        let url = request_url(&base, &format!("/repos/o/r/{input}"));
        assert_eq!(
            url.as_str(),
            format!("https://api.github.com/repos/o/r/{expected}")
        );
    }
    let local = "http://127.0.0.1:1234";
    let url = request_url(&Url::parse(local).unwrap(), "/repos/o/r");
    assert_eq!(url.as_str(), format!("{local}/repos/o/r"));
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
    let server = mock_server_or_skip!("github::tree_metadata");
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
        checked_requests(&server, 1).await;
    }

    for (explicit, branch, encoded) in [
        (true, "main", "main"),
        (false, "main", "main"),
        (false, "release?1", "release%3F1"),
    ] {
        server.reset().await;
        let tree = format!("/repos/o/r/git/trees/{encoded}");
        let metadata = serde_json::json!(["o/r", null, "url", branch, null, 0, 0, 0, [], null]);
        mount_get(&server, "/repos/o/r", json_ok(metadata)).await;
        mount_get(
            &server,
            &tree,
            json_ok(serde_json::json!({"truncated":false,"tree":[]})),
        )
        .await;
        let requested = explicit.then(|| GitRef::parse(branch.into()).unwrap());
        let (resolved, _) = client
            .get_tree(parse_repo("o/r").unwrap(), requested)
            .await
            .unwrap();
        assert_eq!(resolved, branch);
        let endpoint = format!("{tree}?recursive=1");
        let expected = ["/repos/o/r", &endpoint];
        assert_request_targets(&server, &expected[usize::from(explicit)..]).await;
    }
}
