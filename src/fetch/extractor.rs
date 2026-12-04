use dom_smoothie::{Config, Readability};
use tracing::warn;

use super::RedactedLogUrl;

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
    RawRequested,
    RawFallback,
}

pub(super) fn extract_article(html: &str, url: &str, raw: bool) -> ExtractedArticle {
    let extraction = if raw {
        Extraction::RawRequested
    } else {
        let config = Config {
            keep_classes: true,
            ..Config::default()
        };
        match Readability::new(html, Some(url), Some(config)).and_then(|mut reader| reader.parse())
        {
            Ok(article) => {
                return ExtractedArticle {
                    title: (!article.title.is_empty()).then_some(article.title),
                    byline: article.byline,
                    published_time: article.published_time,
                    content_html: article.content.to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::log_event;

    const BLOG_HTML: &str = r#"
<!DOCTYPE html>
<html>
<head><title>Test Blog Post</title></head>
<body>
<nav>Navigation links here</nav>
<article>
    <h1>Understanding Rust Ownership</h1>
    <p class="author">By John Doe</p>
    <p>Rust's ownership system is one of its most unique features.
    It enables memory safety without garbage collection.
    The ownership rules are checked at compile time.</p>
    <p>Each value in Rust has a variable that's called its owner.
    There can only be one owner at a time.
    When the owner goes out of scope, the value will be dropped.</p>
    <p>This is a fundamental concept that every Rust programmer must understand.
    It affects how you write functions, handle data structures, and manage memory.</p>
    <p>Let's explore the three rules of ownership in detail and see how they
    work together to make Rust programs safe and efficient.</p>
    <p>The borrow checker enforces these rules at compile time, ensuring that
    references are always valid and that data races are impossible.</p>
</article>
<footer>Site footer</footer>
</body>
</html>"#;

    #[test]
    fn extracts_article_content() {
        let result = extract_article(BLOG_HTML, "https://example.com", false);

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
        for (html, url, raw) in [
            (BLOG_HTML, "https://example.com", true),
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
