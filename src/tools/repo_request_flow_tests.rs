use super::test_helpers::*;
use super::*;
use crate::test_support::try_spawn_mock_server;
use std::time::Duration;
use wiremock::matchers::{method, path, query_param};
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

#[tokio::test]
async fn repo_tree_exits_124_when_github_answers_after_the_timeout() {
    let cmd = Command::RepoTree(RepoTreeParams {
        repository: Some("owner/repo".into()),
        ref_: None,
        path: None,
        pattern: None,
    });

    assert_github_timeout("tools::repo_tree_timeout", cmd).await;
}

#[tokio::test]
async fn repo_read_exits_124_when_github_answers_after_the_timeout() {
    let cmd = Command::RepoRead(RepoReadParams {
        repository: Some("owner/repo".into()),
        path: Some("README.md".into()),
        ref_: None,
        lines: None,
        encoding: None,
    });

    assert_github_timeout("tools::repo_read_timeout", cmd).await;
}

#[tokio::test]
#[tracing_test::traced_test]
async fn repo_read_keeps_known_404_when_optional_hints_reach_the_command_deadline() {
    let Some(server) = try_spawn_mock_server("repo_read_hint_deadline").await else {
        return;
    };
    for (route, parameter, value, reply) in [
        (
            "/repos/owner/repo/contents/REDME.md",
            "ref",
            "feature",
            ResponseTemplate::new(404),
        ),
        (
            "/repos/owner/repo/git/trees/feature",
            "recursive",
            "1",
            ResponseTemplate::new(200).set_delay(Duration::from_secs(30)),
        ),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .and(query_param(parameter, value))
            .respond_with(reply)
            .expect(1)
            .mount(&server)
            .await;
    }
    let scout = scout_with_github_timeout(&server.uri(), &server.uri(), Duration::from_millis(250));
    let cmd = Command::RepoRead(RepoReadParams {
        repository: Some("owner/repo".into()),
        path: Some("REDME.md".into()),
        ref_: Some("feature".into()),
        lines: None,
        encoding: None,
    });
    let err = timeout(Duration::from_secs(2), scout.run(cmd))
        .await
        .expect("the command deadline also bounds the optional lookup")
        .unwrap_err();
    assert_eq!(err.exit_code(), 66);
    assert_eq!(err.message(), "Not found: REDME.md");
    assert!(err.candidates().is_empty());
    assert!(logs_contain("command timed out"));
    assert!(logs_contain("repo-read"));
    server.verify().await;
}

#[tokio::test]
async fn repo_overview_exits_124_when_github_answers_after_the_timeout() {
    let cmd = Command::RepoOverview(RepoOverviewParams {
        repository: Some("owner/repo".into()),
    });

    assert_github_timeout("tools::repo_overview_timeout", cmd).await;
}

#[tokio::test]
async fn repo_overview_of_a_missing_repo_exits_66_after_one_request() {
    let Some(server) = try_spawn_mock_server("tools::repo_overview_missing_repo").await else {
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
        let wire = serde_json::to_value(result).unwrap();
        assert_eq!(wire["degraded"], false);
        assert_eq!(wire["data"]["readme"], "README body");
        for field in ["issues", "pulls", "releases"] {
            assert_eq!(wire["data"][field], json!([]));
        }
    }
}
