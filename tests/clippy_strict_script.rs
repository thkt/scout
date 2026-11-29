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

fn fake_cargo(dir: &Path, stdout: &str, code: i32) -> PathBuf {
    let bin = dir.join("bin");
    fs::create_dir(&bin).expect("bin dir");
    let cargo = bin.join("cargo");
    fs::write(
        &cargo,
        format!("#!/bin/sh\nprintf '%s' '{stdout}'\nexit {code}\n"),
    )
    .expect("fake cargo");
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).expect("chmod");
    bin
}

fn run_script(bin: &Path, tmpdir: &Path) -> Output {
    let path = format!("{}:{}", bin.display(), env::var("PATH").unwrap_or_default());
    Command::new("bash")
        .arg(SCRIPT)
        .arg("--all-targets")
        .env("PATH", path)
        .env("TMPDIR", tmpdir)
        .env_remove("GITHUB_ACTIONS")
        .output()
        .expect("run clippy-strict.sh")
}

#[test]
fn clippy_output_without_a_clippy_toml_location_exits_zero() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), "warning-free\n", 0);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn clippy_toml_location_in_passing_clippy_output_exits_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = fake_cargo(dir.path(), CLIPPY_TOML_LOCATION, 0);
    let output = run_script(&bin, dir.path());
    assert_eq!(output.status.code(), Some(1), "{output:?}");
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
}
