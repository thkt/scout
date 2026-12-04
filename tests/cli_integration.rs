mod common;
#[path = "cli_integration/display.rs"]
mod display;

use common::{parse_envelope, scout};
use std::process::Output;

#[cfg(unix)]
#[test]
fn commands_do_not_consult_unneeded_github_credentials() {
    use common::{scout_with_clean_env, spawn_mock_proxy_raw_response};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    let marker = dir.path().join("called");
    fs::write(
        &gh,
        "#!/bin/sh\nprintf called > \"$SCOUT_GH_MARKER\"\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();

    for (args, expected_code) in [
        (vec!["search", "query"], 64),
        (vec!["research", "query"], 64),
        (
            vec!["repo-tree", "owner/repo", "--path", "../etc/passwd"],
            65,
        ),
        (vec!["repo-tree", "owner/repo", "--ref", "main..evil"], 65),
        (vec!["repo-read", "owner/repo", "../etc/passwd"], 65),
    ] {
        let output = scout_with_clean_env()
            .env("PATH", dir.path())
            .env("SCOUT_GH_MARKER", &marker)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(expected_code), "{args:?}");
    }

    let Some((proxy, _, server)) = spawn_mock_proxy_raw_response(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 11\r\nConnection: close\r\n\r\nPublic body"
    ) else { return; };
    let output = scout_with_clean_env()
        .env("PATH", dir.path())
        .env("SCOUT_GH_MARKER", &marker)
        .env("HTTP_PROXY", proxy)
        .args(["fetch", "http://example.com/body"])
        .output()
        .unwrap();
    common::join_server_thread(server);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Public body")
    );
    assert!(
        !marker.exists(),
        "unrelated commands must not invoke gh auth token"
    );
}

#[test]
fn slack_fetch_without_token_reports_usage_error() {
    let output = common::scout_with_clean_env()
        .args([
            "fetch",
            "https://team.slack.com/archives/C123/p1111111111222222",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(64));
    let envelope = parse_envelope(&output, "Slack token absent");
    assert_eq!(envelope["error"]["code"], "USAGE_ERROR");
    assert!(
        envelope["error"]["message"]
            .as_str()
            .unwrap()
            .contains("SLACK_TOKEN")
    );
    assert_eq!(envelope["error"]["retryable"], false);
}

#[cfg(unix)]
#[test]
fn non_utf8_argument_is_a_usage_error_not_a_panic() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let output = scout()
        .arg("fetch")
        .arg(OsStr::from_bytes(b"\xff"))
        .output()
        .expect("scout fetch failed to run");
    assert_eq!(
        output.status.code(),
        Some(64),
        "a non-UTF-8 argument is caller input, so it belongs on the usage-error \
         path, not an abort; got:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_environment_variable_does_not_panic() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let output = scout()
        .env("SCOUT_TEST_NON_UTF8", OsStr::from_bytes(b"\xff"))
        .args(["fetch", "not-a-valid-url"])
        .output()
        .expect("scout fetch failed to run");
    assert_eq!(
        output.status.code(),
        Some(65),
        "the invalid URL must reach its own data-error path; got:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn missing_search_keys_are_a_usage_error() {
    for key in [None, Some("   ")] {
        let mut cmd = common::scout_with_clean_env();
        if let Some(value) = key {
            cmd.env("BRAVE_SEARCH_API_KEY", value);
        }
        let output = cmd.args(["search", "test query"]).output().unwrap();
        assert_eq!(output.status.code(), Some(64), "{key:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("error:")
                && ["BRAVE_SEARCH_API_KEY", "PARALLEL_API_KEY"]
                    .iter()
                    .any(|key| stderr.contains(key)),
            "{stderr}"
        );
    }
}

#[test]
fn invalid_fetch_url_and_repository_name_report_data_errors() {
    for args in [["fetch", "not-a-valid-url"], ["repo-tree", "no-slash-here"]] {
        let output = scout().args(args).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(65), "{args:?}: {stderr}");
        assert!(stderr.contains("error:"), "{stderr}");
    }
}

fn assert_cli_error(output: &Output, exit: i32, code: &str, message: &str, hint: &str) {
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.lines().filter(|line| line.starts_with('{')).count(),
        1,
        "{stderr}"
    );
    assert_eq!(
        parse_envelope(output, message),
        serde_json::json!({"error": {
            "code": code, "message": message, "next_step": hint, "retryable": false,
        }})
    );
}

#[test]
fn malformed_repository_and_missing_credentials_have_distinct_json_errors() {
    for (args, exit, code, message, hint) in [
        (
            ["repo-tree", "no-slash-here"],
            65,
            "DATA_ERROR",
            "Invalid repository format: expected 'owner/repo', got 'no-slash-here'",
            "Use 'owner/repo' format, e.g., 'facebook/react'",
        ),
        (
            ["search", "test query"],
            64,
            "USAGE_ERROR",
            "Neither PARALLEL_API_KEY nor BRAVE_SEARCH_API_KEY is configured",
            "Set PARALLEL_API_KEY or BRAVE_SEARCH_API_KEY in the environment or macOS Keychain",
        ),
    ] {
        let output = common::scout_with_clean_env()
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert_cli_error(&output, exit, code, message, hint);
    }
}

