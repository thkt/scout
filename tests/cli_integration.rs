mod common;
#[path = "cli_integration/display.rs"]
mod display;

use common::{assert_cli_failure, scout};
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

#[cfg(unix)]
#[test]
fn non_utf8_arguments_fail_parsing_and_unrelated_non_utf8_env_keeps_the_url_error() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let invalid = OsStr::from_bytes(b"\xff");
    for (argument, unrelated_env, expected) in [
        (invalid, None, 64),
        (OsStr::new("not-a-valid-url"), Some(invalid), 65),
    ] {
        let mut cmd = scout();
        if let Some(value) = unrelated_env {
            cmd.env("SCOUT_TEST_NON_UTF8", value);
        }
        let output = cmd.arg("fetch").arg(argument).output().unwrap();
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
        assert!(output.stdout.is_empty());
    }
}

fn assert_cli_error(output: &Output, exit: i32, code: &str, message: &str, hint: &str) {
    assert_eq!(
        assert_cli_failure(output, exit, code, message),
        serde_json::json!({"error": {
            "code": code, "message": message, "next_step": hint, "retryable": false,
        }})
    );
}

#[test]
fn invalid_inputs_and_absent_credentials_report_their_full_diagnostic_in_both_formats() {
    for (args, exit, code, message, hint) in [
        (
            ["fetch", "not-a-valid-url"],
            65,
            "DATA_ERROR",
            "invalid URL: relative URL without a base",
            "URL must include scheme and host",
        ),
        (
            [
                "fetch",
                "https://team.slack.com/archives/C123/p1111111111222222",
            ],
            64,
            "USAGE_ERROR",
            "SLACK_TOKEN is not set — export a User OAuth token (xoxp-…)",
            r#"Export a User OAuth token (xoxp-…) to SLACK_TOKEN, or on macOS add it to the Keychain: security add-generic-password -s SLACK_TOKEN -a "$USER" -U -w"#,
        ),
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
        let keys: &[Option<&str>] = if args[0] == "search" {
            &[None, Some("   ")]
        } else {
            &[None]
        };
        for key in keys {
            let run = |prefix: &[&str], suffix: &[&str]| {
                let mut cmd = common::scout_with_clean_env();
                if let Some(value) = key {
                    cmd.env("BRAVE_SEARCH_API_KEY", value);
                }
                cmd.args(prefix).args(args).args(suffix).output().unwrap()
            };
            let plain = run(&[], &[]);
            assert_eq!(plain.status.code(), Some(exit), "{plain:?}");
            assert!(plain.stdout.is_empty());
            let expected = format!("error: {message} — {hint}\n");
            assert!(plain.stderr.ends_with(expected.as_bytes()), "{plain:?}");
            for json in [run(&["--json"], &[]), run(&[], &["--json"])] {
                assert_cli_error(&json, exit, code, message, hint);
            }
        }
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

#[test]
fn piped_fetch_logs_show_only_enabled_overrides_and_use_plain_text() {
    let check = |directive: Option<&str>, change_retries: bool, visible: bool| {
        let mut cmd = scout();
        cmd.env_clear();
        common::forward_coverage_profile(&mut cmd);
        if change_retries {
            cmd.env("SCOUT_MAX_RETRIES", "3");
        }
        if let Some(filter) = directive {
            cmd.env("RUST_LOG", filter);
        }
        let output = cmd.args(["fetch", "not-a-valid-url"]).output().unwrap();
        assert_eq!(output.status.code(), Some(65), "{output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            !stderr.contains('\u{1b}') && !stderr.contains("Brave"),
            "{stderr}"
        );
        let overrides: Vec<_> = stderr
            .lines()
            .filter(|line| line.contains("override applied"))
            .collect();
        assert_eq!(
            overrides.len(),
            usize::from(visible),
            "{directive:?}: {stderr}"
        );
        if let Some(event) = overrides.first() {
            assert!(
                event.ends_with("SCOUT_MAX_RETRIES override applied max_retries=3"),
                "{event}"
            );
        }
    };
    check(None, false, false);
    check(None, true, true);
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
        check(Some(directive), true, visible);
    }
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
        let envelope = assert_cli_failure(&output, 124, "TIMEOUT", budget);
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
