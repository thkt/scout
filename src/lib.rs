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

use envelope::{CommandOutput, ErrorCode, ErrorEnvelope, ErrorPayload, to_json_line};
use signals::{InterruptSignal, wait_for_signal};
use tokio::sync::watch;
use tokio::time::timeout;
use tools::{Scout, ScoutError};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::{Directive, LevelFilter};

/// Allow CDP close (5s) and subprocess cleanup, with a bounded interrupt delay.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(7);

#[cfg_attr(test, derive(Debug))]
enum Outcome<T> {
    Completed(T),
    Interrupted(InterruptSignal),
}

fn write_output<W: Write>(w: &mut W, output: &str) -> io::Result<()> {
    if output.is_empty() {
        // Zero search results must not create a phantom line in URL pipelines.
        return Ok(());
    }
    w.write_all(output.as_bytes())?;
    if !output.ends_with('\n') {
        w.write_all(b"\n")?;
    }
    Ok(())
}

/// Reuse an installed tracing subscriber when run is invoked again.
///
/// scout logs at INFO unless `RUST_LOG` sets the level of the whole crate
/// (`sets_scout_level`). A `RUST_LOG` that names only other crates or a scout
/// submodule keeps the rest of scout at INFO, so its warnings stay visible.
/// Colour is for a terminal only: an agent reading a piped stderr would
/// receive the escape bytes as text.
fn init_tracing() {
    // Trimmed once, so the filter and `sets_scout_level` read the same directives.
    let rust_log = env::var("RUST_LOG").unwrap_or_default();
    let directives: Vec<&str> = rust_log
        .split(',')
        .map(str::trim)
        .filter(|directive| !directive.is_empty())
        .collect();
    let mut filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::ERROR.into())
        .parse_lossy(directives.join(","));
    if !directives.iter().copied().any(sets_scout_level) {
        filter = filter.add_directive("scout=info".parse().expect("static directive is valid"));
    }
    let colour = stderr().is_terminal() && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let _ = tracing_subscriber::fmt()
        .with_writer(stderr)
        .with_ansi(colour)
        .with_env_filter(filter)
        .try_init();
}

/// Whether one `RUST_LOG` directive fixes the level of every scout target: a
/// bare global level such as `off`, or a directive whose target covers `scout`.
///
/// Follows how `EnvFilter` reads a directive. A bare token that is not a level
/// names a target. A directive covers the targets that start with its own, so
/// `sc=off` covers scout and `scout::fetch=trace` leaves the rest of scout
/// unset. A directive that fails to parse is dropped.
fn sets_scout_level(directive: &str) -> bool {
    if directive.parse::<Directive>().is_err() {
        return false;
    }
    match directive.split_once('=') {
        Some((target, _)) => "scout".starts_with(target),
        None => directive.parse::<LevelFilter>().is_ok() || "scout".starts_with(directive),
    }
}

