mod common;

use tokio::io::AsyncWriteExt;

#[tokio::test]
async fn stdin_overflow_is_reported_before_missing_search_credentials() {
    for size in [1_048_576, 1_048_577] {
        let mut cmd = common::scout_with_clean_env();
        cmd.env("RUST_LOG", "scout::tools::query=info")
            .args(["--json", "search"]);
        let mut child = common::spawn_piped(cmd);
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&vec![b'a'; size]).await.unwrap();
        drop(stdin);
        let output = child.wait_with_output().await.unwrap();
        let error = common::assert_cli_failure(&output, 64, "USAGE_ERROR", "stdin size boundary");
        assert_eq!(error["retryable"], false);
        let message = error["message"].as_str().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let within_limit = size == 1_048_576;
        assert_eq!(
            stderr.contains("queries="),
            within_limit,
            "{size}: {stderr}"
        );
        if within_limit {
            assert!(message.contains("BRAVE_SEARCH_API_KEY"), "{message}");
        } else {
            let message = message.to_ascii_lowercase();
            assert!(message.contains("stdin"), "{message}");
            assert!(message.contains("1 mib"), "{message}");
            assert!(!message.contains("brave_search_api_key"), "{message}");
        }
    }
}
