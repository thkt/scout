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
    let (mut process, _reader) = spawn_chromium_pgroup(&browser.binary, 0).expect("fake launch");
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

#[test]
fn launch_arguments_keep_hardening_flag_order_and_carry_the_proxy_port() {
    for port in [0, 54321] {
        let args = build_launch_args(port);
        let (proxy, hardening): (Vec<_>, Vec<_>) = args
            .iter()
            .map(String::as_str)
            .partition(|a| a.starts_with("--proxy-") || *a == "--disable-quic");
        assert_eq!(
            hardening,
            [
                "--headless=new",
                "--disable-webrtc",
                "--disable-background-networking",
                "--disable-features=DnsOverHttps",
                "--disable-domain-reliability",
                "--no-pings",
                "--disable-extensions",
                "--no-first-run",
                "--disable-default-apps",
            ]
        );
        let server = format!("--proxy-server=socks5://127.0.0.1:{port}");
        for flag in [
            server.as_str(),
            "--proxy-bypass-list=<-loopback>",
            "--disable-quic",
        ] {
            assert!(proxy.contains(&flag), "missing {flag}");
        }
    }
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
        )
        .await;
        assert_eq!(sent, [Signal::TERM, Signal::KILL]);
        assert!(waited.get(), "wait must follow signal failure");
        assert_eq!(armed, kill_result == Err(Errno::PERM));
        if armed {
            kill_group_with(pgid, &mut armed, |_, signal| {
                assert_eq!(signal, Signal::KILL);
                Ok(())
            });
            assert!(!armed, "successful fallback must disarm");
        }
    }
    assert!(logs_contain("killpg SIGTERM failed"));
    assert!(logs_contain("killpg SIGKILL failed"));
    assert!(logs_contain("chromium child.wait() failed during reap"));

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
    )
    .await;
    assert_eq!(sent, [Signal::TERM], "gone group must not receive KILL");
    assert!(!armed);

    armed = true;
    let started = Instant::now();
    reap_group(pgid, &mut armed, pending(), |_, _| Ok(())).await;
    assert!(
        !armed,
        "bounded wait must not rearm an already killed group"
    );
    assert_eq!(
        started.elapsed(),
        PGROUP_SIGTERM_GRACE + Duration::from_secs(2)
    );
    assert!(logs_contain("chromium child did not exit within timeout"));
}
