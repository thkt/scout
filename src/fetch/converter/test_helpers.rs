use crate::fetch::extractor::{ExtractedArticle, Extraction};

/// Hand-authored HTML fixture bypasses Readability.
pub(super) fn article(html: &str) -> ExtractedArticle {
    ExtractedArticle {
        title: None,
        byline: None,
        published_time: None,
        content_html: html.into(),
        extraction: Extraction::Readability,
        agent_search_endpoint: None,
    }
}
