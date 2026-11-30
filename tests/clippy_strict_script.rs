#![cfg(unix)]

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/.github/scripts/clippy-strict.sh"
);
const CLIPPY_TOML_LOCATION: &str = "  --> /w/clippy.toml:7:5\n";

struct FakeBin {
    dir: PathBuf,
    cargo_args: PathBuf,
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).expect("fake executable");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn fake_cargo(dir: &Path, stdout: &str, code: i32) -> FakeBin {
    let bin = dir.join("bin");
    fs::create_dir(&bin).expect("bin dir");
    let cargo_args = dir.join("cargo-args");
    write_executable(
        &bin.join("cargo"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s' '{stdout}'\nexit {code}\n",
            cargo_args.display()
        ),
    );
    FakeBin {
        dir: bin,
        cargo_args,
    }
}

fn fake_failing_tee(bin: &FakeBin) {
    write_executable(&bin.dir.join("tee"), "#!/bin/sh\ncat > /dev/null\nexit 1\n");
}

fn script_command(bin: &FakeBin, tmpdir: &Path) -> Command {
    let path = format!(
        "{}:{}",
        bin.dir.display(),
        env::var("PATH").unwrap_or_default()
    );
    let mut command = Command::new("bash");
    command
        .arg(SCRIPT)
        .arg("--all-targets")
        .env("PATH", path)
        .env("TMPDIR", tmpdir)
        .env_remove("GITHUB_ACTIONS");
    command
}

fn run_script(bin: &FakeBin, tmpdir: &Path) -> Output {
    script_command(bin, tmpdir)
        .output()
        .expect("run clippy-strict.sh")
}

fn run_script_in_github_actions(bin: &FakeBin, tmpdir: &Path) -> Output {
    script_command(bin, tmpdir)
        .env("GITHUB_ACTIONS", "true")
        .output()
        .expect("run clippy-strict.sh")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn clippy_output_without_a_clippy_toml_location_exits_zero() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), "warning-free\n", 0);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn script_arguments_reach_cargo_clippy_before_deny_warnings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), "warning-free\n", 0);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let args = fs::read_to_string(&bin.cargo_args).expect("recorded cargo args");
    assert_eq!(args, "clippy\n--all-targets\n--\n-D\nwarnings\n");
}

#[test]
fn clippy_toml_location_in_passing_clippy_output_exits_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), CLIPPY_TOML_LOCATION, 0);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("error: clippy reported a diagnostic in clippy.toml\n"),
        "{output:?}"
    );
}

#[test]
fn clippy_toml_location_in_github_actions_prints_the_location_and_an_error_annotation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), CLIPPY_TOML_LOCATION, 0);
    let output = run_script_in_github_actions(&bin, dir.path());
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let expected = format!(
        "{CLIPPY_TOML_LOCATION}{CLIPPY_TOML_LOCATION}::error::clippy reported a diagnostic in clippy.toml\n"
    );
    assert_eq!(text(&output.stdout), expected, "{output:?}");
}

#[test]
fn failing_clippy_exit_code_is_passed_through() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), "error\n", 101);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(101), "{output:?}");
}

#[test]
fn clippy_toml_location_still_fails_when_the_log_file_cannot_be_created() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), CLIPPY_TOML_LOCATION, 0);
    let output = run_script(&bin, &dir.path().join("missing"));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("could not create a temporary file for the clippy log"),
        "{output:?}"
    );
    assert!(
        !bin.cargo_args.exists(),
        "cargo ran without a log file: {output:?}"
    );
}

#[test]
fn passing_clippy_still_fails_when_the_log_cannot_be_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), "warning-free\n", 0);
    fake_failing_tee(&bin);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("could not write the clippy log"),
        "{output:?}"
    );
}
