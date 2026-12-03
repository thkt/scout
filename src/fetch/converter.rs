use std::borrow::Cow;

mod html;
use serde::Serialize;

use super::extractor::{ExtractedArticle, Extraction};
use crate::envelope::DegradedReason;
use crate::markdown::shift_headings;
use crate::yaml::{neutralize_yaml_markers_outside_fences, write_yaml_str, write_yaml_str_whole};

#[derive(Debug, Serialize)]
pub(crate) struct FetchResult {
    url: String,
    markdown: String,
    #[serde(skip_serializing)]
    html_extraction: Option<Extraction>,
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

    pub(crate) fn with_heading_offset(&self, offset: usize) -> Cow<'_, str> {
        if self.html_extraction.is_none() {
            Cow::Borrowed(self.markdown())
        } else {
            Cow::Owned(shift_headings(self.markdown(), offset))
        }
    }

    #[cfg(test)]
    pub(crate) fn used_raw_fallback(&self) -> bool {
        self.degradations()
            .any(|record| record.reason == DegradedReason::ReadabilityFallback)
    }

    #[cfg(test)]
    pub(crate) fn decode_uncertain(&self) -> bool {
        self.decode_uncertain
    }

    pub(crate) fn degradations(&self) -> impl Iterator<Item = &'static PageDegradation> {
        PAGE_DEGRADATIONS.iter().filter(|d| (d.applies_to)(self))
    }

    pub(crate) fn push_markdown_notes(&self, out: &mut String) {
        for degradation in self.degradations() {
            out.push_str(degradation.markdown);
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(url: String, markdown: String, used_raw_fallback: bool) -> Self {
        Self {
            url,
            markdown,
            html_extraction: Some(if used_raw_fallback {
                Extraction::RawFallback
            } else {
                Extraction::Readability
            }),
            decode_uncertain: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_decode_uncertain(mut self, decode_uncertain: bool) -> Self {
        self.decode_uncertain = decode_uncertain;
        self
    }
}

pub(crate) struct PageDegradation {
    pub(crate) reason: DegradedReason,
    pub(crate) applies_to: fn(&FetchResult) -> bool,
    markdown: &'static str,
    pub(crate) fetch_note: &'static str,
    pub(crate) research_url_prefix: &'static str,
    pub(crate) research_url_suffix: &'static str,
}

pub(crate) const PAGE_DEGRADATIONS: [PageDegradation; 2] = [
    PageDegradation {
        reason: DegradedReason::ReadabilityFallback,
        applies_to: |page| page.html_extraction == Some(Extraction::RawFallback),
        markdown: "> Note: Readability extraction failed. Showing raw page conversion.\n\n",
        fetch_note: "Readability extraction failed; raw page conversion was used instead.",
        research_url_prefix: "Readability extraction failed for: ",
        research_url_suffix: "",
    },
    PageDegradation {
        reason: DegradedReason::DecodeUncertain,
        applies_to: |page| page.decode_uncertain,
        markdown: "> Note: Character encoding could not be determined; the body is a best-effort decode and may be garbled.\n\n",
        fetch_note: "Character encoding could not be determined; the body is a best-effort decode and may be garbled. Do not trust it as a faithful primary source.",
        research_url_prefix: "Character encoding could not be determined for: ",
        research_url_suffix: ". The body is a best-effort decode and may be garbled.",
    },
];

pub(super) fn to_fetch_result(
    article: &ExtractedArticle,
    endpoint: Option<&str>,
    url: String,
    decode_uncertain: bool,
) -> FetchResult {
    let document = html::parse(&article.content_html);
    let raw_title = match article.extraction {
        Extraction::RawRequested | Extraction::RawFallback => html::document_title(&document),
        Extraction::Readability => None,
    };
    let mut fields = String::new();

    for (key, value) in [
        ("title", article.title.as_ref().or(raw_title.as_ref())),
        ("author", article.byline.as_ref()),
        ("date", article.published_time.as_ref()),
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
        markdown: format_body(&fields, &html::markdown(&document)),
        html_extraction: Some(article.extraction),
        decode_uncertain,
    }
}

pub(crate) fn plain_text_result(text: &str, url: String, decode_uncertain: bool) -> FetchResult {
    FetchResult {
        url,
        markdown: format_body("", text),
        html_extraction: None,
        decode_uncertain,
    }
}

fn format_body(fields: &str, markdown: &str) -> String {
    let markdown = if markdown.contains('\r') {
        Cow::Owned(markdown.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(markdown)
    };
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
