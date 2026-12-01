mod common;

use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[tokio::test]
async fn stdin_overflow_is_reported_before_missing_search_credentials() {
    for size in [1_048_576, 1_048_577] {
        let mut child = Command::from(common::scout_with_clean_env())
            .env("RUST_LOG", "scout::tools::query=info")
            .args(["--json", "search"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&vec![b'a'; size]).await.unwrap();
        drop(stdin);
        let output = child.wait_with_output().await.unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let envelope = common::parse_envelope(&output, "stdin size boundary");
        let message = envelope["error"]["message"].as_str().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if size == 1_048_576 {
            assert!(
                stderr.contains("query="),
                "the normal control must reach the search entry log"
            );
            assert_eq!(output.status.code(), Some(64));
            assert_eq!(envelope["error"]["code"], "USAGE_ERROR");
            assert!(message.contains("BRAVE_SEARCH_API_KEY"), "{message}");
        } else {
            assert!(
                !stderr.contains("query="),
                "oversized stdin must stop before the search entry log"
            );
            assert!(
                matches!(
                    (output.status.code(), envelope["error"]["code"].as_str()),
                    (Some(64), Some("USAGE_ERROR")) | (Some(65), Some("DATA_ERROR"))
                ),
                "overflow must be classified as an input error: {envelope}"
            );
            let message = message.to_ascii_lowercase();
            assert!(message.contains("stdin"), "{message}");
            assert!(message.contains("1 mib"), "{message}");
            assert!(!message.contains("brave_search_api_key"), "{message}");
            assert_eq!(envelope["error"]["retryable"], false);
        }
    }
}
