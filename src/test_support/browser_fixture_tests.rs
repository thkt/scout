use super::browser_fixture::*;
use std::cell::RefCell;
use std::fs;
use std::io;
use std::mem::DropGuard;
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use tempfile::{tempdir, tempdir_in};

#[test]
fn cleanup_never_signals_an_invalid_group_record_and_reports_every_os_failure() {
    let browser = FakeBrowser::new(false);
    let _remove_synthetic_records_before_the_fixture_drops =
        DropGuard::new(browser.path().join("group"), |records| {
            let _ = fs::remove_file(records);
        });
    for record in [None, Some("0"), Some("1"), Some("-1"), Some("not-a-pid")] {
        if let Some(record) = record {
            fs::write(browser.path().join("group"), record).unwrap();
        }
        assert!(
            browser
                .cleanup_with(
                    |_| panic!("invalid group must not be signalled"),
                    |_, _| panic!("invalid group must not be queried"),
                    |_| panic!("absent profile must not be removed"),
                )
                .is_empty()
        );
    }
    fs::write(browser.path().join("group"), "42").unwrap();
    fs::write(browser.path().join("descendant"), "43").unwrap();
    let safe_owned_profile = tempdir_in(browser.path()).unwrap();
    fs::write(
        browser.path().join("profile"),
        safe_owned_profile.path().to_str().unwrap(),
    )
    .unwrap();
    let operations = RefCell::new(Vec::new());
    let failures = browser.cleanup_with(
        |group| {
            assert_eq!(group, Pid::from_raw(42).unwrap());
            operations.borrow_mut().push("kill");
            Err(Errno::PERM)
        },
        |group, descendant| {
            assert_eq!(group, Pid::from_raw(42).unwrap());
            assert_eq!(descendant, Some(Pid::from_raw(43).unwrap()));
            operations.borrow_mut().push("wait");
            Err("owned fixture group survived backstop SIGKILL".into())
        },
        |path| {
            assert_eq!(path, fs::canonicalize(safe_owned_profile.path()).unwrap());
            operations.borrow_mut().push("remove");
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected deletion failure",
            ))
        },
    );
    assert_eq!(*operations.borrow(), ["kill", "wait", "remove"]);
    assert_eq!(failures.len(), 3);
    assert!(failures[0].contains("kill owned fixture group 42"));
    assert!(failures[1].contains("survived backstop"));
    assert!(failures[2].contains("remove fixture profile"));
    assert!(
        browser
            .cleanup_with(
                |_| Err(Errno::SRCH),
                |_, _| Ok(()),
                |_| Err(io::Error::from(io::ErrorKind::NotFound)),
            )
            .is_empty()
    );
    fs::remove_file(browser.path().join("group"))
        .expect("removing the synthetic group keeps the fixture destructor from signalling PID 42");
}

#[test]
fn cleanup_skips_profiles_outside_its_owned_directory() {
    let browser = FakeBrowser::new(false);
    let unrelated = tempdir().unwrap();
    fs::write(
        browser.path().join("profile"),
        unrelated.path().to_str().unwrap(),
    )
    .unwrap();
    assert!(
        browser
            .cleanup_with(
                |_| unreachable!(),
                |_, _| unreachable!(),
                |_| panic!("unowned profile")
            )
            .is_empty()
    );
}

#[test]
fn fixture_dropped_during_a_panic_stops_its_group_removes_its_profile_and_keeps_the_panic() {
    let browser = FakeBrowser::new(false);
    let profile = tempdir_in(browser.path()).unwrap();
    let profile_path = profile.path().to_path_buf();
    let mut parent = OwnedScout(
        Command::new(&browser.binary)
            .env("HOME", &profile_path)
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap(),
    );
    let backstop_independent_of_the_fixture_drop =
        DropGuard::new(Pid::from_child(&parent.0), |group| {
            if let Err(error) = kill_process_group(group, Signal::KILL)
                && error != Errno::SRCH
            {
                eprintln!("independent fixture group backstop failed: {error}");
            }
        });
    let (group, descendant) = browser.wait_ready();
    let failure = catch_unwind(AssertUnwindSafe(move || {
        let _browser = browser;
        panic!("original regression assertion");
    }));
    assert_eq!(
        failure.unwrap_err().downcast_ref::<&str>(),
        Some(&"original regression assertion")
    );
    assert!(!pid_running(group));
    assert!(!pid_running(descendant));
    assert!(!profile_path.exists());
    // why-not: waiting first frees the leader's PID for reuse, so the backstop could kill an unrelated group
    drop(backstop_independent_of_the_fixture_drop);
    assert!(!wait_scout(&mut parent.0).success());
}

#[test]
fn ps_failure_proves_neither_running_nor_stopped_while_absence_and_zombies_count_as_stopped() {
    let pid = Pid::from_raw(42).unwrap();
    for (status, stdout, stderr, expected) in [
        (0, "", "", PidState::Stopped),
        (1 << 8, "\n", "", PidState::Stopped),
        (0, " Z+\n", "", PidState::Stopped),
        (0, " S\n", "", PidState::Running),
        (1 << 8, "", "ps: permission denied", PidState::Unobserved),
        (0, "", "ps: observation incomplete", PidState::Unobserved),
        (2 << 8, "", "", PidState::Unobserved),
        (9, "", "", PidState::Unobserved),
    ] {
        let query = |selected| {
            assert_eq!(selected, pid);
            Ok(Output {
                status: ExitStatus::from_raw(status),
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            })
        };
        assert_eq!(pid_state_with(pid, query), expected);
        assert_eq!(pid_running_with(pid, query), expected != PidState::Stopped);
        let readiness = catch_unwind(|| assert_pid_running_with(pid, query));
        assert_eq!(
            readiness.is_ok(),
            expected == PidState::Running,
            "status={status}, stdout={stdout:?}, stderr={stderr:?}"
        );
    }
    let failed_query = |_| Err(io::Error::from(io::ErrorKind::PermissionDenied));
    assert_eq!(pid_state_with(pid, failed_query), PidState::Unobserved);
    assert!(pid_running_with(pid, failed_query));
    assert!(catch_unwind(|| assert_pid_running_with(pid, failed_query)).is_err());
}

#[test]
fn polling_expires_cleanup_failure_keeps_an_earlier_panic_and_scout_wait_returns_the_exit_code() {
    assert!(!wait_until(Duration::ZERO, || false));
    let mut attempts = 0;
    assert!(wait_until(Duration::from_secs(1), || {
        attempts += 1;
        attempts == 2
    }));
    let failure = catch_unwind(|| cleanup_failed("injected backstop failure"));
    assert!(failure.is_err());
    let failure = catch_unwind(|| {
        let _cleanup = DropGuard::new((), |()| {
            cleanup_failed("injected backstop failure during unwind");
        });
        panic!("original failure");
    });
    assert_eq!(
        failure.unwrap_err().downcast_ref::<&str>(),
        Some(&"original failure")
    );

    let mut command = OwnedScout(
        Command::new("/bin/sh")
            .args(["-c", "exit 23"])
            .spawn()
            .unwrap(),
    );
    assert_eq!(wait_scout(&mut command.0).code(), Some(23));
}
