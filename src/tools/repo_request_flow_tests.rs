use super::test_helpers::*;
use super::*;
use crate::test_support::{
    any_path, checked_requests, expect_get, expect_route, json_ok, log_event, mock_server_or_skip,
    ok_after_secs, repo_metadata,
};
use std::time::Duration;
use wiremock::ResponseTemplate;

#[tokio::test]
async fn github_commands_exit_124_when_the_response_misses_the_deadline() {
    let server = mock_server_or_skip!("github_command_deadline");
    expect_route(&server, any_path("GET"), 3, ok_after_secs(30)).await;
    let mut scout = scout_with_github(&server.uri());
    scout.config.github_timeout = Duration::from_millis(200);
    for args in [
        &["repo-tree", "owner/repo"][..],
        &["repo-read", "owner/repo", "README.md"],
        &["repo-overview", "owner/repo"],
    ] {
        let err = scout.run_cli(args.iter().copied()).await.unwrap_err();
        assert!(err.message().contains("timed out"), "{err}");
        assert_eq!(err.error_kind().exit_code(), 124, "{args:?}");
    }
}

#[tokio::test]
#[tracing_test::traced_test]
async fn repo_read_keeps_known_404_when_optional_hints_reach_the_command_deadline() {
    let server = mock_server_or_skip!("repo_read_hint_deadline");
    expect_repo_get(
        &server,
        "contents/REDME.md?ref=feature",
        ResponseTemplate::new(404),
    )
    .await;
    expect_repo_get(&server, "git/trees/feature?recursive=1", ok_after_secs(30)).await;
    let mut scout = scout_with_github(&server.uri());
    scout.config.github_timeout = Duration::from_millis(250);
    let read = scout.run_cli(["repo-read", "owner/repo", "REDME.md", "--ref", "feature"]);
    let err = timeout(Duration::from_secs(2), read)
        .await
        .expect("the command deadline also bounds the optional lookup")
        .unwrap_err();
    assert_missing_path(&err, "REDME.md", &[]);
    logs_assert(log_event(["command timed out", "repo-read"]));
    server.verify().await;
}

#[tokio::test]
async fn missing_blob_after_a_successful_contents_request_keeps_its_error_and_skips_hints() {
    let server = mock_server_or_skip!("repo_read_missing_blob");
    expect_repo_get(
        &server,
        "contents/README.md",
        json_ok(serde_json::json!({"sha": "abc", "content": ""})),
    )
    .await;
    expect_repo_get(&server, "git/blobs/abc", ResponseTemplate::new(404)).await;
    let err = scout_with_github(&server.uri())
        .run_cli(["repo-read", "owner/repo", "README.md"])
        .await
        .unwrap_err();
    assert_missing_path(&err, "/repos/owner/repo/git/blobs/abc", &[]);
    checked_requests(&server, 2).await;
}

#[tokio::test]
async fn repo_overview_of_a_missing_repo_exits_66_after_one_request() {
    let server = mock_server_or_skip!("tools::repo_overview_missing_repo");

    expect_get(
        &server,
        "/repos/owner/nonexistent",
        1,
        ResponseTemplate::new(404),
    )
    .await;

    let s = scout_with_github(&server.uri());
    let err = s
        .run_cli(["repo-overview", "owner/nonexistent"])
        .await
        .unwrap_err();
    assert_eq!(err.error_kind().exit_code(), 66);
    checked_requests(&server, 1).await;
}

#[tokio::test]
async fn repo_overview_requests_readme_and_lists_concurrently_after_the_repo() {
    use crate::test_support::http_fixture::with_routes;
    use serde_json::json;

    const REPO: &str = "/repos/owner/repo";
    const README: &str = "/repos/owner/repo/readme";
    const BLOB: &str = "/repos/owner/repo/git/blobs/readme";
    const SECTIONS: [&str; 4] = [
        README,
        "/repos/owner/repo/issues",
        "/repos/owner/repo/pulls",
        "/repos/owner/repo/releases",
    ];
    const BODY: &str = "UkVBRE1FIGJvZHk=";

    let pull = json!({"number":7,"title":"Fix tests","html_url":"https://github.com/o/r/pull/7","draft":true,"user":null});
    let release = json!({"tag_name":"v1","name":"Stable","html_url":"https://github.com/o/r/releases/tag/v1","published_at":null,"prerelease":false});
    let empty = [json!([]), json!([]), json!([])];
    for (inline, lists) in [
        (true, empty.clone()),
        (false, empty),
        (true, [json!([]), json!([pull]), json!([release])]),
    ] {
        let mut metadata = repo_metadata("owner/repo");
        if !inline {
            metadata["language"] = json!("Rust");
            metadata["stargazers_count"] = json!(1);
        }
        let mut routes = vec![
            (REPO, metadata.clone(), &[][..]),
            (
                README,
                json!({"sha":"readme","content":inline.then_some(BODY)}),
                if inline { &SECTIONS[..] } else { &[][..] },
            ),
        ];
        if !inline {
            routes.push((BLOB, json!({"content":BODY}), &SECTIONS[..]));
        }
        for (endpoint, rows) in SECTIONS[1..].iter().zip(&lists) {
            routes.push((
                *endpoint,
                rows.clone(),
                if inline { &SECTIONS[..] } else { &[BLOB][..] },
            ));
        }
        let command = ["repo-overview", "owner/repo"];
        let fetch = with_routes(&routes, async |uri| {
            scout_with_github(&uri).run_cli(command).await
        });
        let result = timeout(Duration::from_secs(5), fetch)
            .await
            .expect("independent requests must progress together")
            .unwrap();
        assert!(result.markdown().contains("README body"));
        let wire = serde_json::to_value(result).unwrap();
        metadata["topics"] = json!([]);
        assert_eq!(wire["data"]["repository"], metadata);
        assert_eq!(wire["degraded"], false);
        assert_eq!(wire["data"]["readme"], "README body");
        for (field, expected) in ["issues", "pulls", "releases"].into_iter().zip(lists) {
            assert_eq!(wire["data"][field], expected);
        }
    }
}
