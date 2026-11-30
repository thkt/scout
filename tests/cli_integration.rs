mod common;
#[path = "cli_integration/display.rs"]
mod display;

use common::{parse_envelope, scout};
use std::process::Output;

/// [T-HP008] Non-GitHub commands and invalid repo input never launch GitHub authentication.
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
    server.join().unwrap();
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

/// [T-HP009] Missing Slack credentials produce the public usage-error envelope.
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

/// [T-C014]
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

/// [T-C052] A non-UTF-8 environment variable unrelated to scout does not abort startup.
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

/// [T-C003] [T-C038] Missing and whitespace-only Brave keys both yield usage guidance.
#[test]
fn missing_brave_key_is_a_usage_error() {
    for key in [None, Some("   ")] {
        let mut cmd = common::scout_with_clean_env();
        if let Some(value) = key {
            cmd.env("BRAVE_SEARCH_API_KEY", value);
        }
        let output = cmd.args(["search", "test query"]).output().unwrap();
        assert_eq!(output.status.code(), Some(64), "{key:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("error:") && stderr.contains("BRAVE_SEARCH_API_KEY"),
            "{stderr}"
        );
    }
}

/// [T-C004]
#[test]
fn fetch_invalid_url_exits_65() {
    let output = scout()
        .args(["fetch", "not-a-valid-url"])
        .output()
        .expect("scout fetch failed to run");
    assert_eq!(
        output.status.code(),
        Some(65),
        "invalid URL should be exit 65 (EX_DATAERR per ADR-0002)"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("error:"),
        "stderr should contain error: prefix, got:\n{stderr}"
    );
}

/// [T-C005]
#[test]
fn repo_tree_bad_format_exits_65() {
    let output = scout()
        .args(["repo-tree", "no-slash-here"])
        .output()
        .expect("scout repo-tree failed to run");
    assert_eq!(
        output.status.code(),
        Some(65),
        "malformed owner/repo should be exit 65 (EX_DATAERR per ADR-0002)"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("error:"),
        "stderr should contain error: prefix, got:\n{stderr}"
    );
}

