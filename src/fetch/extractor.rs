use dom_query::Document;
use dom_smoothie::{Config, Metadata, Readability, ReadabilityError};
use tracing::warn;

use super::RedactedLogUrl;

mod byline;

pub(super) struct ExtractedArticle {
    pub(super) title: Option<String>,
    pub(super) byline: Option<String>,
    pub(super) published_time: Option<String>,
    pub(super) content_html: String,
    pub(super) extraction: Extraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Extraction {
    Readability,
    JsonLd,
    GithubBlob,
    RawRequested,
    RawFallback,
}

pub(super) fn extract_article(html: &str, url: &str, raw: bool) -> ExtractedArticle {
    let extraction = if raw {
        Extraction::RawRequested
    } else {
        match parse_readability(Document::from(html), url) {
            Ok(article) => {
                let article = byline::reparse_if_byline_is_a_list_item_author(html, url, article);
                return ExtractedArticle {
                    title: (!article.metadata.title.is_empty()).then_some(article.metadata.title),
                    byline: article.metadata.byline,
                    published_time: article.metadata.published_time,
                    content_html: article.content_html,
                    extraction: Extraction::Readability,
                };
            }
            Err(e) => {
                warn!(url = %RedactedLogUrl(url), error = %e, "readability failed, using raw fallback")
            }
        }
        Extraction::RawFallback
    };
    ExtractedArticle {
        title: None,
        byline: None,
        published_time: None,
        content_html: html.to_owned(),
        extraction,
    }
}

fn readability(document: Document, url: &str) -> Result<Readability, ReadabilityError> {
    super::visibility::prune(&document);
    let config = Config {
        keep_classes: true,
        ..Config::default()
    };
    Readability::with_document(document, Some(url), Some(config))
}

struct ReadableArticle {
    metadata: Metadata,
    content_html: String,
}

fn parse_readability(document: Document, url: &str) -> Result<ReadableArticle, ReadabilityError> {
    let extracted = readability(document, url)?.extract()?;
    Ok(ReadableArticle {
        content_html: extracted.root().html().to_string(),
        metadata: extracted.metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{log_event, readable_article};

    fn blog_html() -> String {
        readable_article(
            "Test Blog Post",
            "Understanding Rust Ownership",
            "By John Doe",
            "",
        )
    }

    #[test]
    fn extracts_article_content() {
        let result = extract_article(&blog_html(), "https://example.com", false);

        assert_eq!(result.extraction, Extraction::Readability);
        assert_eq!(result.title.as_deref(), Some("Test Blog Post"));
        assert_eq!(result.byline.as_deref(), Some("By John Doe"));
        assert!(
            result.content_html.contains("ownership system"),
            "{}",
            result.content_html
        );
        for chrome in ["<nav>", "Navigation links", "Site footer"] {
            assert!(
                !result.content_html.contains(chrome),
                "{chrome} in {}",
                result.content_html
            );
        }
    }

    #[test]
    fn readability_extracts_minimal_documents_with_and_without_titles() {
        for head in ["", "<head><title>Minimal Page</title></head>"] {
            let html = format!("<html>{head}<body><p>hi</p></body></html>");
            let result = extract_article(&html, "https://example.com", false);
            assert_eq!(result.extraction, Extraction::Readability);
            assert!(result.content_html.contains("hi"));
            if !head.is_empty() {
                assert_eq!(result.title.as_deref(), Some("Minimal Page"));
            }
        }
    }

    #[tracing_test::traced_test]
    #[test]
    fn fallback_logs_warn_with_redacted_url() {
        let html_readability_cannot_parse = "";
        let result = extract_article(
            html_readability_cannot_parse,
            "https://user:s3cret@example.com/page",
            false,
        );

        assert_eq!(result.extraction, Extraction::RawFallback);
        logs_assert(log_event(["WARN", "using raw fallback", "example.com"]));
        assert!(
            !logs_contain("s3cret"),
            "url credentials must be redacted before logging"
        );
    }

    #[test]
    fn raw_requests_and_readability_failures_preserve_the_original_html() {
        let blog = blog_html();
        for (html, url, raw) in [
            (blog.as_str(), "https://example.com", true),
            (
                "<script>SCRIPTMARKER</script>",
                "https://example.com",
                false,
            ),
            ("<article><p>body</p></article>", "/relative", false),
        ] {
            let result = extract_article(html, url, raw);
            let expected = if raw {
                Extraction::RawRequested
            } else {
                Extraction::RawFallback
            };
            assert_eq!(result.extraction, expected, "{url}");
            assert_eq!(result.content_html, html);
            assert_eq!(
                (result.title, result.byline, result.published_time),
                (None, None, None)
            );
        }
    }
}
