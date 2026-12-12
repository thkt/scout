mod common;
#[path = "cli_integration/display.rs"]
mod display;

use common::{assert_cli_failure, assert_diagnostic, assert_failure_status, scout};

#[cfg(unix)]
#[test]
fn commands_do_not_consult_unneeded_github_credentials() {
    use common::{scout_with_clean_env, with_raw_response};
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

    let command = || {
        let mut cmd = scout_with_clean_env();
        cmd.env("PATH", dir.path()).env("SCOUT_GH_MARKER", &marker);
        cmd
    };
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
        common::run(command().args(&args), expected_code);
        assert!(!marker.exists(), "{args:?} invoked gh auth token");
    }

    let output = crate::loopback_or_return!(with_raw_response(
        command().args(["fetch", "http://example.com/body"]),
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 11\r\nConnection: close\r\n\r\nPublic body",
    ));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        str::from_utf8(&output.stdout)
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
        assert_failure_status(&output, expected);
    }
}

#[test]
fn invalid_inputs_and_absent_credentials_report_their_full_diagnostic_in_both_formats() {
    struct Case {
        args: [&'static str; 2],
        exit: i32,
        code: &'static str,
        message: &'static str,
        hint: &'static str,
    }
    for case in [
        Case {
            args: ["fetch", "not-a-valid-url"],
            exit: 65,
            code: "DATA_ERROR",
            message: "invalid URL: relative URL without a base",
            hint: "URL must include scheme and host",
        },
        Case {
            args: ["repo-tree", "no-slash-here"],
            exit: 65,
            code: "DATA_ERROR",
            message: "Invalid repository format: expected 'owner/repo', got 'no-slash-here'",
            hint: "Use 'owner/repo' format, e.g., 'facebook/react'",
        },
        Case {
            args: ["search", "test query"],
            exit: 64,
            code: "USAGE_ERROR",
            message: "Neither PARALLEL_API_KEY nor BRAVE_SEARCH_API_KEY is configured",
            hint: "Set PARALLEL_API_KEY or BRAVE_SEARCH_API_KEY in the environment or macOS Keychain",
        },
    ] {
        let keys: &[Option<&str>] = if case.args[0] == "search" {
            &[None, Some("   ")]
        } else {
            &[None]
        };
        for key in keys {
            for (prefix, suffix) in [(None, None), (Some("--json"), None), (None, Some("--json"))] {
                let mut cmd = common::scout_with_clean_env();
                if let Some(value) = key {
                    cmd.env("BRAVE_SEARCH_API_KEY", value);
                }
                let output = cmd
                    .args(prefix)
                    .args(case.args)
                    .args(suffix)
                    .output()
                    .unwrap();
                let json = prefix.or(suffix).is_some();
                assert_diagnostic(&output, json, case.exit, case.code, case.message, case.hint);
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
        let mut cmd = common::scout_without_env();
        if let Some(proxy) = proxy {
            cmd.env("HTTP_PROXY", proxy);
        }
        let output = cmd
            .args(["--json", "fetch"])
            .args(flags)
            .arg(url)
            .output()
            .unwrap();
        assert_diagnostic(
            &output,
            true,
            65,
            "DATA_ERROR",
            "blocked: internal/private host not allowed",
            "URL must point to an external host (private IPs are blocked)",
        );
    }
}

#[test]
fn piped_fetch_logs_show_only_enabled_overrides_and_use_plain_text() {
    for (directive, visible) in [
        (None, true),
        (Some("scout=error"), false),
        (Some("off"), false),
        (Some("warn"), false),
        (Some("sc=off"), false),
        (Some("reqwest=debug,scout=error"), false),
        (Some("reqwest=debug, off"), false),
        (Some("reqwest=debug"), true),
        (Some("hyper"), true),
        (Some("warning"), true),
        (Some("scout::fetch::cdp=trace"), true),
        (Some("scoutx=debug"), true),
        (Some("scout=garbage"), true),
    ] {
        for change_retries in [false, true] {
            let mut cmd = common::scout_without_env();
            if change_retries {
                cmd.env("SCOUT_MAX_RETRIES", "3");
            }
            if let Some(filter) = directive {
                cmd.env("RUST_LOG", filter);
            }
            let output = cmd.args(["fetch", "not-a-valid-url"]).output().unwrap();
            assert_failure_status(&output, 65);
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert!(
                !stderr.contains('\u{1b}') && !stderr.contains("Brave"),
                "{stderr}"
            );
            let mut events = stderr
                .lines()
                .filter(|line| line.contains("override applied"));
            if visible && change_retries {
                let event = events.next().expect("enabled retry override");
                assert!(
                    event.ends_with("SCOUT_MAX_RETRIES override applied max_retries=3"),
                    "{event}"
                );
            }
            assert_eq!(events.next(), None, "{directive:?}: {stderr}");
        }
    }
}

#[tokio::test]
async fn stalled_stdin_counts_against_the_command_deadline() {
    use std::time::Duration;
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
        let mut cmd = common::scout_with_clean_env();
        cmd.env(budget, "1").arg("--json").args(args);
        let mut child = common::spawn_piped(cmd);
        let _held_stdin_writer_keeps_the_pipe_open = child.stdin.take().unwrap();
        let output = timeout(Duration::from_secs(6), child.wait_with_output())
            .await
            .expect("the CLI should exit without EOF")
            .unwrap();
        let error = assert_cli_failure(&output, 124, "TIMEOUT", budget);
        assert_eq!(error["message"], message);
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
        let help = common::help_text(scout().arg(command));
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

#[test]
fn wayback_with_output_is_a_usage_error_before_any_request() {
    let help = common::help_text(scout().arg("fetch"));
    assert!(help.contains("--wayback"), "{help}");
    for json in [false, true] {
        let mut cmd = common::scout_with_clean_env();
        cmd.args([
            "fetch",
            "http://127.0.0.1:9/gone.png",
            "--wayback",
            "--output",
            "gone.png",
        ])
        .args(json.then_some("--json"));
        let output = cmd.output().unwrap();
        assert_failure_status(&output, 64);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--wayback"), "{stderr}");
        assert!(stderr.contains("--output"), "{stderr}");
        if json {
            assert_cli_failure(&output, 64, "USAGE_ERROR", "--wayback --output");
        }
    }
}

#[test]
fn oa_help_and_readmes_cover_redirect_notices() {
    let help = common::help_text(scout().arg("fetch"));
    assert!(
        help.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("only a redirect notice"),
        "{help}"
    );
    assert!(include_str!("../README.md").contains("only a redirect notice"));
    assert!(include_str!("../README.ja.md").contains("転送案内だけ"));
}

#[test]
fn oa_with_output_is_a_usage_error_before_any_request() {
    let help = common::help_text(scout().arg("fetch"));
    assert!(help.contains("--oa"), "{help}");
    for json in [false, true] {
        let mut cmd = common::scout_with_clean_env();
        cmd.args([
            "fetch",
            "https://doi.org/10.1234/paper.png",
            "--oa",
            "--output",
            "paper.png",
        ])
        .args(json.then_some("--json"));
        let output = cmd.output().unwrap();
        assert_failure_status(&output, 64);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--oa"), "{stderr}");
        assert!(stderr.contains("--output"), "{stderr}");
        if json {
            assert_cli_failure(&output, 64, "USAGE_ERROR", "--oa --output");
        }
    }
}
