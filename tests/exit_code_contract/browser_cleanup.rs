#[path = "../../src/test_support/browser_fixture.rs"]
mod browser_fixture;
use super::common;

use std::env;
use std::iter::once;
use std::process::Stdio;
use std::time::{Duration, Instant};

use browser_fixture::{FakeBrowser, OwnedScout, wait_scout};
use rustix::process::{Pid, Signal, kill_process};

fn run_cleanup(signal: Option<Signal>, expected_code: i32) {
    let source_media_that_only_explicit_js_renders =
        b"<catalog><item id=\"42\">fixture</item></catalog>";
    let (proxy, connections, handle) = crate::loopback_or_return!(common::spawn_http_proxy(
        200,
        Duration::ZERO,
        Some(b"application/xml"),
        source_media_that_only_explicit_js_renders,
    ));
    let browser = FakeBrowser::new(false);
    let path = env::join_paths(
        once(
            browser
                .binary
                .parent()
                .expect("fixture browser directory")
                .to_path_buf(),
        )
        .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .expect("fixture PATH");
    let mut command = common::scout_with_clean_env();
    command
        .env("PATH", path)
        .env("TMPDIR", browser.path())
        .env("HTTP_PROXY", proxy)
        .env(
            "SCOUT_FETCH_TIMEOUT_SECS",
            if signal.is_some() { "600" } else { "2" },
        )
        .args(["fetch", "--js", "http://scout-audit.example/catalog.xml"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut scout = OwnedScout(command.spawn().expect("start scout"));
    browser.wait_ready();
    common::assert_proxy_was_dialed(
        &connections,
        "browser cleanup",
        "fetch never reached the explicit XML fixture",
    );
    common::join_server_thread(handle);
    let started = Instant::now();
    if let Some(signal) = signal {
        kill_process(Pid::from_child(&scout.0), signal).expect("send interrupt to scout");
    }
    let status = wait_scout(&mut scout.0);
    assert_eq!(
        status.code(),
        Some(expected_code),
        "explicit --js must not return the XML source as a successful fetch"
    );
    if signal.is_some() {
        assert!(
            started.elapsed() >= Duration::from_secs(7),
            "without a DevTools URL, the signal drain must wait out its 7s cutoff"
        );
    }
    browser.assert_clean();
}

#[test]
fn outer_fetch_timeout_reaps_browser_descendant_and_profile() {
    run_cleanup(None, 124);
}

#[test]
fn sigint_drain_cutoff_reaps_browser_descendant_and_profile() {
    run_cleanup(Some(Signal::INT), 130);
}

#[test]
fn sigterm_drain_cutoff_reaps_browser_descendant_and_profile() {
    run_cleanup(Some(Signal::TERM), 143);
}
