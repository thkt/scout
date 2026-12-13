use super::*;
use Credential::{Brave, Parallel};
use std::cell::{Cell, RefCell};
use std::future::{Ready, pending, ready};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use tokio::time::Instant;

const PARALLEL_KEY: &str = "PARALLEL_API_KEY";
const KEY: &str = "BRAVE_SEARCH_API_KEY";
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

async fn command_result(
    credential: Credential,
    result: io::Result<Output>,
) -> Result<Option<Redacted>, SecretLookupError> {
    resolve(credential, |_| None, true, |_| ready(result)).await
}

#[tokio::test]
async fn environment_priority_and_keychain_opt_out_skip_the_command() {
    let check =
        async |provider, env: &[(&str, &str)], mac, expected: Option<&str>, reads: &[&str]| {
            let observed = RefCell::default();
            let answer = resolve(
                provider,
                env_from(env, &observed),
                mac,
                |_| -> Ready<io::Result<Output>> {
                    panic!("unexpected credential command for {provider:?}")
                },
            )
            .await;
            assert_eq!(observed.into_inner(), reads);
            assert_eq!(answer.unwrap().as_ref().map(Redacted::expose), expected);
        };
    for (provider, key, raw) in [
        (Brave, KEY, "from-env"),
        (Parallel, PARALLEL_KEY, "parallel-env"),
    ] {
        for mac in [false, true] {
            check(provider, &[(key, raw)], mac, Some(raw.trim()), &[key]).await;
        }
        for disabled in ["1", " 1 "] {
            check(
                provider,
                &[(DISABLE, disabled)],
                true,
                None,
                &[key, DISABLE],
            )
            .await;
        }
        check(provider, &[], false, None, &[key]).await;
    }
}

#[tokio::test]
async fn fallback_command_uses_the_expected_program_arguments_and_stdout() {
    for (provider, env, stdout) in [
        (Parallel, &[][..], "from-parallel-keychain"),
        (Brave, &[], "from-keychain\n"),
        (Brave, &[(KEY, "   ")], "from-keychain\n"),
    ] {
        let reads: &[&str] = match provider {
            Parallel => &[PARALLEL_KEY, DISABLE],
            Brave => &[KEY, DISABLE],
        };
        let observed = RefCell::default();
        let called = Cell::new(false);
        let answer = resolve(provider, env_from(env, &observed), true, |cmd| {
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
    for provider in [Parallel, Brave] {
        let answer = command_result(provider, Err(io::ErrorKind::NotFound.into())).await;
        assert!(answer.is_err());
        let start = Instant::now();
        let answer = resolve(provider, |_| None, true, |_| async { pending().await }).await;
        assert!(answer.is_err());
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }
}

#[tokio::test]
async fn search_keychain_rejects_failed_commands_and_unusable_keys() {
    for (provider, key) in [(Parallel, PARALLEL_KEY), (Brave, KEY)] {
        for (exit, bytes) in [(1, &b""[..]), (0, b" \n"), (0, &[0xff])] {
            let failure = command_result(provider, output(exit, bytes, "private-keychain-error"))
                .await
                .unwrap_err()
                .to_string();
            assert!(failure.contains(key), "{failure}");
            assert!(!failure.contains("private-keychain-error"), "{failure}");
        }
    }
}