/// [T-C007] [T-C009] Malformed repositories emit exactly one complete error envelope.
#[test]
fn json_emits_envelope_on_error() {
    let output = scout()
        .args(["--json", "repo-tree", "no-slash-here"])
        .output()
        .expect("scout --json repo-tree failed to run");
    assert_eq!(
        output.status.code(),
        Some(65),
        "malformed owner/repo should still exit 65 (EX_DATAERR) in --json mode"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.lines().filter(|line| line.starts_with('{')).count(),
        1,
        "{stderr}"
    );
    let value = parse_envelope(&output, "malformed owner/repo");
    assert_eq!(
        value["error"]["code"], "DATA_ERROR",
        "code should be DATA_ERROR per ADR-0010, got: {value}"
    );
    assert_eq!(
        value["error"]["retryable"], false,
        "retryable should be false for DATA_ERROR, got: {value}"
    );
    assert!(
        value["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("Invalid repository format")),
        "message should describe the input failure, got: {value}"
    );
    assert!(
        value["error"]["next_step"]
            .as_str()
            .is_some_and(|s| s.contains("owner/repo")),
        "next_step should hint at owner/repo format, got: {value}"
    );
    assert!(
        value["error"].get("candidates").is_none(),
        "candidates should be omitted when empty, got: {value}"
    );
}

/// [T-C008]
#[test]
fn json_missing_api_key_emits_usage_error_with_next_step() {
    let output = scout()
        .args(["--json", "search", "test query"])
        .env_remove("BRAVE_SEARCH_API_KEY")
        .env("SCOUT_NO_KEYCHAIN", "1")
        .output()
        .expect("scout --json search failed to run");
    assert_eq!(
        output.status.code(),
        Some(64),
        "missing API key → exit 64 (EX_USAGE)"
    );
    let value = parse_envelope(&output, "missing API key");
    assert_eq!(
        value["error"]["code"], "USAGE_ERROR",
        "missing API key is a usage problem per ADR-0011 priority 1, got: {value}"
    );
    assert!(
        value["error"]["next_step"]
            .as_str()
            .is_some_and(|s| s.contains("BRAVE_SEARCH_API_KEY")),
        "next_step should point user to BRAVE_SEARCH_API_KEY, got: {value}"
    );
}

/// Exit 65 alone cannot distinguish SSRF from other data errors; require
/// DATA_ERROR and private-IP guidance too.
fn assert_reject_envelope(output: &Output, form_name: &str) -> serde_json::Value {
    assert_eq!(
        output.status.code(),
        Some(65),
        "{form_name} literal loopback fetch should exit 65 (EX_DATAERR), got:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value = parse_envelope(output, form_name);
    assert_eq!(
        value["error"]["code"], "DATA_ERROR",
        "{form_name} literal loopback should classify as DATA_ERROR, got: {value}"
    );
    assert!(
        value["error"]["next_step"]
            .as_str()
            .is_some_and(|s| s.contains("private IPs are blocked")),
        "{form_name} next_step should state private IPs are blocked, got: {value}"
    );
    value
}

/// [T-C017]
#[test]
fn localhost_hostname_fetch_exits_65_data_error() {
    let mut cmd = scout();
    cmd.env_clear();
    common::forward_coverage_profile(&mut cmd);
    let output = cmd
        .args(["--json", "fetch", "http://localhost/"])
        .output()
        .expect("scout --json fetch failed to run");
    assert_reject_envelope(&output, "localhost hostname");
}

struct LaunchForm {
    name: &'static str,
    args: Vec<&'static str>,
    env: Vec<(&'static str, &'static str)>,
}

/// [T-C019] Direct/proxied/JS forms reject loopback with identical guidance.
/// Without js-rendering, BrowserNotFound precedes SSRF checking. With it,
/// rejection precedes Chromium launch. cfg! avoids default-build unused-mut.
#[test]
fn direct_proxied_and_js_launch_forms_return_same_error_code_and_next_step_for_the_same_url() {
    let mut forms = vec![
        LaunchForm {
            name: "Direct",
            args: vec![],
            env: vec![],
        },
        LaunchForm {
            name: "Proxied",
            args: vec![],
            // A missed rejection fails fast at port 1 instead of hanging.
            // Rejection precedes dialing in both modes, so this does not prove
            // proxy selection; detect_egress_mode's tests cover that contract.
            env: vec![("HTTP_PROXY", "http://127.0.0.1:1")],
        },
    ];
    if cfg!(feature = "js-rendering") {
        forms.push(LaunchForm {
            name: "--js",
            args: vec!["--js"],
            env: vec![],
        });
    }

    let mut envelopes: Vec<(&str, serde_json::Value)> = Vec::new();
    for form in &forms {
        let mut cmd = scout();
        cmd.env_clear();
        common::forward_coverage_profile(&mut cmd);
        for (key, val) in &form.env {
            cmd.env(key, val);
        }
        cmd.arg("--json").arg("fetch");
        for arg in &form.args {
            cmd.arg(arg);
        }
        cmd.arg("http://127.0.0.1/");
        let output = cmd
            .output()
            .unwrap_or_else(|e| panic!("scout --json fetch ({}) failed to run: {e}", form.name));
        let envelope = assert_reject_envelope(&output, form.name);
        envelopes.push((form.name, envelope));
    }

    let (baseline_name, baseline) = &envelopes[0];
    for (name, envelope) in &envelopes[1..] {
        assert_eq!(
            envelope["error"]["next_step"], baseline["error"]["next_step"],
            "{name} should return the same next_step as {baseline_name}, got: {envelope}"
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

/// [T-C054] A piped stderr receives log lines without ANSI escapes.
#[test]
fn piped_stderr_log_lines_carry_no_ansi_escapes() {
    let stderr = stderr_of_invalid_fetch(&[("SCOUT_MAX_RETRIES", "3")]);
    assert!(
        stderr.contains("SCOUT_MAX_RETRIES override applied"),
        "fixture premise: the override must be logged, got:\n{stderr}"
    );
    assert!(!stderr.contains('\u{1b}'), "got:\n{stderr:?}");
}

/// [T-C055] [T-C059] [T-C060] Only a matching crate or global directive silences scout.
#[test]
fn log_filter_controls_scout_info() {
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

/// [T-C057] A command that never searches does not report the missing Brave key.
#[test]
fn fetch_without_brave_key_logs_nothing_about_brave() {
    let stderr = stderr_of_invalid_fetch(&[]);
    assert!(!stderr.contains("Brave"), "got:\n{stderr}");
}

/// [T-C078] A command deadline must exit while an upstream writer still holds the pipe.
#[tokio::test]
async fn stalled_stdin_does_not_hold_the_process_after_its_deadline() {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::process::Command;
    use tokio::time::timeout;

    let mut child = Command::from(common::scout_with_clean_env())
        .env("SCOUT_GITHUB_TIMEOUT_SECS", "1")
        .args(["--json", "repo-read", "-", "file"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // wait_with_output closes an attached stdin. Keep the writer in the parent.
    let _writer = child.stdin.take().unwrap();
    let output = timeout(Duration::from_secs(6), child.wait_with_output())
        .await
        .expect("the CLI should exit without EOF")
        .unwrap();
    assert_eq!(output.status.code(), Some(124));
    assert!(output.stdout.is_empty());
    assert_eq!(
        parse_envelope(&output, "stalled stdin")["error"]["code"],
        "TIMEOUT"
    );
}

#[tokio::test]
async fn stalled_stdin_counts_against_the_research_budget() {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::process::Command;
    use tokio::time::timeout;

    let mut child = Command::from(common::scout_with_clean_env())
        .env("SCOUT_RESEARCH_TIMEOUT_SECS", "1")
        .args(["--json", "research", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let _writer = child.stdin.take().unwrap();
    let output = timeout(Duration::from_secs(6), child.wait_with_output())
        .await
        .expect("the CLI should exit without EOF")
        .unwrap();
    assert_eq!(output.status.code(), Some(124));
    assert!(output.stdout.is_empty());
    let envelope = parse_envelope(&output, "stalled research stdin");
    assert_eq!(envelope["error"]["code"], "TIMEOUT");
    assert_eq!(envelope["error"]["message"], "research timed out after 1s");
}

/// Each positional's missing-argument error names it with the same value name
/// that `--help` shows, and that value name is the agreed one.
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
