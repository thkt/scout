mod body_limit;
mod charset;
mod classify;
mod cli;
mod envelope;
mod fetch;
mod lookup;
mod markdown;
mod openalex;
mod parallel;
mod redacted;
mod retry;
mod search;
mod secret_source;
mod signals;
#[cfg(test)]
mod test_support;
mod tools;
mod wayback;
mod yaml;

const USER_AGENT: &str = concat!("scout/", env!("CARGO_PKG_VERSION"));

use std::env;
use std::io::{self, BufWriter, ErrorKind, IsTerminal, Write, stderr, stdout};
use std::ops::ControlFlow::{Break, Continue};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::Duration;

use envelope::{CommandOutput, Format};
use signals::{InterruptSignal, wait_for_signal};
use tokio::sync::watch;
use tokio::time::timeout;
use tools::{Scout, ScoutError};
use tracing_subscriber::filter::{Directive, LevelFilter};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(7);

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

async fn drive(
    cmd_fut: impl Future<Output = Result<CommandOutput, ScoutError>>,
    signal_fut: impl Future<Output = InterruptSignal>,
    cancel: &watch::Sender<bool>,
) -> Result<CommandOutput, ScoutError> {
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
    let cli = match cli::parse() {
        Continue(cli) => cli,
        Break(exit) => return exit,
    };
    let json_mode = cli.json;
    static WARNINGS: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    let defer_warnings = json_mode && env::var_os("RUST_LOG").is_none();
    if defer_warnings {
        let _ = tracing_subscriber::fmt()
            .with_max_level(LevelFilter::WARN)
            .with_ansi(false)
            .with_writer(|| WARNINGS.make_writer())
            .try_init();
    } else {
        init_tracing();
    }

    let format = if json_mode {
        Format::Json
    } else {
        Format::Markdown
    };
    let scout = match Scout::new(format) {
        Ok(s) => s,
        Err(e) => return emit_error(&e, json_mode),
    };
    let cancel = scout.cancel_handle();
    match drive(scout.run(cli.command), wait_for_signal(), cancel).await {
        Ok(output) => {
            let status = emit_success(output, json_mode, &mut stdout().lock());
            if defer_warnings && (status == ExitCode::SUCCESS || status == ExitCode::from(1)) {
                let _ = stderr()
                    .lock()
                    .write_all(&WARNINGS.lock().expect("warning log"));
            }
            status
        }
        Err(e) => emit_error(&e, json_mode),
    }
}

fn emit_success<W: Write>(output: CommandOutput, json_mode: bool, writer: &mut W) -> ExitCode {
    let completed = ExitCode::from(u8::from(output.degraded));
    let result = if json_mode {
        write_json_line(&output, writer)
    } else {
        let rendered = output.into_markdown();
        match rendered.as_bytes() {
            [] => Ok(()),
            bytes @ [.., b'\n'] => writer.write_all(bytes),
            bytes => writer
                .write_all(bytes)
                .and_then(|()| writer.write_all(b"\n")),
        }
    };
    stdout_exit(result, completed, json_mode)
}

fn write_json_line(output: &CommandOutput, writer: &mut impl Write) -> io::Result<()> {
    let mut buffered = BufWriter::new(writer);
    serde_json::to_writer(&mut buffered, output)?;
    buffered.write_all(b"\n")?;
    buffered.flush()
}

fn stdout_exit(result: io::Result<()>, completed: ExitCode, json_mode: bool) -> ExitCode {
    match result {
        Ok(()) => completed,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => emit_error(&ScoutError::io_error(e.to_string()), json_mode),
    }
}

fn emit_error(err: &ScoutError, json_mode: bool) -> ExitCode {
    let _ = writeln!(stderr().lock(), "{}", err.diagnostic_line(json_mode));
    ExitCode::from(err.error_kind().exit_code())
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::future::{pending, ready};
    use std::io::{self, Write};
    use std::process::ExitCode;

    use tokio::sync::watch;

    use super::{
        CommandOutput, InterruptSignal, ScoutError, drive, emit_success, init_tracing,
        sets_scout_level,
    };

    use crate::envelope::ErrorCode;

    #[tokio::test(start_paused = true)]
    async fn interrupt_returns_signal_and_notifies_current_and_late_subscribers() {
        let (cancel, rx) = watch::channel(false);
        let outcome = drive(pending(), ready(InterruptSignal::Sigint), &cancel).await;
        assert_matches!(outcome, Err(e) if e.error_kind().exit_code() == 130);
        assert!(
            *cancel.subscribe().borrow(),
            "late subscribers must see SIGINT"
        );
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
        let outcome = drive(ready(Ok(output)), pending(), &cancel).await;
        let completed = outcome.unwrap();
        assert_eq!(completed.markdown(), "hi");
        assert_eq!(completed.data(), &serde_json::json!({"markdown": "hi"}));
        assert!(!completed.degraded);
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
    fn stdout_terminates_nonempty_lines_once() {
        for (input, expected) in [("", ""), ("hello", "hello\n"), ("hello\n", "hello\n")] {
            let mut buf = Vec::new();
            let output = CommandOutput::ok(input.into(), serde_json::Value::Null);
            assert_eq!(emit_success(output, false, &mut buf), ExitCode::SUCCESS);
            assert_eq!(buf, expected.as_bytes(), "{input:?}");
        }
    }

    #[test]
    fn json_streams_escaped_text_and_flushes_the_final_newline() {
        #[derive(Default)]
        struct Sink {
            bytes: Vec<u8>,
            writes: usize,
            flushed: bool,
        }
        impl Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.flushed = true;
                Ok(())
            }
        }
        let text = "猫\n\"quoted\"\t".repeat(20_000);
        let output = CommandOutput::ok(String::new(), serde_json::json!({"markdown": text}));
        let expected = format!("{}\n", serde_json::to_string(&output).unwrap());
        let mut sink = Sink::default();
        assert_eq!(emit_success(output, true, &mut sink), ExitCode::SUCCESS);
        assert!(sink.flushed && sink.writes > 1);
        assert_eq!(sink.bytes, expected.as_bytes());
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
            let body_len = if json_mode {
                serde_json::to_vec(&output).unwrap().len()
            } else {
                output.markdown().len()
            };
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
    fn write_failure_emits_the_io_diagnostic_in_both_formats() {
        let message = io::Error::from(io::ErrorKind::StorageFull).to_string();
        let err = ScoutError::io_error(&message);
        err.assert_diagnostic(ErrorCode::IoError, &message, None);
    }

    #[test]
    fn interruption_output_reports_the_signal_and_exit_status() {
        for (sig, kind, message) in [
            (
                InterruptSignal::Sigint,
                ErrorCode::InterruptedSigint,
                "interrupted (SIGINT)",
            ),
            #[cfg(unix)]
            (
                InterruptSignal::Sigterm,
                ErrorCode::InterruptedSigterm,
                "interrupted (SIGTERM)",
            ),
        ] {
            let err = ScoutError::from(sig);
            err.assert_diagnostic(kind, message, None);
        }
    }
}
