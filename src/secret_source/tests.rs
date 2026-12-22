use super::*;
use std::cell::{Cell, RefCell};
use std::future::{Ready, pending, ready};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use tokio::time::Instant;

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
    let key = KEY;
    let raw = "parallel-env";
    for mac in [false, true] {
        check(&[(key, raw)], mac, Some(raw.trim()), &[key]).await;
    }
    for disabled in ["1", " 1 "] {
        check(&[(DISABLE, disabled)], true, None, &[key, DISABLE]).await;
    }
    check(&[], false, None, &[key]).await;
}

#[tokio::test]
async fn fallback_command_uses_the_expected_program_arguments_and_stdout() {
    for (env, stdout) in [
        (&[][..], "from-keychain"),
        (&[(KEY, "   ")], "from-keychain\n"),
    ] {
        let reads = &[KEY, DISABLE];
        let observed = RefCell::default();
        let called = Cell::new(false);
        let answer = resolve(env_from(env, &observed), true, |cmd| {
            assert_eq!(*observed.borrow(), reads);
            called.set(true);
            let (program, args): (_, &[&str]) = {
                (
                    "/usr/bin/security",
                    &["find-generic-password", "-s", reads[0], "-w"],
                )
            };
            assert_eq!(cmd.as_std().get_program(), program);
            assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), args);
            assert!(cmd.get_kill_on_drop());
            ready(output(0, stdout, ""))
        })
        .await;
        assert!(called.get());
        assert_eq!(observed.into_inner(), reads);
        let trimmed = stdout.trim();
        let expected = (!trimmed.is_empty()).then_some(trimmed);
        assert_eq!(answer.unwrap().as_ref().map(Redacted::expose), expected);
    }
}

#[tracing_test::traced_test]
#[tokio::test(start_paused = true)]
async fn fallback_command_start_and_timeout_failures_are_distinct_from_absence() {
    let answer = command_result(Err(io::ErrorKind::NotFound.into())).await;
    assert!(answer.is_err());
    let start = Instant::now();
    let answer = resolve(|_| None, true, |_| async { pending().await }).await;
    assert!(answer.is_err());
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
        assert!(failure.contains(KEY), "{failure}");
        assert!(!failure.contains("private-keychain-error"), "{failure}");
    }
    assert!(logs_contain("keychain lookup failed"));
    assert!(!logs_contain("private-keychain-error"));
}
