use super::test_helpers::*;
use super::*;
use crate::test_support::{
    expect_get, log_event, mock_server_or_skip, recorded_requests, repo_metadata,
};
use std::time::Duration;
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn github_commands_exit_124_when_the_response_misses_the_deadline() {
    let server = mock_server_or_skip!("github_command_deadline");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .expect(3)
        .mount(&server)
        .await;
    let mut scout = scout_with_github(server.uri());
    scout.config.github_timeout = Duration::from_millis(200);
    for args in [
        &["repo-tree", "owner/repo"][..],
        &["repo-read", "owner/repo", "README.md"],
        &["repo-overview", "owner/repo"],
    ] {
        let err = scout
            .run(cli_command(args.iter().copied()))
            .await
            .unwrap_err();
        assert!(err.message().contains("timed out"), "{err}");
        assert_eq!(err.exit_code(), 124, "{args:?}");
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
    expect_repo_get(
        &server,
        "git/trees/feature?recursive=1",
        ResponseTemplate::new(200).set_delay(Duration::from_secs(30)),
    )
    .await;
    let mut scout = scout_with_github(server.uri());
    scout.config.github_timeout = Duration::from_millis(250);
    let cmd = cli_command(["repo-read", "owner/repo", "REDME.md", "--ref", "feature"]);
    let err = timeout(Duration::from_secs(2), scout.run(cmd))
        .await
        .expect("the command deadline also bounds the optional lookup")
        .unwrap_err();
    assert_eq!(err.exit_code(), 66);
    assert_eq!(err.message(), "Not found: REDME.md");
    assert!(err.candidates().is_empty());
    logs_assert(log_event(["command timed out", "repo-read"]));
    server.verify().await;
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

    let s = scout_with_github(server.uri());
    let err = s
        .run(cli_command(["repo-overview", "owner/nonexistent"]))
        .await
        .unwrap_err();
    assert_eq!(err.exit_code(), 66);
    assert_eq!(recorded_requests(&server).await.len(), 1);
}

#[tokio::test]
async fn repo_overview_requests_readme_and_lists_concurrently_after_the_repo() {
    use crate::test_support::http_fixture::HttpFixture;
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

    for inline in [true, false] {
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
        for endpoint in &SECTIONS[1..] {
            routes.push((
                *endpoint,
                json!([]),
                if inline { &SECTIONS[..] } else { &[BLOB][..] },
            ));
        }
        let server = HttpFixture::start(&routes).await;
        let scout = scout_with_github(server.uri.clone());
        let result = timeout(
            Duration::from_secs(5),
            scout.run(cli_command(["repo-overview", "owner/repo"])),
        )
        .await
        .expect("independent requests must progress together")
        .unwrap();
        assert!(result.markdown().contains("README body"));
        let wire = serde_json::to_value(result).unwrap();
        metadata["topics"] = json!([]);
        assert_eq!(wire["data"]["repository"], metadata);
        assert_eq!(wire["degraded"], false);
        assert_eq!(wire["data"]["readme"], "README body");
        for field in ["issues", "pulls", "releases"] {
            assert_eq!(wire["data"][field], json!([]));
        }
    }
}