/// On interrupt, notify CDP cancellation and drain before dropping the command.
/// Injected futures let tests check this ordering without OS signal handlers.
async fn drive<C, S>(
    cmd_fut: C,
    signal_fut: S,
    cancel: &watch::Sender<bool>,
) -> Outcome<Result<CommandOutput, ScoutError>>
where
    C: Future<Output = Result<CommandOutput, ScoutError>>,
    S: Future<Output = InterruptSignal>,
{
    tokio::pin!(cmd_fut);
    tokio::select! {
        res = &mut cmd_fut => Outcome::Completed(res),
        sig = signal_fut => {
            tracing::info!(signal = %sig, "interrupted, draining for graceful close");
            let _ = cancel.send(true);
            if timeout(SHUTDOWN_DRAIN_TIMEOUT, &mut cmd_fut).await.is_err() {
                tracing::warn!(
                    timeout_secs = SHUTDOWN_DRAIN_TIMEOUT.as_secs(),
                    "drain timed out; in-flight command was dropped before completion"
                );
            }
            Outcome::Interrupted(sig)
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
    let outcome = drive(scout.run(cli.command), wait_for_signal(), &cancel).await;
    match outcome {
        Outcome::Completed(Ok(output)) => emit_success(output, json_mode, &mut stdout().lock()),
        Outcome::Completed(Err(e)) => emit_error(&e, json_mode),
        Outcome::Interrupted(sig) => {
            let (exit, line) = interruption_output(sig, json_mode);
            eprintln!("{line}");
            exit
        }
    }
}

/// Inject the writer to test CLI rendering and exit codes without replacing
/// process streams or exposing a production endpoint override.
fn emit_success<W: Write>(output: CommandOutput, json_mode: bool, writer: &mut W) -> ExitCode {
    let rendered = if json_mode {
        to_json_line(&output.into_envelope())
    } else {
        output.into_markdown()
    };
    match write_output(writer, &rendered) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", write_failure_line(&e, json_mode));
            ExitCode::from(ErrorCode::IoError.exit_code())
        }
    }
}

/// Use the bare message so next_step occurs only once in the JSON.
fn render_json_error(err: &ScoutError) -> String {
    error_line(
        err.error_kind(),
        err.message(),
        err.next_step(),
        err.candidates(),
    )
}

fn bare_error_line(code: ErrorCode, message: &str) -> String {
    error_line(code, message, None, &[])
}

fn error_line(
    code: ErrorCode,
    message: &str,
    next_step: Option<&str>,
    candidates: &[String],
) -> String {
    to_json_line(&ErrorEnvelope {
        error: ErrorPayload {
            code,
            message,
            next_step,
            candidates,
            retryable: code.is_retryable(),
        },
    })
}

/// Write failures must obey the JSON stderr contract when requested.
fn write_failure_line(err: &io::Error, json_mode: bool) -> String {
    if json_mode {
        bare_error_line(ErrorCode::IoError, &err.to_string())
    } else {
        format!("error: {err}")
    }
}

/// ADR-0017's caller retry on exit 130 is a strategy, not a claim of transient
/// failure; the JSON retryable flag remains false.
fn interruption_output(sig: InterruptSignal, json_mode: bool) -> (ExitCode, String) {
    let code = match sig {
        InterruptSignal::Sigint => ErrorCode::InterruptedSigint,
        #[cfg(unix)]
        InterruptSignal::Sigterm => ErrorCode::InterruptedSigterm,
    };
    let message = format!("interrupted ({sig})");
    let line = if json_mode {
        bare_error_line(code, &message)
    } else {
        format!("error: {message}")
    };
    (ExitCode::from(code.exit_code()), line)
}

