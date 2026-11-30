use std::borrow::Cow;

mod html;
use serde::Serialize;

use super::extractor::{ExtractedArticle, Extraction};
use crate::markdown::shift_headings;
use crate::yaml::{neutralize_yaml_markers_outside_fences, write_yaml_str, write_yaml_str_whole};

/// Private fields restrict production construction to media-specific output
/// boundaries. for_test can supply a body directly for formatter fixtures.
#[derive(Debug, Serialize)]
pub(crate) struct FetchResult {
    url: String,
    markdown: String,
    /// Non-HTML source literals must bypass Markdown heading interpretation.
    #[serde(skip_serializing)]
    is_plain_text: bool,
    /// Internal flag: surfaced as a `notes` entry in scout's JSON output, not as data.
    #[serde(skip_serializing)]
    used_raw_fallback: bool,
    /// Internal flag: the body could not be decoded cleanly, so the
    /// markdown is a best-effort lossy rendering. Surfaced as `DECODE_UNCERTAIN`
    /// in `degraded_reasons`, not as data.
    #[serde(skip_serializing)]
    decode_uncertain: bool,
}

impl FetchResult {
    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    /// Shift converted HTML headings while preserving non-HTML source syntax and whitespace.
    pub(crate) fn with_heading_offset(&self, offset: usize) -> Cow<'_, str> {
        if self.is_plain_text {
            Cow::Borrowed(self.markdown())
        } else {
            Cow::Owned(shift_headings(self.markdown(), offset))
        }
    }

    pub(crate) fn used_raw_fallback(&self) -> bool {
        self.used_raw_fallback
    }

    pub(crate) fn decode_uncertain(&self) -> bool {
        self.decode_uncertain
    }

    /// Both Markdown callers report raw fallback before decoding uncertainty.
    pub(crate) fn push_markdown_notes(&self, out: &mut String) {
        if self.used_raw_fallback {
            out.push_str(RAW_FALLBACK_NOTE);
        }
        if self.decode_uncertain {
            out.push_str(DECODE_UNCERTAIN_NOTE);
        }
    }

    /// Test-only constructor. Production uses the media-specific constructors.
    #[cfg(test)]
    pub(crate) fn for_test(url: String, markdown: String, used_raw_fallback: bool) -> Self {
        Self {
            url,
            markdown,
            is_plain_text: false,
            used_raw_fallback,
            decode_uncertain: false,
        }
    }

    /// Test builder keeps decode uncertainty separate from the raw-fallback flag.
    #[cfg(test)]
    pub(crate) fn with_decode_uncertain(mut self, decode_uncertain: bool) -> Self {
        self.decode_uncertain = decode_uncertain;
        self
    }
}

const RAW_FALLBACK_NOTE: &str =
    "> Note: Readability extraction failed. Showing raw page conversion.\n\n";

const DECODE_UNCERTAIN_NOTE: &str = "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.\n\n";

pub(super) fn to_fetch_result(
    article: &ExtractedArticle,
    endpoint: Option<&str>,
    url: String,
    decode_uncertain: bool,
) -> FetchResult {
    let mut fields = String::new();

    for (key, value) in [
        ("title", &article.title),
        ("author", &article.byline),
        ("date", &article.published_time),
    ] {
        if let Some(value) = value {
            write_yaml_str(&mut fields, key, value);
        }
    }
    if let Some(endpoint) = endpoint {
        fields.push_str("agent:\n");
        write_yaml_str_whole(&mut fields, "  endpoint", endpoint);
        write_yaml_str_whole(&mut fields, "  method", "GET");
    }

    FetchResult {
        url,
        markdown: format_body(&fields, &html::convert(&article.content_html)),
        is_plain_text: false,
        used_raw_fallback: article.extraction == Extraction::RawFallback,
        decode_uncertain,
    }
}

/// Preserve decoded non-HTML text without interpreting tags, entities or Markdown
/// syntax. It has no HTML metadata or Readability failure, but shares the same
/// YAML boundary defense and the caller's output cap as converted HTML.
pub(crate) fn plain_text_result(text: &str, url: String, decode_uncertain: bool) -> FetchResult {
    FetchResult {
        url,
        markdown: format_body("", text),
        is_plain_text: true,
        used_raw_fallback: false,
        decode_uncertain,
    }
}

fn format_body(fields: &str, markdown: &str) -> String {
    // YAML reads a lone CR as a line break, while the marker scan splits on LF
    // only, so every line ending becomes LF first.
    let markdown = if markdown.contains('\r') {
        Cow::Owned(markdown.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(markdown)
    };
    // Neutralize untrusted YAML boundaries; only closed fences preserve literal markers.
    let body = neutralize_yaml_markers_outside_fences(&markdown);

    format!("---\n{fields}---\n\n{body}")
}

#[cfg(test)]
mod fetch_result_tests;
#[cfg(test)]
mod link_tests;
#[cfg(test)]
mod pre_tests;
#[cfg(test)]
mod suppression_tests;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod whitespace_tests;
