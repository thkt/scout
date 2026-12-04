use super::{FetchResult, to_fetch_result};
use crate::fetch::extractor::{ExtractedArticle, Extraction};

pub(super) fn article(html: &str) -> ExtractedArticle {
    ExtractedArticle {
        title: None,
        byline: None,
        published_time: None,
        content_html: html.into(),
        extraction: Extraction::Readability,
    }
}

pub(super) fn convert(article: &ExtractedArticle) -> FetchResult {
    to_fetch_result(article, None, "https://example.com".into(), false)
}

#[track_caller]
pub(super) fn assert_bodies(cases: &[(&str, &str)]) {
    for &(html, body) in cases {
        assert_body(html, body);
    }
}

#[track_caller]
pub(super) fn assert_body(html: &str, body: &str) {
    assert_eq!(
        convert(&article(html)).markdown(),
        format!("---\n---\n\n{body}"),
        "{html:?}"
    );
}
