use super::test_helpers::*;
use crate::test_support::{
    assert_request_targets, checked_requests, expect_get, json_ok, mock_server_or_skip,
};
use serde_json::json;

#[tokio::test]
async fn repo_read_emits_the_same_encoding_label_in_markdown_and_json() {
    let server = mock_server_or_skip!("tools::repo_read_encoding_hint");
    let scout = scout_with_github(&server.uri());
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
        let mut args = vec!["repo-read", "owner/repo", "test.txt"];
        if let Some(hint) = hint {
            args.extend(["--encoding", hint]);
        }
        let numbered = format!("    1\t{body}");
        let suffix = label.map_or_default(|name| format!(" [encoding: {name}]"));
        let data =
            json!({"path":"test.txt", "total_lines":1, "content":numbered, "encoding":label});
        let targets = [
            "/repos/owner/repo/contents/test.txt",
            "/repos/owner/repo/git/blobs/abc123",
        ];
        for (content, expected) in [
            (Some(base64), &targets[..1]),
            (None, targets.as_slice()),
            (Some(""), targets.as_slice()),
        ] {
            server.reset().await;
            let mut entry = json!({"sha": "abc123"});
            if let Some(inline) = content {
                entry["content"] = json!(inline);
            }
            expect_get(&server, targets[0], 1, json_ok(entry)).await;
            if let [_, blob] = expected {
                expect_get(&server, *blob, 1, json_ok(json!({"content":base64}))).await;
            }
            let result = scout.run_cli(args.iter().copied()).await.unwrap();
            assert_request_targets(&server, expected).await;
            assert_eq!(
                result.markdown(),
                format!("test.txt (1 lines){suffix}\n\n```\n{numbered}\n```")
            );
            assert_eq!(result.data().to_string(), data.to_string());
        }
    }
}

#[tokio::test]
async fn repo_tree_path_filter_excludes_non_matching_files() {
    let server = mock_server_or_skip!("tools::repo_tree_path_filter");

    mount_repo_info(&server).await;

    let tree = json_ok(json!({
        "tree": [
            {"path": "src/main.rs", "type": "blob", "size": 100},
            {"path": "src/lib.rs", "type": "blob", "size": 200},
            {"path": "README.md", "type": "blob", "size": 50},
            {"path": "Cargo.toml", "type": "blob", "size": 80},
        ],
        "truncated": false
    }));
    for branch in ["main", "release%231"] {
        expect_repo_get(
            &server,
            &format!("git/trees/{branch}?recursive=1"),
            tree.clone(),
        )
        .await;
    }

    let s = scout_with_github(&server.uri());
    let result = s
        .run_cli(["repo-tree", "owner/repo", "--path", "src/"])
        .await
        .unwrap();
    assert_eq!(
        result.markdown(),
        "owner/repo (ref: main)\nfiles: 2\n\n```\nsrc/main.rs (100 B)\nsrc/lib.rs (200 B)\n```\n"
    );
    let wire = concat!(
        r#"{"data":{"entries":[{"path":"src/main.rs","size":100,"type":"blob"},"#,
        r#"{"path":"src/lib.rs","size":200,"type":"blob"}],"owner":"owner","ref":"main","#,
        r#""repo":"repo","truncated":false},"degraded":false,"notes":[]}"#
    );
    let expected: serde_json::Value = serde_json::from_str(wire).unwrap();
    assert_eq!(result.data(), &expected["data"]);
    assert_eq!(result.render(true), wire);
    let explicit = s
        .run_cli(["repo-tree", "owner/repo", "--ref", "release#1"])
        .await
        .unwrap();
    assert_eq!(explicit.data()["ref"], "release#1");
    assert_request_targets(
        &server,
        &[
            "/repos/owner/repo",
            "/repos/owner/repo/git/trees/main?recursive=1",
            "/repos/owner/repo/git/trees/release%231?recursive=1",
        ],
    )
    .await;
}

#[tokio::test]
async fn invalid_repo_options_fail_before_any_request() {
    let server = mock_server_or_skip!("invalid_repo_options");
    let scout = scout_with_github(&server.uri());
    let read = ["repo-read", "owner/repo", "missing.txt", "--ref", "main"];
    let tree = ["repo-tree", "owner/repo", "--ref", "main"];
    for (cmd, option, expected) in [
        (&read[..3], ["--ref", "release?1"], "Invalid ref: release?1"),
        (&tree[..2], ["--ref", "release?1"], "Invalid ref: release?1"),
        (tree.as_slice(), ["--pattern", "["], "Invalid glob pattern:"),
        (
            read.as_slice(),
            ["--encoding", "not-a-charset"],
            "Unknown encoding: 'not-a-charset'. Valid examples: utf-8, shift_jis, euc-jp, gbk",
        ),
        (
            read.as_slice(),
            ["--lines", "not-a-range"],
            "Invalid line range: 'not-a-range'",
        ),
    ] {
        let err = scout
            .run_cli(cmd.iter().copied().chain(option))
            .await
            .unwrap_err();
        assert_eq!(err.error_kind().exit_code(), 65, "{err}");
        assert!(err.message().starts_with(expected), "{err}");
    }
    checked_requests(&server, 0).await;
}