#[test]
fn loopback_fetch_returns_the_same_diagnostic_for_every_launch_form() {
    let literal = "http://127.0.0.1/";
    for (url, proxy, flags) in [
        ("http://localhost/", None, &[] as &[&str]),
        (literal, None, &[]),
        (literal, Some("http://127.0.0.1:1"), &[]),
        #[cfg(feature = "js-rendering")]
        (literal, None, &["--js"]),
    ] {
        let mut cmd = scout();
        cmd.env_clear();
        common::forward_coverage_profile(&mut cmd);
        if let Some(proxy) = proxy {
            cmd.env("HTTP_PROXY", proxy);
        }
        let output = cmd
            .args(["--json", "fetch"])
            .args(flags)
            .arg(url)
            .output()
            .unwrap();
        assert_cli_error(
            &output,
            65,
            "DATA_ERROR",
            "blocked: internal/private host not allowed",
            "URL must point to an external host (private IPs are blocked)",
        );
    }
}

fn stderr_of_invalid_fetch(extra_env: &[(&str, &str)]) -> String {
    let mut cmd = scout();
    cmd.env_clear();
    common::forward_coverage_profile(&mut cmd);
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let output = cmd
        .args(["fetch", "not-a-valid-url"])
        .output()
        .expect("scout fetch failed to run");
    String::from_utf8_lossy_owned(output.stderr)
}

#[test]
fn piped_stderr_log_lines_carry_no_ansi_escapes() {
    let stderr = stderr_of_invalid_fetch(&[("SCOUT_MAX_RETRIES", "3")]);
    assert!(
        stderr.contains("SCOUT_MAX_RETRIES override applied"),
        "fixture premise: the override must be logged, got:\n{stderr}"
    );
    assert!(!stderr.contains('\u{1b}'), "got:\n{stderr:?}");
}

#[test]
fn scout_info_logs_are_hidden_only_by_a_matching_crate_or_global_directive() {
    for (directive, visible) in [
        ("scout=error", false),
        ("off", false),
        ("warn", false),
        ("sc=off", false),
        ("reqwest=debug,scout=error", false),
        ("reqwest=debug, off", false),
        ("reqwest=debug", true),
        ("hyper", true),
        ("warning", true),
        ("scout::fetch::cdp=trace", true),
        ("scoutx=debug", true),
        ("scout=garbage", true),
    ] {
        let stderr =
            stderr_of_invalid_fetch(&[("SCOUT_MAX_RETRIES", "3"), ("RUST_LOG", directive)]);
        assert_eq!(
            stderr.contains("override applied"),
            visible,
            "{directive}: {stderr}"
        );
    }
}

#[test]
fn fetch_without_brave_key_logs_nothing_about_brave() {
    let stderr = stderr_of_invalid_fetch(&[]);
    assert!(!stderr.contains("Brave"), "got:\n{stderr}");
}

#[tokio::test]
async fn stalled_stdin_counts_against_the_command_deadline() {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::process::Command;
    use tokio::time::timeout;

    for (budget, args, message) in [
        (
            "SCOUT_GITHUB_TIMEOUT_SECS",
            &["repo-read", "-", "file"][..],
            "repo-read timed out after 1s",
        ),
        (
            "SCOUT_RESEARCH_TIMEOUT_SECS",
            &["research", "-"],
            "research timed out after 1s",
        ),
    ] {
        let mut child = Command::from(common::scout_with_clean_env())
            .env(budget, "1")
            .arg("--json")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let _held_stdin_writer_keeps_the_pipe_open = child.stdin.take().unwrap();
        let output = timeout(Duration::from_secs(6), child.wait_with_output())
            .await
            .expect("the CLI should exit without EOF")
            .unwrap();
        assert_eq!(output.status.code(), Some(124));
        assert!(output.stdout.is_empty());
        let envelope = parse_envelope(&output, budget);
        assert_eq!(envelope["error"]["code"], "TIMEOUT");
        assert_eq!(envelope["error"]["message"], message);
    }
}

#[test]
fn missing_positional_error_names_the_argument_as_help_does() {
    use std::process::Stdio;

    for (command, args, value_name) in [
        ("search", vec![], "QUERY"),
        ("research", vec![], "QUERY"),
        ("fetch", vec![], "URL"),
        ("repo-tree", vec![], "OWNER/REPO"),
        ("repo-overview", vec![], "OWNER/REPO"),
        ("repo-read", vec![], "OWNER/REPO"),
        ("repo-read", vec!["owner/repo"], "FILE_PATH"),
    ] {
        let help = scout().args([command, "--help"]).output().unwrap();
        let help = String::from_utf8_lossy(&help.stdout);
        let usage = help
            .lines()
            .find(|line| line.starts_with("Usage:"))
            .unwrap_or_else(|| panic!("{command} help has no Usage line:\n{help}"));
        assert!(
            usage.contains(&format!("[{value_name}]")),
            "{command} usage must show [{value_name}]: {usage}"
        );

        let output = scout()
            .arg(command)
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("Pass <{value_name}>")),
            "{command} {args:?} error must name <{value_name}>:\n{stderr}"
        );
    }
}
