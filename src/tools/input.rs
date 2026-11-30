//! Resolve CLI positionals in order from arguments and one optional stdin read.

use std::io::{self, IsTerminal, Read};
use std::thread;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;
use tracing::warn;

use super::ScoutError;

const MAX_STDIN_BYTES: u64 = 1_048_576;
const STDIN_READ_TIMEOUT: Duration = Duration::from_secs(30);

type Positional = (Option<String>, &'static str, &'static str);

pub(super) async fn resolve<const N: usize>(
    args: [Positional; N],
) -> Result<[String; N], ScoutError> {
    let stdin = io::stdin();
    read_args(args, stdin.is_terminal(), stdin).await
}

async fn read_args<const N: usize>(
    args: [Positional; N],
    terminal: bool,
    stdin: impl Read + Send + 'static,
) -> Result<[String; N], ScoutError> {
    let buffer = if args.iter().any(|(value, _, _)| match value.as_deref() {
        Some("-") => true,
        None => !terminal,
        Some(_) => false,
    }) {
        // A stalled terminal or pipe can block an OS read after cancellation.
        // The runtime waits for its own blocking workers on exit, so this read
        // must be independent of the runtime for deadlines and signals to work.
        let (sender, receiver) = oneshot::channel();
        let read_error = |e| ScoutError::user_error(format!("failed to read stdin: {e}"));
        thread::Builder::new()
            .name("scout-stdin".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = stdin
                    .take(MAX_STDIN_BYTES)
                    .read_to_end(&mut bytes)
                    .and_then(|_| {
                        String::from_utf8(bytes)
                            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
                    });
                let _ = sender.send(result);
            })
            .map_err(read_error)?;
        timeout(STDIN_READ_TIMEOUT, receiver)
            .await
            .map_err(|_| {
                warn!(
                    target: "scout::tools",
                    timeout_secs = STDIN_READ_TIMEOUT.as_secs(),
                    "stdin read timed out"
                );
                ScoutError::user_error(format!(
                    "stdin read timed out after {}s; upstream writer may be stalled",
                    STDIN_READ_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| ScoutError::internal_bug(format!("stdin reader stopped: {e}")))?
            .map_err(read_error)?
    } else {
        String::new()
    };

    let mut remaining = Some(buffer.trim());
    let mut resolved = [const { String::new() }; N];
    for ((value, label, placeholder), slot) in args.into_iter().zip(&mut resolved) {
        let dash = value.is_some();
        if let Some(arg) = value
            && arg != "-"
        {
            *slot = arg;
            continue;
        }
        let Some(text) = remaining.take() else {
            let message = if dash {
                format!("stdin already read — cannot use `-` for {label}")
            } else {
                format!(
                    "no {label} provided. Pass {placeholder} as an argument (stdin was already read by the previous argument)"
                )
            };
            return Err(ScoutError::user_error(message));
        };
        let reason = if terminal && !dash {
            format!("missing {label}")
        } else if text.is_empty() {
            format!("no {label} provided")
        } else {
            slot.push_str(text);
            continue;
        };
        return Err(ScoutError::user_error(format!(
            "{reason}. Pass {placeholder}, pipe it via stdin, or use `-` to read stdin interactively"
        )));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(value: Option<&str>) -> Positional {
        (value.map(str::to_owned), "query", "<QUERY>")
    }

    const GUIDANCE: &str =
        "Pass <QUERY>, pipe it via stdin, or use `-` to read stdin interactively";

    /// [T-S002] [T-S003] [T-S004] [T-S005] [T-S006] [T-S007] [T-S008] Explicit values win, pipes trim, and only a dash reads a terminal.
    #[tokio::test]
    async fn positional_sources() {
        for (value, terminal, bytes, expected) in [
            (Some(" from_arg "), false, &[0xff][..], Ok(" from_arg ")),
            (None, false, b"  facebook/react\n", Ok("facebook/react")),
            (Some("-"), true, b"from_stdin", Ok("from_stdin")),
            (None, true, &[0xff], Err("missing query")),
            (None, false, b"   ", Err("no query provided")),
            (Some("-"), true, b"", Err("no query provided")),
        ] {
            let result = read_args([query(value)], terminal, bytes).await;
            match expected {
                Ok(text) => assert_eq!(result.unwrap(), [text]),
                Err(reason) => assert_eq!(
                    result.unwrap_err().to_string(),
                    format!("{reason}. {GUIDANCE}")
                ),
            }
        }
    }

    /// [T-S009] Invalid stdin identifies the byte offset and incomplete sequences.
    #[tokio::test]
    async fn invalid_utf8_reports_the_offset_and_incomplete_sequence() {
        for (bytes, detail) in [
            (
                &b"ab\xff"[..],
                "invalid utf-8 sequence of 1 bytes from index 2",
            ),
            (
                &b"a\xe3\x81"[..],
                "incomplete utf-8 byte sequence from index 1",
            ),
        ] {
            let error = read_args([query(None)], false, bytes).await.unwrap_err();
            assert_eq!(error.to_string(), format!("failed to read stdin: {detail}"));
        }
    }

    /// [T-SR001] [T-SR002] [T-SR004] [T-SR005] Explicit arguments preserve the buffer, the first
    /// stdin consumer takes it, and a second gets guidance specific to its spelling.
    #[tokio::test]
    async fn one_read_for_all_positionals() {
        for (first, second, expected) in [
            (Some("repo"), Some("file"), Ok(["repo", "file"])),
            (None, Some("file"), Ok(["piped", "file"])),
            (Some("repo"), None, Ok(["repo", "piped"])),
            (
                None,
                Some("-"),
                Err("stdin already read — cannot use `-` for path"),
            ),
            (
                Some("-"),
                None,
                Err(
                    "no path provided. Pass <FILE_PATH> as an argument (stdin was already read by the previous argument)",
                ),
            ),
        ] {
            let args = [
                query(first),
                (second.map(str::to_owned), "path", "<FILE_PATH>"),
            ];
            let result = read_args(args, false, &b"piped"[..]).await;
            match expected {
                Ok(values) => assert_eq!(result.unwrap(), values),
                Err(message) => assert_eq!(result.unwrap_err().to_string(), message),
            }
        }
    }
}
