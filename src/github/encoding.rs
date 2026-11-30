use base64::{Engine as _, engine::general_purpose::STANDARD};
use encoding_rs::Encoding;
use tracing::debug;

use super::GitHubError;
use crate::charset::{Detection, detect};

/// How the encoding was determined.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) enum DetectionSource {
    /// User supplied `--encoding <label>`.
    Explicit,
    /// Byte-order mark found at the start of the content.
    Bom,
    /// chardetng auto-detected the encoding.
    Detected,
}

/// Result of decoding raw bytes into Unicode text.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) struct DecodeResult {
    pub(crate) text: String,
    /// The encoding label in lowercase (e.g. "shift_jis", "utf-8").
    pub(crate) encoding: String,
    pub(crate) source: DetectionSource,
}

/// Decode a base64-encoded string into raw bytes.
///
/// Encoding detection is handled separately by `decode_bytes`.
pub(super) fn decode_base64(encoded: &str) -> Result<Vec<u8>, GitHubError> {
    // GitHub inserts base64 line breaks; STANDARD rejects whitespace.
    // Use one short-lived buffer on this network-bound path instead of a streaming decoder.
    let clean: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD
        .decode(&clean)
        .map_err(|e| GitHubError::Decode(e.to_string()))
}

/// An explicit label or BOM is authoritative. Only undeclared text is guessed (ADR-0013).
pub(super) fn decode_bytes(bytes: &[u8], hint: Option<&str>) -> Result<DecodeResult, GitHubError> {
    let (encoding, text, source) = if let Some(label) = hint {
        let encoding = Encoding::for_label(label.as_bytes()).ok_or_else(|| {
            GitHubError::NonUtf8(format!(
                "Unknown encoding: '{label}'. Valid examples: utf-8, shift_jis, euc-jp, gbk"
            ))
        })?;
        let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
        if had_errors {
            return Err(GitHubError::NonUtf8(format!(
                "Could not decode content as '{label}'. Retry with --encoding <label>."
            )));
        }
        (encoding, text.into_owned(), DetectionSource::Explicit)
    } else if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let (text, had_errors) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
        if had_errors {
            debug!(
                encoding = encoding.name(),
                had_errors, "BOM-identified encoding produced replacement characters during decode"
            );
            return Err(GitHubError::NonUtf8(format!(
                "Content declares a {} BOM but does not decode as it. Retry with --encoding <label>.",
                encoding.name()
            )));
        }
        (encoding, text.into_owned(), DetectionSource::Bom)
    } else {
        if bytes.contains(&0) {
            return Err(GitHubError::NonUtf8(
                "File appears to be binary (contains null bytes). \
                Use --encoding utf-16le or --encoding utf-16be if this is a UTF-16 file without a BOM."
                    .to_owned(),
            ));
        }
        match detect(bytes) {
            Detection::Decoded(encoding, text) => (encoding, text, DetectionSource::Detected),
            failure => {
                // Suggest an untried guess, never one that produced replacement characters.
                let retry = if let Detection::Untrusted(encoding) = failure {
                    format!(
                        "Retry with --encoding {}. ",
                        encoding.name().to_ascii_lowercase()
                    )
                } else {
                    String::new()
                };
                return Err(GitHubError::NonUtf8(format!(
                    "File encoding could not be decoded. {retry}\
                    Use --encoding to specify the encoding (e.g., --encoding shift_jis, --encoding euc-jp)."
                )));
            }
        }
    };
    Ok(DecodeResult {
        text,
        encoding: encoding.name().to_ascii_lowercase(),
        source,
    })
}

#[cfg(test)]
mod tests;
