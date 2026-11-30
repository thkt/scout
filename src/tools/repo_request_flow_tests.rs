use super::test_helpers::*;
use super::*;
use crate::test_support::try_spawn_mock_server;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

async fn assert_github_timeout(test_name: &str, command: Command) {
    let Some(server) = try_spawn_mock_server(test_name).await else {
        return;
    };

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;

    let scout = scout_with_github_timeout(&server.uri(), &server.uri(), Duration::from_millis(200));
    let err = scout
        .run(command)
        .await
        .expect_err("slow GitHub must trip the outer github_timeout");
    assert!(err.message().contains("timed out"), "{}", err.message());
    assert_eq!(err.exit_code(), 124);
}

/// [T-TS020] Slow repo-tree requests return the command's timeout error.
#[tokio::test]
async fn run_repo_tree_times_out_on_slow_github() {
    let cmd = Command::RepoTree(RepoTreeParams {
        repository: Some("owner/repo".into()),
        ref_: None,
        path: None,
        pattern: None,
    });

    assert_github_timeout("tools::t_185", cmd).await;
}

/// [T-TS021] Slow repo-read requests return the command's timeout error.
#[tokio::test]
async fn run_repo_read_times_out_on_slow_github() {
    let cmd = Command::RepoRead(RepoReadParams {
        repository: Some("owner/repo".into()),
        path: Some("README.md".into()),
        ref_: None,
        lines: None,
        encoding: None,
    });

    assert_github_timeout("tools::t_185_read", cmd).await;
}

/// [T-TS022] Slow repo-overview requests return the command's timeout error.
#[tokio::test]
async fn run_repo_overview_times_out_on_slow_github() {
    let cmd = Command::RepoOverview(RepoOverviewParams {
        repository: Some("owner/repo".into()),
    });

    assert_github_timeout("tools::t_185_overview", cmd).await;
}

/// [T-TS009]
#[tokio::test]
async fn repo_overview_404_skips_remaining_apis() {
    let Some(server) = try_spawn_mock_server("tools::t_001").await else {
        return;
    };

    Mock::given(method("GET"))
        .and(path("/repos/owner/nonexistent"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let s = scout_with_github(&server.uri(), &server.uri());
    let params = RepoOverviewParams {
        repository: Some("owner/nonexistent".into()),
    };

    let err = s.run(Command::RepoOverview(params)).await.unwrap_err();
    assert_eq!(err.exit_code(), 66);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// [T-TS010] [T-HP001] All optional requests must be in flight together.
/// If README needs a blob, the lists wait for its request and the blob waits
/// for theirs: either sequential scheduling mistake stalls this fixture.
#[tokio::test]
async fn repo_overview_parallel_after_get_repo() {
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
        let mut routes = vec![
            (
                REPO,
                json!({
                    "full_name":"owner/repo", "description":null, "html_url":"https://github.com/owner/repo",
                    "default_branch":"main", "language":(!inline).then_some("Rust"),
                    "stargazers_count":u8::from(!inline), "forks_count":0, "open_issues_count":0, "license":null
                }),
                &[][..],
            ),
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
        let scout = ScoutBuilder::for_test()
            .with_github_endpoint(&server.uri)
            .build();
        let result = timeout(
            Duration::from_secs(5),
            scout.run(Command::RepoOverview(RepoOverviewParams {
                repository: Some("owner/repo".into()),
            })),
        )
        .await
        .expect("independent requests must progress together")
        .unwrap();
        assert!(result.markdown().contains("README body"));
        let wire = serde_json::to_value(result.into_envelope()).unwrap();
        assert_eq!(wire["degraded"], false);
        assert_eq!(wire["data"]["readme"], "README body");
        for field in ["issues", "pulls", "releases"] {
            assert_eq!(wire["data"][field], json!([]));
        }
    }
}
