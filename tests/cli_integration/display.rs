use crate::common::{help_text, run, scout_with_clean_env as scout};
use std::io::pipe;
use std::process::Command;

fn invalid_config() -> Command {
    let mut cmd = scout();
    cmd.env("SCOUT_MAX_RETRIES", "invalid");
    cmd
}

#[test]
fn root_help_documents_the_public_contract() {
    let help = help_text(&mut invalid_config());
    for required in [
        "Usage: scout",
        "--json",
        "Exit codes:",
        "Environment:",
        "Keychain item",
        "PARALLEL_API_KEY",
        "SCOUT_NO_KEYCHAIN",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "ALL_PROXY",
        "SCOUT_FETCH_TIMEOUT_SECS",
        "SCOUT_SEARCH_TIMEOUT_SECS",
        "SCOUT_MAX_RETRIES",
    ] {
        assert!(help.contains(required), "missing {required:?} in --help");
    }

    let table = include_str!("../../README.md")
        .split_once("## Exit codes\n")
        .unwrap()
        .1;
    let expected: Vec<_> = table
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|row| {
            let mut cells = row.trim_start_matches('|').split('|');
            let code: u8 = cells.next().unwrap().trim().parse().unwrap();
            let meaning = cells.next().unwrap().trim().replace('`', "");
            format!("  {code:<5}{meaning}")
        })
        .collect();
    let (_, codes) = help.split_once("Exit codes").unwrap();
    let rows: Vec<_> = codes
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .collect();
    assert_eq!(rows, expected);
    for (code, meaning) in [
        (64, "Usage error"),
        (70, "Internal"),
        (75, "Temporary failure"),
        (104, "Unknown"),
        (124, "Timeout"),
        (130, "Interrupted by SIGINT"),
        (143, "Interrupted by SIGTERM"),
    ] {
        let prefix = format!("  {code:<5}{meaning}");
        assert!(rows.iter().any(|row| row.starts_with(&prefix)), "{prefix}");
    }

    assert_eq!(help_text(invalid_config().arg("--json")), help);
    let missing = run(&mut invalid_config(), 64);
    assert!(missing.stdout.is_empty());
    assert_eq!(missing.stderr, help.as_bytes());

    assert!(help_text(invalid_config().arg("fetch")).contains("Usage: scout fetch "));
}

#[test]
fn version_prints_the_release_and_separate_hint() {
    let version = concat!("scout ", env!("CARGO_PKG_VERSION"), "\n");
    let normal = run(invalid_config().arg("--version"), 0);
    assert_eq!(normal.stdout, version.as_bytes());
    let hint = String::from_utf8(normal.stderr).unwrap();
    assert!(hint.ends_with('\n'));
    assert_eq!(hint.lines().count(), 1);
    for text in ["scout --help", "scout <command> --help"] {
        assert!(hint.contains(text), "{hint:?}");
    }
    let quiet = run(
        invalid_config()
            .env("RUST_LOG", "off")
            .args(["--json", "--version"]),
        0,
    );
    assert_eq!(quiet.stdout, version.as_bytes());
    assert_eq!(quiet.stderr, hint.as_bytes());
}

#[test]
fn usage_errors_select_plain_or_json_stderr() {
    let unknown = "--definitely-not-a-flag";
    let plain = run(invalid_config().arg(unknown), 64);
    assert!(plain.stdout.is_empty());
    let message = String::from_utf8(plain.stderr).unwrap();
    assert!(message.starts_with("error: unexpected argument"));
    assert!(message.contains(unknown));
    let positional = run(invalid_config().args([unknown, "--", "--json"]), 64);
    assert_eq!(positional.stderr, message.as_bytes());
    let plain_usage = "Usage: scout [OPTIONS] <COMMAND>";
    assert!(message.contains(plain_usage));
    for (args, usage) in [
        (["--json", unknown], "Usage: scout --json <COMMAND>"),
        ([unknown, "--json"], plain_usage),
    ] {
        let output = run(invalid_config().args(args), 64);
        assert!(output.stdout.is_empty());
        let envelope: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(
            envelope["error"],
            serde_json::json!({
                "code": "USAGE_ERROR", "message": message.trim().replace(plain_usage, usage),
                "retryable": false
            }),
            "{args:?}"
        );
    }
}

#[test]
fn closed_diagnostic_pipe_preserves_the_primary_exit_status() {
    for (args, expected) in [(&["--version"][..], 0), (&["--json", "--unknown"][..], 64)] {
        let (_, writer) = pipe().unwrap();
        run(scout().args(args).stderr(writer), expected);
    }
}

#[test]
fn help_and_version_accept_a_closed_output_pipe() {
    for flag in ["--help", "--version"] {
        let (_, writer) = pipe().unwrap();
        run(scout().arg(flag).stdout(writer), 0);
    }
}

#[cfg(unix)]
#[test]
fn help_and_version_report_other_stdout_failures() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixDatagram;

    for flag in ["--help", "--version"] {
        for json_mode in [false, true] {
            let mut cmd = scout();
            cmd.args(json_mode.then_some("--json"));
            let peerless_socket = OwnedFd::from(UnixDatagram::unbound().unwrap());
            let output = run(cmd.arg(flag).stdout(peerless_socket), 74);
            if json_mode {
                let envelope: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
                assert_eq!(envelope["error"]["code"], "IO_ERROR");
            } else {
                assert!(output.stderr.starts_with(b"error: "), "{flag}");
            }
        }
    }
}

#[test]
fn root_help_lists_public_commands_and_rejects_unknown_commands() {
    let help = help_text(&mut scout());
    let commands = help
        .split_once("Commands:\n")
        .unwrap()
        .1
        .lines()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .collect::<Vec<_>>();
    assert_eq!(commands, ["search", "fetch", "help"]);
    let output = run(scout().args(["unknown-command", "--help"]), 64);
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"));
}
