use base64::{Engine as _, engine::general_purpose::STANDARD};
use encoding_rs::Encoding;
use tracing::debug;

use super::GitHubError;
use crate::charset::{DetectionError, detect};

#[derive(Debug)]
pub(crate) struct DecodeResult {
    pub(crate) text: String,
    pub(crate) encoding_label: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct EncodingHint<'a> {
    label: &'a str,
    encoding: &'static Encoding,
}

impl<'a> EncodingHint<'a> {
    pub(crate) fn parse(label: &'a str) -> Result<Self, GitHubError> {
        let encoding = Encoding::for_label(label.as_bytes()).ok_or_else(|| {
            GitHubError::NonUtf8(format!(
                "Unknown encoding: '{label}'. Valid examples: utf-8, shift_jis, euc-jp, gbk"
            ))
        })?;
        Ok(Self { label, encoding })
    }
}

pub(crate) fn decode_content(
    mut encoded: String,
    hint: Option<EncodingHint<'_>>,
) -> Result<DecodeResult, GitHubError> {
    encoded.retain(|c| !c.is_whitespace());
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|e| GitHubError::Decode(e.to_string()))?;
    decode_bytes(&bytes, hint)
}

fn decode_bytes(bytes: &[u8], hint: Option<EncodingHint<'_>>) -> Result<DecodeResult, GitHubError> {
    let declared = hint
        .map(|h| (h.encoding, 0))
        .or_else(|| Encoding::for_bom(bytes));
    let (encoding_label, text) = if let Some((encoding, skip)) = declared {
        let (text, had_errors) = encoding.decode_without_bom_handling(&bytes[skip..]);
        if had_errors {
            let reason = if let Some(EncodingHint { label, .. }) = hint {
                format!("Could not decode content as '{label}'. Retry with --encoding <label>.")
            } else {
                debug!(
                    encoding = encoding.name(),
                    had_errors,
                    "BOM-identified encoding produced replacement characters during decode"
                );
                format!(
                    "Content declares a {} BOM but does not decode as it. Retry with --encoding <label>.",
                    encoding.name()
                )
            };
            return Err(GitHubError::NonUtf8(reason));
        }
        (Some(encoding), text.into_owned())
    } else {
        if bytes.contains(&0) {
            return Err(GitHubError::NonUtf8(
                "File appears to be binary (contains null bytes). \
                Use --encoding utf-16le or --encoding utf-16be if this is a UTF-16 file without a BOM."
                    .to_owned(),
            ));
        }
        let (encoding, text) = detect(bytes).map_err(|failure| {
            let retry = match failure {
                DetectionError::Untrusted(encoding) => format!(
                    "Retry with --encoding {}. ",
                    encoding.name().to_ascii_lowercase()
                ),
                DetectionError::Invalid => String::new(),
            };
            GitHubError::NonUtf8(format!(
                "File encoding could not be decoded. {retry}\
                Use --encoding to specify the encoding (e.g., --encoding shift_jis, --encoding euc-jp)."
            ))
        })?;
        ((encoding != encoding_rs::UTF_8).then_some(encoding), text)
    };
    Ok(DecodeResult {
        text,
        encoding_label: encoding_label.map(|encoding| encoding.name().to_ascii_lowercase()),
    })
}

#[cfg(test)]
mod tests;