fn emit_error(err: &ScoutError, json_mode: bool) -> ExitCode {
    if json_mode {
        let line = render_json_error(err);
        eprintln!("{line}");
    } else {
        eprintln!("error: {err}");
    }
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
        CommandOutput, ErrorCode, InterruptSignal, Outcome, ScoutError, bare_error_line, drive,
        emit_success, init_tracing, interruption_output, sets_scout_level, write_failure_line,
        write_output,
    };

    /// [T-DRV001] A ready SIGINT beats a pending command.
    /// Paused time avoids waiting for the drain timeout.
    #[tokio::test(start_paused = true)]
    async fn drive_returns_the_received_signal() {
        let (cancel, _rx) = watch::channel(false);
        let outcome = drive(
            pending::<Result<CommandOutput, ScoutError>>(),
            ready(InterruptSignal::Sigint),
            &cancel,
        )
        .await;
        assert_matches!(outcome, Outcome::Interrupted(InterruptSignal::Sigint));
    }

    /// [T-DRV002] Interrupting a pending command sets the cancellation flag.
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

    /// [T-DRV003] A ready command beats a pending signal without setting cancellation.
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
        assert_matches!(outcome, Outcome::Completed(Ok(_)));
        assert!(
            !*rx.borrow(),
            "cancel must not fire when the command completes normally"
        );
    }

    /// [T-INIT001] A second tracing initialization must not panic.
    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }

    /// [T-INIT002] A directive sets scout's level only as a global level or a
    /// target covering `scout`. Other targets and unparsable directives do not.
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

    /// [T-W001]
    #[test]
    fn write_output_appends_newline_when_missing() {
        let mut buf = Vec::new();
        write_output(&mut buf, "hello").unwrap();
        assert_eq!(&buf, b"hello\n");
    }

    /// [T-W002] write_output preserves single trailing newline
    #[test]
    fn write_output_preserves_existing_newline() {
        let mut buf = Vec::new();
        write_output(&mut buf, "hello\n").unwrap();
        assert_eq!(&buf, b"hello\n");
    }

    /// [T-W003] BrokenPipe returns 0 and StorageFull returns 74 through the CLI
    /// success writer in both output modes.
    #[test]
    fn emit_success_preserves_write_failure_exit_codes() {
        struct FailingWriter(io::ErrorKind);
        impl Write for FailingWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(self.0))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        for json_mode in [false, true] {
            for (kind, expected) in [
                (io::ErrorKind::BrokenPipe, ExitCode::SUCCESS),
                (io::ErrorKind::StorageFull, ExitCode::from(74)),
            ] {
                let output = CommandOutput::ok(
                    String::from("hello"),
                    serde_json::json!({"markdown": "hello"}),
                );
                assert_eq!(
                    emit_success(output, json_mode, &mut FailingWriter(kind)),
                    expected,
                    "incorrect exit code for {kind:?} with json_mode={json_mode}"
                );
            }
        }
    }

    /// [T-W004] Write-failure rendering produces JSON IO_ERROR, retryable=false.
    #[test]
    fn write_failure_is_an_envelope_under_json() {
        let err = io::Error::from(io::ErrorKind::StorageFull);
        let line = write_failure_line(&err, true);
        let parsed: serde_json::Value =
            serde_json::from_str(&line).expect("write failure must be valid JSON under --json");
        assert_eq!(parsed["error"]["code"], "IO_ERROR");
        assert_eq!(parsed["error"]["retryable"], false);
    }

    /// [T-W005] without `--json` a stdout write failure stays a plain line
    #[test]
    fn write_failure_is_a_plain_line_without_json() {
        let err = io::Error::from(io::ErrorKind::StorageFull);
        let line = write_failure_line(&err, false);
        assert!(
            line.starts_with("error: "),
            "plain mode keeps the human-readable prefix, got: {line}"
        );
    }

    /// [T-W007] [T-W008] [T-W009] Both output modes report the
    /// observed signal and return its documented process status.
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
            let (status, plain) = interruption_output(sig, false);
            assert_eq!(status, ExitCode::from(exit));
            assert_eq!(plain, format!("error: {message}"));
            let (status, line) = interruption_output(sig, true);
            assert_eq!(status, ExitCode::from(exit));
            let json: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(
                json["error"],
                serde_json::json!({
                    "code": tag, "message": message, "retryable": false,
                })
            );
        }
    }

    /// [T-W006] Usage/IO failures are non-retryable; temporary failures/timeouts
    /// are retryable in the bare-error envelope.
    #[test]
    fn bare_error_line_derives_retryable_from_the_code() {
        for (code, expected) in [
            (ErrorCode::UsageError, false),
            (ErrorCode::IoError, false),
            (ErrorCode::TempFailure, true),
            (ErrorCode::Timeout, true),
        ] {
            let parsed: serde_json::Value =
                serde_json::from_str(&bare_error_line(code, "boom")).expect("valid JSON");
            assert_eq!(
                parsed["error"]["retryable"], expected,
                "retryable for {code:?} should follow ErrorCode::is_retryable"
            );
        }
    }
}
