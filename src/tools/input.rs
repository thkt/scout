use std::io::{self, IsTerminal, Read};
use std::thread;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;
use tracing::warn;

use super::ScoutError;

const MAX_STDIN_BYTES: usize = 1_048_576;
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
    let needs_stdin = args
        .iter()
        .any(|(value, _, _)| value.as_deref().map_or(!terminal, |arg| arg == "-"));
    let mut remaining = Some(if needs_stdin {
        // why-not: spawn_blocking; runtime shutdown waits for its blocking workers, so a stalled stdin read would outlive deadlines and signals
        let (sender, receiver) = oneshot::channel();
        let read_error = |e| ScoutError::user_error(format!("failed to read stdin: {e}"));
        thread::Builder::new()
            .name("scout-stdin".into())
            .spawn(move || {
                let _ = sender.send(read_stdin(stdin));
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
    });

    let mut resolved = [const { String::new() }; N];
    for ((value, label, value_name), slot) in args.into_iter().zip(&mut resolved) {
        let dash = value.is_some();
        if let Some(arg) = value.filter(|arg| arg != "-") {
            *slot = arg;
            continue;
        }
        let guidance = format_args!(
            "Pass <{value_name}>, pipe it via stdin, or use `-` to read stdin interactively"
        );
        let message = match remaining.take() {
            None if dash => format!("stdin already read — cannot use `-` for {label}"),
            None => format!(
                "no {label} provided. Pass <{value_name}> as an argument (stdin was already read by the previous argument)"
            ),
            Some(_) if terminal && !dash => format!("missing {label}. {guidance}"),
            Some(text) => {
                *slot = crate::into_trimmed(text).into_string();
                if !slot.is_empty() {
                    continue;
                }
                format!("no {label} provided. {guidance}")
            }
        };
        return Err(ScoutError::user_error(message));
    }
    Ok(resolved)
}

fn read_stdin(stdin: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    stdin
        .take((MAX_STDIN_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_STDIN_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "stdin exceeds the 1 MiB (1,048,576 bytes) limit",
        ));
    }
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::super::params::{FILE_PATH, QUERY};
    use super::*;

    fn query(value: Option<&str>) -> Positional {
        (value.map(str::to_owned), "query", QUERY)
    }

    const GUIDANCE: &str =
        "Pass <QUERY>, pipe it via stdin, or use `-` to read stdin interactively";

    #[tokio::test]
    async fn one_mib_ascii_stdin_is_returned_in_full() {
        let expected = format!("{}z", "a".repeat(1_048_575));
        for value in [None, Some("-")] {
            let result = read_args(
                [query(value)],
                false,
                io::Cursor::new(expected.clone().into_bytes()),
            )
            .await
            .unwrap();
            assert_eq!(result, [expected.as_str()]);
        }
    }

    #[tokio::test]
    async fn oversized_ascii_stdin_is_rejected_after_only_one_probe_byte() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountedInput {
            bytes: io::Cursor<Vec<u8>>,
            count: Arc<AtomicUsize>,
        }

        impl Read for CountedInput {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.bytes.read(buffer)?;
                self.count.fetch_add(count, Ordering::SeqCst);
                Ok(count)
            }
        }

        for size in [1_048_577, 1_048_578] {
            let count = Arc::new(AtomicUsize::new(0));
            let input = CountedInput {
                bytes: io::Cursor::new(vec![b'a'; size]),
                count: count.clone(),
            };
            let result = read_args([query(None)], false, input).await;
            assert!(
                result.is_err(),
                "{size} bytes must not be silently truncated"
            );
            let message = result.unwrap_err().to_string().to_ascii_lowercase();
            assert!(message.contains("stdin"), "{message}");
            assert!(message.contains("1 mib"), "{message}");
            assert_eq!(count.load(Ordering::SeqCst), 1_048_577);
        }
    }

    #[tokio::test]
    async fn explicit_value_wins_pipe_is_trimmed_and_only_dash_reads_a_terminal() {
        for (value, terminal, bytes, expected) in [
            (Some(" from_arg "), false, &[0xff][..], Ok(" from_arg ")),
            (None, false, b"  facebook/react\n", Ok("facebook/react")),
            (None, false, "\u{3000}猫 文\u{a0}".as_bytes(), Ok("猫 文")),
            (
                None,
                false,
                "\u{2002}\u{a0}".as_bytes(),
                Err("no query provided"),
            ),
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

    #[tokio::test]
    async fn read_errors_precede_positional_errors_and_the_size_limit_precedes_utf8() {
        let args = || [query(None), (Some("-".into()), "path", FILE_PATH)];
        for (bytes, message) in [
            (
                vec![0xff],
                "failed to read stdin: invalid utf-8 sequence of 1 bytes from index 0",
            ),
            (
                vec![0xff; MAX_STDIN_BYTES + 1],
                "failed to read stdin: stdin exceeds the 1 MiB (1,048,576 bytes) limit",
            ),
        ] {
            let error = read_args(args(), true, io::Cursor::new(bytes))
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), message);
        }
        let error = read_args(args(), true, &b"value"[..]).await.unwrap_err();
        assert_eq!(error.to_string(), format!("missing query. {GUIDANCE}"));
    }

    #[tokio::test]
    async fn first_stdin_consumer_takes_the_read_and_a_second_gets_spelling_specific_guidance() {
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
            let args = [query(first), (second.map(str::to_owned), "path", FILE_PATH)];
            let result = read_args(args, false, &b"piped"[..]).await;
            match expected {
                Ok(values) => assert_eq!(result.unwrap(), values),
                Err(message) => assert_eq!(result.unwrap_err().to_string(), message),
            }
        }
    }
}
