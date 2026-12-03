use super::test_helpers::*;
use super::*;
use crate::test_support::try_spawn_mock_server;
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn repo_read_emits_the_same_encoding_label_in_markdown_and_json() {
    let Some(server) = try_spawn_mock_server("tools::repo_read_encoding_hint").await else {
        return;
    };
    let scout = scout_with_github("http://localhost:0", &server.uri());
    for (base64, hint, body, label) in [
        (
            "Y2Fm6Q==",
            Some("windows-1252"),
            "café",
            Some("windows-1252"),
        ),
        ("QQ==", None, "A", None),
        ("77u/QQ==", None, "A", Some("utf-8")),
        ("77u/QQ==", Some("utf8"), "\u{feff}A", Some("utf-8")),
    ] {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/repos/owner/repo/contents/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "sha": "abc123", "content": base64
            })))
            .mount(&server)
            .await;

        let result = scout
            .run(Command::RepoRead(RepoReadParams {
                repository: Some("owner/repo".into()),
                path: Some("test.txt".into()),
                ref_: None,
                lines: None,
                encoding: hint.map(str::to_owned),
            }))
            .await
            .unwrap();
        let suffix = label.map_or_default(|name| format!(" [encoding: {name}]"));
        assert_eq!(
            result.markdown(),
            format!("test.txt (1 lines){suffix}\n\n```\n    1\t{body}\n```")
        );
        assert_eq!(
            result.data().to_string(),
            serde_json::json!({
                "path": "test.txt",
                "total_lines": 1,
                "content": format!("    1\t{body}"),
                "encoding": label,
            })
            .to_string()
        );
    }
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
    assert_eq!(
        result.markdown(),
        "owner/repo (ref: main)\nfiles: 2\n\n```\nsrc/main.rs (100 B)\nsrc/lib.rs (200 B)\n```\n"
    );
    assert_eq!(
        result.data(),
        &serde_json::json!({
            "owner": "owner", "repo": "repo", "ref": "main", "truncated": false,
            "entries": [
                {"path": "src/main.rs", "type": "blob", "size": 100},
                {"path": "src/lib.rs", "type": "blob", "size": 200}
            ]
        })
    );
    assert_eq!(
        result.clone().render(true),
        concat!(
            r#"{"data":{"entries":[{"path":"src/main.rs","size":100,"type":"blob"},"#,
            r#"{"path":"src/lib.rs","size":200,"type":"blob"}],"owner":"owner","ref":"main","#,
            r#""repo":"repo","truncated":false},"degraded":false,"notes":[]}"#
        )
    );
    let explicit = s
        .repo_tree(RepoTreeParams {
            repository: Some("owner/repo".into()),
            ref_: Some("release#1".into()),
            path: None,
            pattern: None,
        })
        .await
        .unwrap();
    assert_eq!(explicit.data()["ref"], "release#1");
    let requests = server.received_requests().await.unwrap();
    let routes: Vec<_> = requests
        .iter()
        .map(|r| &r.url[url::Position::BeforePath..])
        .collect();
    assert_eq!(
        routes,
        [
            "/repos/owner/repo",
            "/repos/owner/repo/git/trees/main?recursive=1",
            "/repos/owner/repo/git/trees/release%231?recursive=1",
        ]
    );
}

#[tokio::test]
async fn invalid_repo_options_fail_before_any_request() {
    let Some(server) = try_spawn_mock_server("invalid_repo_options").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let scout = scout_with_github("http://localhost:0", &server.uri());
    let read = |lines: Option<&str>, encoding: Option<&str>| {
        Command::RepoRead(RepoReadParams {
            repository: Some("owner/repo".into()),
            path: Some("missing.txt".into()),
            ref_: Some("main".into()),
            lines: lines.map(str::to_owned),
            encoding: encoding.map(str::to_owned),
        })
    };
    let tree = Command::RepoTree(RepoTreeParams {
        repository: Some("owner/repo".into()),
        ref_: Some("main".into()),
        path: None,
        pattern: Some("[".into()),
    });
    for (cmd, expected) in [
        (tree, "Invalid glob pattern:"),
        (
            read(None, Some("not-a-charset")),
            "Unknown encoding: 'not-a-charset'. Valid examples: utf-8, shift_jis, euc-jp, gbk",
        ),
        (
            read(Some("not-a-range"), None),
            "Invalid line range: 'not-a-range'",
        ),
    ] {
        let err = scout.run(cmd).await.unwrap_err();
        assert_eq!(err.exit_code(), 65, "{err}");
        assert!(err.message().starts_with(expected), "{err}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
