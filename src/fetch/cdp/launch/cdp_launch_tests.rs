use super::*;
use crate::test_support::browser_fixture::FakeBrowser;
use futures_util::poll;
use std::cell::Cell;
use std::future::{pending, ready};
use std::io;
use tokio::time::Instant;
use tokio::time::pause;

#[tokio::test]
async fn dropping_the_browser_owner_during_term_grace_stops_resistant_descendants() {
    let browser = FakeBrowser::new(false);
    let (mut process, _reader) = spawn_browser_pgroup(&browser.binary, 0).expect("fake launch");
    browser.wait_ready();
    pause();
    {
        let reap = process.reap();
        tokio::pin!(reap);
        assert!(poll!(reap.as_mut()).is_pending());
    }
    drop(process);
    browser.assert_clean();
}

#[tokio::test(start_paused = true)]
#[tracing_test::traced_test]
async fn reaping_still_sends_kill_waits_and_stays_bounded_when_os_calls_fail() {
    use rustix::io::Errno;
    use rustix::process::Signal;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    let pgid = Pid::from_raw(42).expect("positive PID");
    for kill_result in [Ok(()), Err(Errno::SRCH), Err(Errno::PERM)] {
        let mut armed = true;
        let mut sent = Vec::new();
        let waited = Cell::new(false);
        reap_group(
            pgid,
            &mut armed,
            async {
                waited.set(true);
                Err(io::Error::other("injected wait failure"))
            },
            |pid, signal| {
                assert_eq!(pid, pgid);
                sent.push(signal);
                if signal == Signal::TERM {
                    Err(Errno::PERM)
                } else {
                    kill_result
                }
            },
            |_| panic!("cannot confirm group cleanup after wait failed"),
        )
        .await;
        assert_eq!(sent, [Signal::TERM, Signal::KILL]);
        assert!(waited.get(), "wait must follow signal failure");
        assert_eq!(armed, kill_result == Err(Errno::PERM));
    }
    assert!(logs_contain("killpg SIGTERM failed"));
    assert!(logs_contain("killpg SIGKILL failed"));
    assert!(logs_contain("browser child.wait() failed during reap"));

    let mut armed = true;
    let mut sent = Vec::new();
    reap_group(
        pgid,
        &mut armed,
        ready(Ok(ExitStatus::from_raw(0))),
        |_, signal| {
            sent.push(signal);
            Err(Errno::SRCH)
        },
        |_| unreachable!(),
    )
    .await;
    assert_eq!(sent, [Signal::TERM], "gone group must not receive KILL");
    assert!(!armed);

    armed = true;
    let started = Instant::now();
    reap_group(
        pgid,
        &mut armed,
        pending(),
        |_, _| Ok(()),
        |_| unreachable!(),
    )
    .await;
    assert!(
        !armed,
        "bounded wait must not rearm an already killed group"
    );
    assert_eq!(
        started.elapsed(),
        PGROUP_SIGTERM_GRACE + Duration::from_secs(2)
    );
    assert!(logs_contain("browser child did not exit within timeout"));
}

#[tokio::test(start_paused = true)]
#[tracing_test::traced_test]
async fn permission_denied_is_quiet_only_after_wait_and_a_confirmed_absent_group() {
    use std::os::unix::process::ExitStatusExt;
    for (index, probe_result) in [Err(Errno::SRCH), Ok(()), Err(Errno::PERM)]
        .into_iter()
        .enumerate()
    {
        let pgid = Pid::from_raw(42 + i32::try_from(index).unwrap()).unwrap();
        let waited = Cell::new(false);
        let mut armed = true;
        reap_group(
            pgid,
            &mut armed,
            async {
                waited.set(true);
                Ok(ExitStatus::from_raw(0))
            },
            |_, signal| {
                if signal == Signal::TERM {
                    Ok(())
                } else {
                    Err(Errno::PERM)
                }
            },
            |group| {
                assert_eq!(group, pgid);
                assert!(waited.get());
                probe_result
            },
        )
        .await;
        assert_eq!(armed, probe_result != Err(Errno::SRCH));
        assert_eq!(logs_contain(&format!("pgid={pgid}")), armed);
    }
}

#[test]
#[tracing_test::traced_test]
fn final_kill_warns_on_permission_failure_and_accepts_an_absent_group() {
    let pgid = Pid::from_raw(42).unwrap();
    warn_on_kill_failure(pgid, Some(Errno::SRCH));
    assert!(!logs_contain("killpg SIGKILL failed"));
    warn_on_kill_failure(pgid, Some(Errno::PERM));
    assert!(logs_contain("killpg SIGKILL failed"));
}

#[test]
fn lightpanda_delegates_dns_to_scout_and_has_an_isolated_home() {
    let cmd = browser_command(
        Path::new("/bin/lightpanda"),
        Path::new("/tmp/profile"),
        45123,
    );
    let cmd = cmd.as_std();
    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--http-proxy", "socks5h://127.0.0.1:45123"])
    );
    assert!(args.windows(2).any(|pair| pair == ["--host", "127.0.0.1"]));
    assert!(args.windows(2).any(|pair| pair == ["--port", "0"]));
    assert!(args.contains(&"--block-private-networks"));
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--block-cidrs", "-127.0.0.1/32"])
    );
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--block-urls", "file:*"])
    );
    assert!(
        cmd.get_envs()
            .any(|(key, value)| key == "HOME"
                && value == Some(Path::new("/tmp/profile").as_os_str()))
    );
}
