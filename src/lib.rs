mod body_limit;
mod brave;
mod charset;
mod classify;
mod cli;
mod clock;
mod envelope;
mod fetch;
mod github;
mod markdown;
mod parallel;
mod redacted;
mod retry;
mod search;
mod secret_source;
mod signals;
mod slack;
#[cfg(test)]
mod test_support;
mod tools;
mod yaml;

const USER_AGENT: &str = concat!("scout/", env!("CARGO_PKG_VERSION"));

use std::env;
use std::io::{self, ErrorKind, IsTerminal, Write, stderr, stdout};
use std::ops::ControlFlow::{Break, Continue};
use std::process::ExitCode;
use std::time::Duration;

use envelope::CommandOutput;
use signals::{InterruptSignal, wait_for_signal};
use tokio::sync::watch;
use tokio::time::timeout;
use tools::{Scout, ScoutError};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::{Directive, LevelFilter};

const SUBPROCESS_CLEANUP_GRACE: Duration = Duration::from_secs(2);
const SHUTDOWN_DRAIN_TIMEOUT: Duration =
    fetch::BROWSER_CLOSE_TIMEOUT.saturating_add(SUBPROCESS_CLEANUP_GRACE);

fn into_trimmed(value: String) -> Box<str> {
    let trimmed = value.trim();
    if trimmed.len() == value.len() {
        value.into_boxed_str()
    } else {
        trimmed.into()
    }
}

fn init_tracing() {
    let rust_log = env::var("RUST_LOG").unwrap_or_default();
    let directives = rust_log.split(',').map(str::trim).filter(|s| !s.is_empty());
    let has_scout_level = directives.clone().any(sets_scout_level);
    let normalized = if rust_log.contains(char::is_whitespace) {
        directives.collect::<Vec<_>>().join(",")
    } else {
        rust_log
    };
    let mut filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::ERROR.into())
        .parse_lossy(normalized);
    if !has_scout_level {
        filter = filter.add_directive("scout=info".parse().expect("static directive is valid"));
    }
    let colour = stderr().is_terminal() && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let _ = tracing_subscriber::fmt()
        .with_writer(stderr)
        .with_ansi(colour)
        .with_env_filter(filter)
        .try_init();
}

fn sets_scout_level(directive: &str) -> bool {
    let target = directive
        .split_once('=')
        .map_or(directive, |(target, _)| target);
    ("scout".starts_with(target) || directive.parse::<LevelFilter>().is_ok())
        && directive.parse::<Directive>().is_ok()
}

async fn drive<C, S>(
    cmd_fut: C,
    signal_fut: S,
    cancel: &watch::Sender<bool>,
) -> Result<CommandOutput, ScoutError>
where
    C: Future<Output = Result<CommandOutput, ScoutError>>,
    S: Future<Output = InterruptSignal>,
{
    tokio::pin!(cmd_fut);
    tokio::select! {
        res = &mut cmd_fut => res,
        sig = signal_fut => {
            let (name, _) = sig.diagnostic();
            tracing::info!(signal = %name, "interrupted, draining for graceful close");
            cancel.send_replace(true);
            if timeout(SHUTDOWN_DRAIN_TIMEOUT, &mut cmd_fut).await.is_err() {
                tracing::warn!(
                    timeout_secs = SHUTDOWN_DRAIN_TIMEOUT.as_secs(),
                    "drain timed out; in-flight command was dropped before completion"
                );
            }
            Err(sig.into())
        }
    }
}

pub async fn run() -> ExitCode {
    init_tracing();

    let cli = match cli::parse() {
        Continue(cli) => cli,
        Break(exit) => return exit,
    };
    let json_mode = cli.json;

    let scout = match Scout::new(json_mode) {
        Ok(s) => s,
        Err(e) => return emit_error(&e, json_mode),
    };
    let cancel = scout.cancel_handle();
    match drive(scout.run(cli.command), wait_for_signal(), cancel).await {
        Ok(output) => emit_success(output, json_mode, &mut stdout().lock()),
        Err(e) => emit_error(&e, json_mode),
    }
}

