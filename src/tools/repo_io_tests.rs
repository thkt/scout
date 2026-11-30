use super::test_helpers::*;
use super::*;
use crate::test_support::try_spawn_mock_server;
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn repo_read_decodes_windows_1252_content_with_an_encoding_hint() {
    let Some(server) = try_spawn_mock_server("tools::repo_read_encoding_hint").await else {
        return;
    };

    let windows_1252_b64 = "Y2Fm6SBjcuhtZSBicvts6WUg4CBsYSBmcmFu52Fpc2UsIGTpauAgdnU=";

    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/owner/repo/contents/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sha": "abc123",
            "content": windows_1252_b64
        })))
        .mount(&server)
        .await;

    let s = scout_with_github("http://localhost:0", &server.uri());
    let params = RepoReadParams {
        repository: Some("owner/repo".into()),
        path: Some("test.txt".into()),
        ref_: None,
        lines: None,
        encoding: Some("windows-1252".into()),
    };

    let result = s.repo_read(params).await.unwrap();
    assert!(
        result.markdown().contains("café crème brûlée"),
        "output should contain the decoded windows-1252 text, got: {result:?}"
    );
    assert!(
        result.markdown().contains("[encoding: windows-1252]"),
        "header should include encoding label, got: {result:?}"
    );
}

#[tokio::test]
async fn repo_tree_path_filter_excludes_non_matching_files() {
    let Some(server) = try_spawn_mock_server("tools::repo_tree_path_filter").await else {
        return;
    };

    mount_repo_info(&server).await;

    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/owner/repo/git/trees/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tree": [
                {"path": "src/main.rs", "type": "blob", "size": 100},
                {"path": "src/lib.rs", "type": "blob", "size": 200},
                {"path": "README.md", "type": "blob", "size": 50},
                {"path": "Cargo.toml", "type": "blob", "size": 80},
            ],
            "truncated": false
        })))
        .mount(&server)
        .await;

    let s = scout_with_github("http://localhost:0", &server.uri());
    let params = RepoTreeParams {
        repository: Some("owner/repo".into()),
        ref_: None,
        path: Some("src/".into()),
        pattern: None,
    };

    let result = s.repo_tree(params).await.unwrap();
    assert!(
        result.markdown().contains("src/main.rs"),
        "path filter should include src/main.rs, got:\n{result:?}"
    );
    assert!(
        !result.markdown().contains("README.md"),
        "path filter should exclude README.md, got:\n{result:?}"
    );
    assert!(
        !result.markdown().contains("Cargo.toml"),
        "path filter should exclude Cargo.toml, got:\n{result:?}"
    );
}

#[tokio::test]
async fn repo_read_invalid_line_range_fails_before_any_request() {
    let Some(server) = try_spawn_mock_server("tools::repo_read_invalid_line_range").await else {
        return;
    };

    let s = scout_with_github("http://localhost:0", &server.uri());
    let params = RepoReadParams {
        repository: Some("owner/repo".into()),
        path: Some("test.txt".into()),
        ref_: None,
        lines: Some("not-a-range".into()),
        encoding: None,
    };

    let err = s
        .repo_read(params)
        .await
        .expect_err("a malformed --lines must fail");

    assert!(
        err.message().contains("not-a-range"),
        "error should name the offending range, got: {}",
        err.message()
    );
    let requests = server.received_requests().await.unwrap_or_default();
    assert!(
        requests.is_empty(),
        "no GitHub request should be made for a range that cannot parse, got {} request(s)",
        requests.len()
    );
}
