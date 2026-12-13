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

pub(super) async fn resolve(arg: Positional) -> Result<String, ScoutError> {
    let stdin = io::stdin();
    read_arg(arg, stdin.is_terminal(), stdin).await
}

async fn read_arg(
    (value, label, value_name): Positional,
    terminal: bool,
    stdin: impl Read + Send + 'static,
) -> Result<String, ScoutError> {
    let guidance = || {
        format!("Pass <{value_name}>, pipe it via stdin, or use `-` to read stdin interactively")
    };
    match value {
        Some(arg) if arg != "-" => return Ok(arg),
        None if terminal => {
            return Err(ScoutError::user_error(format!(
                "missing {label}. {}",
                guidance()
            )));
        }
        _ => {}
    }
    // why-not: a stalled stdin read on a spawn_blocking worker would keep the runtime from shutting down
    let (sender, receiver) = oneshot::channel();
    let read_error = |e| ScoutError::user_error(format!("failed to read stdin: {e}"));
    thread::Builder::new()
        .name("scout-stdin".into())
        .spawn(move || {
            let _ = sender.send(read_stdin(stdin));
        })
        .map_err(read_error)?;
    let text = timeout(STDIN_READ_TIMEOUT, receiver)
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
        .map_err(read_error)?;
    let text = crate::into_trimmed(text).into_string();
    if text.is_empty() {
        return Err(ScoutError::user_error(format!(
            "no {label} provided. {}",
            guidance()
        )));
    }
    Ok(text)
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
    use super::super::params::QUERY;
    use super::*;

    fn query(value: Option<&str>) -> Positional {
        (value.map(str::to_owned), "query", QUERY)
    }

    const GUIDANCE: &str =
        "Pass <QUERY>, pipe it via stdin, or use `-` to read stdin interactively";

    #[tokio::test]
    async fn stdin_reads_at_most_one_probe_byte_and_keeps_the_whole_accepted_value() {
        use std::io::{Seek, Write};

        for size in [1_048_576, 1_048_577, 1_048_578] {
            let mut text = "a".repeat(size);
            if size == 1_048_576 {
                text.replace_range(size - 1.., "z");
            }
            let mut input = tempfile::tempfile().unwrap();
            input.write_all(text.as_bytes()).unwrap();
            for value in [None, Some("-")] {
                input.rewind().unwrap();
                let result = read_arg(query(value), false, input.try_clone().unwrap()).await;
                assert_eq!(input.stream_position().unwrap(), size.min(1_048_577) as u64);
                if size == 1_048_576 {
                    assert_eq!(result.unwrap(), text);
                } else {
                    assert_eq!(
                        result.unwrap_err().to_string(),
                        "failed to read stdin: stdin exceeds the 1 MiB (1,048,576 bytes) limit"
                    );
                }
            }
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
            let result = read_arg(query(value), terminal, bytes).await;
            match expected {
                Ok(text) => assert_eq!(result.unwrap(), text),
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
            let error = read_arg(query(None), false, bytes).await.unwrap_err();
            assert_eq!(error.to_string(), format!("failed to read stdin: {detail}"));
        }
    }

    #[tokio::test]
    async fn the_size_limit_precedes_utf8() {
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
            let error = read_arg(query(Some("-")), true, io::Cursor::new(bytes))
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), message);
        }
    }
}
