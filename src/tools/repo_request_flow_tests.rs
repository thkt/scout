use super::test_helpers::*;
use super::*;
use crate::test_support::{
    expect_get, get_route, log_event, mock_server_or_skip, recorded_requests, try_spawn_mock_server,
};
use std::time::Duration;
use wiremock::matchers::{method, query_param};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn github_commands_exit_124_when_the_response_misses_the_deadline() {
    for (name, args) in [
        ("tools::repo_tree_timeout", &["repo-tree", "owner/repo"][..]),
        (
            "tools::repo_read_timeout",
            &["repo-read", "owner/repo", "README.md"],
        ),
        (
            "tools::repo_overview_timeout",
            &["repo-overview", "owner/repo"],
        ),
    ] {
        let Some(server) = try_spawn_mock_server(name).await else {
            continue;
        };
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        let scout =
            scout_with_github_timeout(&server.uri(), &server.uri(), Duration::from_millis(200));
        let err = scout
            .run(cli_command(args.iter().copied()))
            .await
            .unwrap_err();
        assert!(err.message().contains("timed out"), "{err}");
        assert_eq!(err.exit_code(), 124, "{name}");
    }
}

#[tokio::test]
#[tracing_test::traced_test]
async fn repo_read_keeps_known_404_when_optional_hints_reach_the_command_deadline() {
    let server = mock_server_or_skip!("repo_read_hint_deadline");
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
        get_route(route)
            .and(query_param(parameter, value))
            .respond_with(reply)
            .expect(1)
            .mount(&server)
            .await;
    }
    let scout = scout_with_github_timeout(&server.uri(), &server.uri(), Duration::from_millis(250));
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

    let s = scout_with_github(&server.uri(), &server.uri());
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
        let scout = ScoutBuilder {
            github_endpoint: Some(server.uri.clone()),
            ..ScoutBuilder::default()
        }
        .build();
        let result = timeout(
            Duration::from_secs(5),
            scout.run(cli_command(["repo-overview", "owner/repo"])),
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
