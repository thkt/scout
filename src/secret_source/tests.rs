use super::*;
use Credential::{Brave, GitHub, Slack};
use std::cell::{Cell, RefCell};
use std::future::{Ready, pending, ready};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use tokio::time::{Instant, sleep};

const KEY: &str = "BRAVE_SEARCH_API_KEY";
const TOKEN: &str = "SLACK_TOKEN";
const DISABLE: &str = "SCOUT_NO_KEYCHAIN";

const GITHUB: &str = "GITHUB_TOKEN";
const GH: &str = "GH_TOKEN";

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

fn output(code: i32, stdout: &str, stderr: &str) -> io::Result<Output> {
    Ok(Output {
        status: ExitStatus::from_raw(code << 8),
        stdout: stdout.as_bytes().into(),
        stderr: stderr.as_bytes().into(),
    })
}

/// [T-KC001] [T-KC008] [T-KC009] [T-TOK001] [T-TOK002] [T-TOK007]
#[tokio::test]
async fn environment_priority_and_keychain_opt_out_skip_the_command() {
    let both = [(GITHUB, "preferred-token"), (GH, "fallback-token")];
    for (provider, env, mac, expected, reads) in [
        (
            Brave,
            &[(KEY, "from-env")][..],
            true,
            Some("from-env"),
            &[KEY][..],
        ),
        (
            Slack,
            &[(TOKEN, " xoxp-user ")],
            false,
            Some("xoxp-user"),
            &[TOKEN],
        ),
        (
            GitHub,
            &[(GITHUB, "test-token-from-env")],
            true,
            Some("test-token-from-env"),
            &[GITHUB],
        ),
        (GitHub, &both, true, Some("preferred-token"), &[GITHUB]),
        (
            GitHub,
            &[(GITHUB, "   "), (GH, "real-token")],
            true,
            Some("real-token"),
            &[GITHUB, GH],
        ),
        (Brave, &[(DISABLE, "1")], true, None, &[KEY, DISABLE]),
        (Slack, &[(DISABLE, " 1 ")], true, None, &[TOKEN, DISABLE]),
        (Brave, &[], false, None, &[KEY]),
    ] {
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
        assert_eq!(answer.as_ref().map(Redacted::expose), expected);
    }
}

/// [T-KC002] [T-KC003] [T-KC007] [T-TOK003] [T-TOK005]
#[tokio::test]
async fn fallback_command_uses_the_expected_program_arguments_and_stdout() {
    for (provider, env, stdout, expected) in [
        (Brave, &[][..], "from-keychain\n", Some("from-keychain")),
        (
            Brave,
            &[(KEY, "   ")],
            "from-keychain\n",
            Some("from-keychain"),
        ),
        (Brave, &[], " \n", None),
        (Slack, &[(DISABLE, "0")], "xoxp-user\n", Some("xoxp-user")),
        (GitHub, &[], "gho_abc123\n", Some("gho_abc123")),
        (GitHub, &[(DISABLE, "1")], "  \n", None),
    ] {
        let reads: &[&str] = match provider {
            Brave => &[KEY, DISABLE],
            Slack => &[TOKEN, DISABLE],
            GitHub => &[GITHUB, GH],
        };
        let observed = RefCell::default();
        let called = Cell::new(false);
        let answer = resolve(
            provider,
            env_from(env, &observed),
            provider != GitHub,
            |cmd| {
                assert_eq!(*observed.borrow(), reads);
                called.set(true);
                let (program, args): (_, &[&str]) = match provider {
                    Brave => (
                        "/usr/bin/security",
                        &["find-generic-password", "-s", KEY, "-w"],
                    ),
                    Slack => (
                        "/usr/bin/security",
                        &["find-generic-password", "-s", TOKEN, "-w"],
                    ),
                    GitHub => ("gh", &["auth", "token"]),
                };
                assert_eq!(cmd.as_std().get_program(), program);
                assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), args);
                assert!(cmd.get_kill_on_drop());
                ready(output(0, stdout, ""))
            },
        )
        .await;
        assert!(called.get());
        assert_eq!(observed.into_inner(), reads);
        assert_eq!(answer.as_ref().map(Redacted::expose), expected);
    }
}

/// [T-KC004] [T-TOK004] The log's level and message distinguish a missing item.
#[tracing_test::traced_test]
#[tokio::test]
async fn failed_children_withhold_output_and_report_the_exit() {
    for (provider, code, level, message, stderr) in [
        (
            Brave,
            44,
            "DEBUG",
            "no keychain item; stderr withheld",
            "leaked_keychain_detail",
        ),
        (
            Brave,
            1,
            "WARN",
            "keychain lookup failed; stderr withheld",
            "leaked_keychain_detail",
        ),
        (
            GitHub,
            1,
            "WARN",
            "gh auth token failed",
            "error: token gho_leaked_secret is invalid",
        ),
    ] {
        let answer = resolve(
            provider,
            |_| None,
            true,
            |_| ready(output(code, "unused-secret", stderr)),
        )
        .await;
        assert!(answer.is_none());
        let expected_code = if provider == GitHub {
            format!("(code {code})")
        } else {
            format!("code={code}")
        };
        logs_assert(|lines| {
            let last = lines.last().copied().unwrap_or_default();
            if last.split_whitespace().any(|word| word == level)
                && last.contains(message)
                && last.contains("stderr withheld")
                && last.contains(&expected_code)
            {
                Ok(())
            } else {
                Err(format!("unexpected diagnostic: {last}"))
            }
        });
    }
    for hidden in [
        "leaked_keychain_detail",
        "gho_leaked_secret",
        "unused-secret",
    ] {
        assert!(!logs_contain(hidden));
    }
}

/// [T-KC005] [T-KC006] [T-TOK006] Both fallback paths give up after five seconds.
#[tokio::test(start_paused = true)]
async fn unavailable_or_timed_out_child_returns_no_credential() {
    for provider in [Brave, GitHub] {
        let answer = resolve(
            provider,
            |_| None,
            true,
            |_| ready(Err(io::ErrorKind::NotFound.into())),
        )
        .await;
        assert!(answer.is_none());
        let start = Instant::now();
        let answer = resolve(
            provider,
            |_| None,
            true,
            |_| async {
                if provider == GitHub {
                    sleep(Duration::from_secs(10)).await;
                    output(0, "too-late", "")
                } else {
                    pending().await
                }
            },
        )
        .await;
        assert!(answer.is_none());
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }
}
