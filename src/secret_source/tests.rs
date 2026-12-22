use super::*;
use std::cell::RefCell;
use std::future::{Ready, pending, ready};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use tokio::time::Instant;

const API_KEY: &str = "PARALLEL_API_KEY";
const DISABLE: &str = "SCOUT_NO_KEYCHAIN";

fn env_from<'a>(
    vars: &'a [(&'a str, &'a str)],
    reads: &'a RefCell<Vec<String>>,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |key| {
        reads.borrow_mut().push(key.into());
        vars.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).into())
    }
}

fn output(code: i32, stdout: impl AsRef<[u8]>, stderr: &str) -> io::Result<Output> {
    Ok(Output {
        status: ExitStatus::from_raw(code << 8),
        stdout: stdout.as_ref().into(),
        stderr: stderr.as_bytes().into(),
    })
}

async fn command_result(result: io::Result<Output>) -> Result<Option<Redacted>, SecretLookupError> {
    resolve(|_| None, true, |_| ready(result)).await
}

#[tokio::test]
async fn environment_priority_and_keychain_opt_out_skip_the_command() {
    let check = async |env: &[(&str, &str)], mac, expected: Option<&str>, reads: &[&str]| {
        let observed = RefCell::default();
        let answer = resolve(
            env_from(env, &observed),
            mac,
            |_| -> Ready<io::Result<Output>> { panic!("unexpected credential command") },
        )
        .await;
        assert_eq!(observed.into_inner(), reads);
        assert_eq!(answer.unwrap().as_ref().map(Redacted::expose), expected);
    };
    for mac in [false, true] {
        for raw in ["parallel-env", "  parallel-env  "] {
            check(&[(API_KEY, raw)], mac, Some("parallel-env"), &[API_KEY]).await;
        }
    }
    for disabled in ["1", " 1 "] {
        check(&[(DISABLE, disabled)], true, None, &[API_KEY, DISABLE]).await;
    }
    check(&[], false, None, &[API_KEY]).await;
}

#[tokio::test]
async fn fallback_command_uses_the_expected_program_arguments_and_stdout() {
    for (env, stdout) in [
        (&[][..], "from-keychain"),
        (&[(API_KEY, "   ")], "from-keychain\n"),
    ] {
        let reads = &[API_KEY, DISABLE];
        let observed = RefCell::default();
        let mut called = false;
        let answer = resolve(env_from(env, &observed), true, |cmd| {
            called = true;
            assert_eq!(*observed.borrow(), reads);
            assert_eq!(cmd.as_std().get_program(), "/usr/bin/security");
            assert_eq!(
                cmd.as_std().get_args().collect::<Vec<_>>(),
                ["find-generic-password", "-s", API_KEY, "-w"]
            );
            assert!(cmd.get_kill_on_drop());
            ready(output(0, stdout, ""))
        })
        .await;
        assert!(called);
        assert_eq!(observed.into_inner(), reads);
        assert_eq!(
            answer.unwrap().as_ref().map(Redacted::expose),
            Some("from-keychain")
        );
    }
}

#[tracing_test::traced_test]
#[tokio::test(start_paused = true)]
async fn fallback_command_start_and_timeout_failures_are_distinct_from_absence() {
    assert!(command_result(output(44, "", "")).await.unwrap().is_none());
    let failed = command_result(Err(io::ErrorKind::NotFound.into()))
        .await
        .unwrap_err();
    assert_eq!(failed.reason, "credential command could not start");
    let start = Instant::now();
    let timed_out = resolve(|_| None, true, |_| async { pending().await })
        .await
        .unwrap_err();
    assert_eq!(timed_out.reason, "credential command timed out after 5s");
    assert_eq!(start.elapsed(), Duration::from_secs(5));
}

#[tracing_test::traced_test]
#[tokio::test]
async fn search_keychain_rejects_failed_commands_and_unusable_keys() {
    for (exit, bytes) in [(1, &b""[..]), (0, b" \n"), (0, &[0xff])] {
        let failure = command_result(output(exit, bytes, "private-keychain-error"))
            .await
            .unwrap_err()
            .to_string();
        let reason = if exit == 1 {
            "credential command exited with code 1"
        } else {
            "Keychain returned an empty or invalid key"
        };
        assert_eq!(
            failure,
            format!("Parallel credential lookup failed for {API_KEY}: {reason}")
        );
        assert!(!failure.contains("private-keychain-error"), "{failure}");
    }
    assert!(logs_contain("keychain lookup failed"));
    assert!(!logs_contain("private-keychain-error"));
}
