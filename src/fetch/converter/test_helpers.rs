use super::{FetchResult, to_fetch_result};
use crate::fetch::extractor::{ArticleBody, ExtractedArticle, Extraction};

pub(super) fn article(html: &str) -> ExtractedArticle {
    ExtractedArticle {
        title: None,
        byline: None,
        published_time: None,
        body: ArticleBody::select(super::html::parse(html)),
        extraction: Extraction::Document,
    }
}

pub(super) fn convert(article: &ExtractedArticle) -> FetchResult {
    to_fetch_result(article, None, "https://example.com".into(), false, true)
}

impl FetchResult {
    #[track_caller]
    pub(super) fn body(&self) -> &str {
        self.markdown()
            .strip_prefix("---\n---\n\n")
            .expect("expected empty frontmatter")
    }
}

#[track_caller]
pub(super) fn assert_bodies(cases: &[(&str, &str)]) {
    for &(html, body) in cases {
        assert_body(html, body);
    }
}

#[track_caller]
pub(super) fn assert_body(html: &str, body: &str) {
    assert_eq!(convert(&article(html)).body(), body, "{html:?}");
}