fn emit_success<W: Write>(output: CommandOutput, json_mode: bool, writer: &mut W) -> ExitCode {
    let completed = ExitCode::from(u8::from(output.degraded));
    let rendered = output.render(json_mode);
    let result = match rendered.as_bytes() {
        [] => Ok(()),
        bytes @ [.., b'\n'] => writer.write_all(bytes),
        bytes => writer
            .write_all(bytes)
            .and_then(|()| writer.write_all(b"\n")),
    };
    stdout_exit(result, completed, json_mode)
}

fn stdout_exit(result: io::Result<()>, completed: ExitCode, json_mode: bool) -> ExitCode {
    match result {
        Ok(()) => completed,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => emit_error(&ScoutError::io_error(e.to_string()), json_mode),
    }
}

fn diagnostic_line(err: &ScoutError, json_mode: bool) -> String {
    if json_mode {
        err.json_line()
    } else {
        format!("error: {err}")
    }
}

fn emit_error(err: &ScoutError, json_mode: bool) -> ExitCode {
    let _ = writeln!(stderr().lock(), "{}", diagnostic_line(err, json_mode));
    ExitCode::from(err.exit_code())
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::future::{pending, ready};
    use std::io::{self, Write};
    use std::process::ExitCode;

    use tokio::sync::watch;

    use super::{
        CommandOutput, InterruptSignal, ScoutError, diagnostic_line, drive, emit_success,
        init_tracing, sets_scout_level,
    };

    #[tokio::test(start_paused = true)]
    async fn drive_returns_the_received_signal() {
        let cancel = watch::channel(false).0;
        let outcome = drive(
            pending::<Result<CommandOutput, ScoutError>>(),
            ready(InterruptSignal::Sigint),
            &cancel,
        )
        .await;
        assert_matches!(outcome, Err(e) if e.exit_code() == 130);
        assert!(
            *cancel.subscribe().borrow(),
            "late subscribers must see SIGINT"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drive_interrupt_notifies_cancel_handle() {
        let (cancel, rx) = watch::channel(false);
        let _ = drive(
            pending::<Result<CommandOutput, ScoutError>>(),
            ready(InterruptSignal::Sigint),
            &cancel,
        )
        .await;
        assert!(
            *rx.borrow(),
            "cancel handle must be notified so CDP can close gracefully"
        );
    }

    #[test]
    fn trimmed_input_reuses_exact_storage_and_releases_excess_capacity() {
        let large = "x".repeat(1_048_576).into_boxed_str().into_string();
        let address = large.as_ptr();
        let trimmed = super::into_trimmed(large);
        assert_eq!(trimmed.as_ptr(), address);
        assert_eq!(trimmed.len(), 1_048_576);

        let mut padded = String::with_capacity(1_048_576);
        padded.push_str("　猫　");
        let small = super::into_trimmed(padded).into_string();
        assert_eq!(small, "猫");
        assert_eq!(small.capacity(), small.len());
    }

    #[tokio::test]
    async fn drive_command_completion_wins_over_pending_signal() {
        let (cancel, rx) = watch::channel(false);
        let output = CommandOutput::ok(String::from("hi"), serde_json::json!({"markdown": "hi"}));
        let outcome = drive(
            ready(Ok::<_, ScoutError>(output)),
            pending::<InterruptSignal>(),
            &cancel,
        )
        .await;
        assert!(outcome.is_ok());
        assert!(
            !*rx.borrow(),
            "cancel must not fire when the command completes normally"
        );
    }

    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }

    #[test]
    fn sets_scout_level_follows_env_filter_matching() {
        for directive in [
            "off",
            "warn",
            "WARN",
            "3",
            "scout",
            "scout=debug",
            "scout=",
            "sc=off",
            "s",
        ] {
            assert!(sets_scout_level(directive), "{directive:?} sets scout");
        }
        for directive in [
            "hyper",
            "warning",
            "scout::fetch::cdp=trace",
            "scoutx=debug",
            "scout=garbage",
            "scout[span]=debug",
            "=debug",
            "",
        ] {
            assert!(!sets_scout_level(directive), "{directive:?} leaves scout");
        }
    }

    #[test]
    fn write_output_writes_no_line_for_empty_output() {
        let mut buf = Vec::new();
        let output = CommandOutput::ok("".into(), serde_json::Value::Null);
        assert_eq!(emit_success(output, false, &mut buf), ExitCode::SUCCESS);
        assert!(buf.is_empty());
    }

    #[test]
    fn write_output_appends_newline_when_missing() {
        let mut buf = Vec::new();
        let output = CommandOutput::ok("hello".into(), serde_json::Value::Null);
        assert_eq!(emit_success(output, false, &mut buf), ExitCode::SUCCESS);
        assert_eq!(&buf, b"hello\n");
    }

    #[test]
    fn write_output_preserves_existing_newline() {
        let mut buf = Vec::new();
        let output = CommandOutput::ok("hello\n".into(), serde_json::Value::Null);
        assert_eq!(emit_success(output, false, &mut buf), ExitCode::SUCCESS);
        assert_eq!(&buf, b"hello\n");
    }

    #[test]
    fn emit_success_preserves_write_failure_exit_codes() {
        struct FailingWriter {
            remaining: usize,
            kind: io::ErrorKind,
        }
        impl Write for FailingWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.remaining == 0 {
                    return Err(io::Error::from(self.kind));
                }
                let count = self.remaining.min(buf.len());
                self.remaining -= count;
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        for json_mode in [false, true] {
            let output =
                CommandOutput::ok("hello".into(), serde_json::json!({"markdown": "hello"}));
            let body_len = output.clone().render(json_mode).len();
            for remaining in [0, 2, body_len] {
                for (kind, expected) in [
                    (io::ErrorKind::BrokenPipe, ExitCode::SUCCESS),
                    (io::ErrorKind::StorageFull, ExitCode::from(74)),
                ] {
                    let mut writer = FailingWriter { remaining, kind };
                    assert_eq!(
                        emit_success(output.clone(), json_mode, &mut writer),
                        expected,
                        "failure after {remaining} bytes, {kind:?}, json_mode={json_mode}"
                    );
                }
            }
        }
    }

    #[test]
    fn write_failure_is_an_envelope_under_json() {
        let err = io::Error::from(io::ErrorKind::StorageFull);
        let line = diagnostic_line(&ScoutError::io_error(err.to_string()), true);
        let parsed: serde_json::Value =
            serde_json::from_str(&line).expect("write failure must be valid JSON under --json");
        assert_eq!(parsed["error"]["code"], "IO_ERROR");
        assert_eq!(parsed["error"]["retryable"], false);
    }

    #[test]
    fn write_failure_is_a_plain_line_without_json() {
        let err = io::Error::from(io::ErrorKind::StorageFull);
        let line = diagnostic_line(&ScoutError::io_error(err.to_string()), false);
        assert!(
            line.starts_with("error: "),
            "plain mode keeps the human-readable prefix, got: {line}"
        );
    }

    #[test]
    fn interruption_output_reports_the_signal_and_exit_status() {
        for (sig, exit, tag, message) in [
            (
                InterruptSignal::Sigint,
                130,
                "INTERRUPTED_SIGINT",
                "interrupted (SIGINT)",
            ),
            #[cfg(unix)]
            (
                InterruptSignal::Sigterm,
                143,
                "INTERRUPTED_SIGTERM",
                "interrupted (SIGTERM)",
            ),
        ] {
            let err = ScoutError::from(sig);
            assert_eq!(err.exit_code(), exit);
            assert_eq!(diagnostic_line(&err, false), format!("error: {message}"));
            let line = diagnostic_line(&err, true);
            let json: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(
                json["error"],
                serde_json::json!({
                    "code": tag, "message": message, "retryable": false,
                })
            );
        }
    }
}
