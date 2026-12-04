#![cfg(unix)]

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/.github/scripts/clippy-strict.sh"
);
const CLIPPY_TOML_LOCATION: &str = "  --> /w/clippy.toml:7:5\n";

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).expect("fake executable");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn script(dir: &Path, stdout: &str, code: i32) -> Command {
    write_executable(
        &dir.join("cargo"),
        r#"#!/bin/sh
printf '%s\n' "$@" > "$CARGO_ARGS_FILE"
printf '%s' "$FAKE_CARGO_OUTPUT"
exit "$FAKE_CARGO_STATUS"
"#,
    );
    let path = format!("{}:{}", dir.display(), env::var("PATH").unwrap_or_default());
    let mut command = Command::new("bash");
    command
        .args([SCRIPT, "--all-targets"])
        .env("PATH", path)
        .env("TMPDIR", dir)
        .env("CARGO_ARGS_FILE", dir.join("cargo-args"))
        .env("FAKE_CARGO_OUTPUT", stdout)
        .env("FAKE_CARGO_STATUS", code.to_string())
        .env_remove("GITHUB_ACTIONS");
    command
}

#[test]
fn script_preserves_arguments_and_clippy_exit_status() {
    for (text, status) in [("warning-free\n", 0), ("error\n", 101)] {
        let dir = tempfile::tempdir().unwrap();
        let output = script(dir.path(), text, status).output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        let args = fs::read_to_string(dir.path().join("cargo-args")).unwrap();
        assert_eq!(args, "clippy\n--all-targets\n--\n-D\nwarnings\n");
    }
}

#[test]
fn clippy_toml_location_reports_a_local_error_or_an_actions_annotation() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = script(dir.path(), CLIPPY_TOML_LOCATION, 0);
    let message = "clippy reported a diagnostic in clippy.toml\n";
    let local = command.output().unwrap();
    assert_eq!(local.status.code(), Some(1), "{local:?}");
    assert!(String::from_utf8_lossy(&local.stderr).contains(&format!("error: {message}")));
    let actions = command.env("GITHUB_ACTIONS", "true").output().unwrap();
    assert_eq!(actions.status.code(), Some(1), "{actions:?}");
    let expected = format!("{CLIPPY_TOML_LOCATION}{CLIPPY_TOML_LOCATION}::error::{message}");
    assert_eq!(actions.stdout, expected.as_bytes());
}

#[test]
fn clippy_toml_location_still_fails_when_the_log_file_cannot_be_created() {
    let dir = tempfile::tempdir().expect("temp dir");
    let output = script(dir.path(), CLIPPY_TOML_LOCATION, 0)
        .env("TMPDIR", dir.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("could not create a temporary file for the clippy log"),
        "{output:?}"
    );
    assert!(
        !dir.path().join("cargo-args").exists(),
        "cargo ran without a log file: {output:?}"
    );
}

#[test]
fn passing_clippy_still_fails_when_the_log_cannot_be_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_executable(
        &dir.path().join("tee"),
        "#!/bin/sh\ncat > /dev/null\nexit 1\n",
    );
    let output = script(dir.path(), "warning-free\n", 0).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("could not write the clippy log"),
        "{output:?}"
    );
}
