use super::test_helpers::*;
use crate::test_support::{json_ok, mock_server_or_skip, recorded_requests};
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn repo_read_emits_the_same_encoding_label_in_markdown_and_json() {
    let server = mock_server_or_skip!("tools::repo_read_encoding_hint");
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
            .respond_with(json_ok(serde_json::json!({
                "sha": "abc123", "content": base64
            })))
            .mount(&server)
            .await;

        let mut args = vec!["repo-read", "owner/repo", "test.txt"];
        if let Some(hint) = hint {
            args.extend(["--encoding", hint]);
        }
        let result = scout.run(cli_command(args)).await.unwrap();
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
    let server = mock_server_or_skip!("tools::repo_tree_path_filter");

    mount_repo_info(&server).await;

    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/owner/repo/git/trees/"))
        .respond_with(json_ok(serde_json::json!({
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
    let result = s
        .run(cli_command(["repo-tree", "owner/repo", "--path", "src/"]))
        .await
        .unwrap();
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
        .run(cli_command([
            "repo-tree",
            "owner/repo",
            "--ref",
            "release#1",
        ]))
        .await
        .unwrap();
    assert_eq!(explicit.data()["ref"], "release#1");
    let requests = recorded_requests(&server).await;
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
    let server = mock_server_or_skip!("invalid_repo_options");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let scout = scout_with_github("http://localhost:0", &server.uri());
    let read = |flag, value| {
        cli_command([
            "repo-read",
            "owner/repo",
            "missing.txt",
            "--ref",
            "main",
            flag,
            value,
        ])
    };
    for (cmd, expected) in [
        (
            cli_command(["repo-tree", "owner/repo", "--ref", "main", "--pattern", "["]),
            "Invalid glob pattern:",
        ),
        (
            read("--encoding", "not-a-charset"),
            "Unknown encoding: 'not-a-charset'. Valid examples: utf-8, shift_jis, euc-jp, gbk",
        ),
        (
            read("--lines", "not-a-range"),
            "Invalid line range: 'not-a-range'",
        ),
    ] {
        let err = scout.run(cmd).await.unwrap_err();
        assert_eq!(err.exit_code(), 65, "{err}");
        assert!(err.message().starts_with(expected), "{err}");
    }
    assert!(recorded_requests(&server).await.is_empty());
}
