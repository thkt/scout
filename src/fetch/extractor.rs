use dom_query::Document;
use dom_smoothie::{Config, Readability};
use tracing::warn;

use super::{RedactedLogUrl, find_ascii_ci};

pub(super) struct ExtractedArticle {
    pub(super) title: Option<String>,
    pub(super) byline: Option<String>,
    pub(super) published_time: Option<String>,
    pub(super) content_html: String,
    pub(super) extraction: Extraction,
}

/// How `content_html` was produced from the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Extraction {
    /// Readability isolated the article body.
    Readability,
    /// The caller asked for the whole page with `--raw`.
    RawRequested,
    /// Readability failed, so the whole page stands in for the article body.
    RawFallback,
}

pub(super) fn extract_article(html: &str, url: &str) -> ExtractedArticle {
    // The converter reads `language-*` for the fence info string and the
    // `math` classes for `$` delimiters. `classes_to_preserve` matches whole
    // class names only, so it cannot name the open-ended `language-*` set.
    let config = Config {
        keep_classes: true,
        ..Config::default()
    };
    let mut readability = match Readability::new(html, Some(url), Some(config)) {
        Ok(r) => r,
        Err(e) => {
            warn!(url = %RedactedLogUrl(url), error = %e, "readability init failed, using raw fallback");
            return make_raw(html, Extraction::RawFallback);
        }
    };

    match readability.parse() {
        Ok(article) => {
            let title = (!article.title.is_empty()).then(|| article.title.to_string());

            ExtractedArticle {
                title,
                byline: article.byline.map(|b| b.to_string()),
                published_time: article.published_time.map(|t| t.to_string()),
                content_html: article.content.to_string(),
                extraction: Extraction::Readability,
            }
        }
        Err(e) => {
            warn!(url = %RedactedLogUrl(url), error = %e, "readability parse failed, using raw fallback");
            make_raw(html, Extraction::RawFallback)
        }
    }
}

pub(super) fn extract_raw(html: &str) -> ExtractedArticle {
    make_raw(html, Extraction::RawRequested)
}

fn make_raw(html: &str, extraction: Extraction) -> ExtractedArticle {
    ExtractedArticle {
        title: extract_title_from_html(html),
        byline: None,
        published_time: None,
        content_html: html.to_owned(),
        extraction,
    }
}

/// Scans the bytes case-insensitively in place rather than parsing or lowercasing
/// the whole document, which would copy up to the full (multi-MB) input.
fn extract_title_from_html(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let tag_start = find_ascii_ci(bytes, b"<title")?;
    // `>` is ASCII, so a byte search is exact even inside multi-byte UTF-8 content.
    let content_start = tag_start + bytes[tag_start..].iter().position(|&b| b == b'>')? + 1;
    let content_end = content_start + find_ascii_ci(&bytes[content_start..], b"</title>")?;
    // dom_smoothie returns a title the HTML parser already decoded. Parsing only
    // the title text decodes references the same way, so the frontmatter reads
    // alike whether or not Readability succeeded. The trim follows decoding
    // because `&nbsp;` becomes U+00A0, which `str::trim` treats as whitespace.
    let raw = &html[content_start..content_end];
    let decoded = Document::from(format!("<title>{raw}</title>"))
        .select("title")
        .text();
    let title = decoded.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// [T-FX001] [T-FX016] Readability keeps article text and metadata and drops the surrounding chrome.
    #[test]
    fn extracts_article_content() {
        let result = extract_article(BLOG_HTML, "https://example.com");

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

    /// [T-FX002]
    #[test]
    fn raw_mode_returns_full_html() {
        let result = extract_raw(BLOG_HTML);

        assert_eq!(result.extraction, Extraction::RawRequested);
        assert_eq!(result.title.as_deref(), Some("Test Blog Post"));
        assert_eq!(result.content_html, BLOG_HTML);
    }

    /// [T-FX003]
    #[test]
    fn uses_parsed_result_for_minimal_html() {
        let minimal = "<html><body><p>hi</p></body></html>";
        let result = extract_article(minimal, "https://example.com");

        assert_eq!(result.extraction, Extraction::Readability);
        assert!(result.content_html.contains("hi"));
    }

    /// [T-FX008]
    #[test]
    fn extracts_title_from_minimal_html() {
        let html = "<html><head><title>Minimal Page</title></head><body><p>hi</p></body></html>";
        let result = extract_article(html, "https://example.com");

        assert_eq!(result.extraction, Extraction::Readability);
        assert_eq!(result.title, Some("Minimal Page".to_owned()));
    }

    /// [T-FX004] [T-FX005] [T-FX006] [T-FX007] [T-FX009] [T-FX010] [T-FX015]
    #[test]
    fn raw_title_handles_missing_empty_attributed_and_multibyte_elements() {
        for (html, expected) in [
            (
                "<html><head><title>My Page</title></head><body></body></html>",
                Some("My Page"),
            ),
            (
                "<html><head><title></title></head><body></body></html>",
                None,
            ),
            ("<html><head></head><body></body></html>", None),
            (
                r#"<html><head><title lang="en">Attributed Title</title></head></html>"#,
                Some("Attributed Title"),
            ),
            (
                "<html><head><title>日本語タイトル</title></head><body></body></html>",
                Some("日本語タイトル"),
            ),
            (
                "<html><head><TITLE>My Title</TITLE></head><body>İİİ</body></html>",
                Some("My Title"),
            ),
            ("<html><head><title>&nbsp;</title></head></html>", None),
        ] {
            assert_eq!(extract_title_from_html(html).as_deref(), expected, "{html}");
        }
    }

    /// [T-FX013] [T-FX014] Raw title references follow the HTML parser, including bare ampersands.
    ///
    /// dom_smoothie decodes the title it returns, and the converter decodes the
    /// body on the way to Markdown — so without this the frontmatter is the one
    /// place a page reads differently depending on whether Readability succeeded.
    #[test]
    fn raw_title_decodes_character_references() {
        let cases = [
            ("R&D", "R&D"),
            ("AT&T rules", "AT&T rules"),
            ("&", "&"),
            ("&amp", "&"),
            ("A &amp; B", "A & B"),
            ("&lt;script&gt;", "<script>"),
            ("it&#39;s", "it's"),
            ("&quot;quoted&quot;", "\"quoted\""),
            ("&#x3042;", "\u{3042}"),
            ("A &unknownref; B", "A &unknownref; B"),
            ("Tom &amp; Jerry &lt;3", "Tom & Jerry <3"),
            ("&copy; 2026", "\u{a9} 2026"),
            ("Wait&hellip;", "Wait\u{2026}"),
        ];
        for (input, expected) in cases {
            let html = format!("<html><head><title>{input}</title></head></html>");
            assert_eq!(
                extract_title_from_html(&html).as_deref(),
                Some(expected),
                "input: {input}"
            );
        }
    }

    /// [T-FX011] readability fallback emits a WARN event whose `url`
    /// field has credentials redacted, so the raw userinfo never reaches the log.
    #[tracing_test::traced_test]
    #[test]
    fn fallback_logs_warn_with_redacted_url() {
        // Empty HTML drives readability into the fallback path.
        let result = extract_article("", "https://user:s3cret@example.com/page");

        assert_eq!(result.extraction, Extraction::RawFallback);
        assert!(
            logs_contain("using raw fallback"),
            "expected the fallback WARN event"
        );
        assert!(logs_contain("WARN"), "event level should be WARN");
        assert!(
            logs_contain("example.com"),
            "url field should retain the host for diagnosis"
        );
        assert!(
            !logs_contain("s3cret"),
            "url credentials must be redacted before logging"
        );
    }

    /// [T-FX017]
    ///
    /// dom_smoothie returns `GrabFailed` when it finds no article to grab, and
    /// a document holding only a `<script>` is such a case. From here the
    /// default path carries what `--raw` carries.
    #[test]
    fn parse_failure_on_non_empty_html_falls_back_with_the_content_intact() {
        let html = "<script>SCRIPTMARKER</script>";

        let result = extract_article(html, "https://example.com");

        assert_eq!(
            result.extraction,
            Extraction::RawFallback,
            "a document with nothing to grab must take the fallback"
        );
        assert_eq!(
            result.content_html, html,
            "the fallback must carry the input through unchanged"
        );
    }

    /// [T-FX018]
    ///
    /// The other of the two fallback entries in `extract_article`:
    /// `Readability::new` rejects a relative `document_url` with
    /// `BadDocumentURL`. Production passes the final absolute URL, so only a
    /// test reaches this one.
    #[test]
    fn relative_document_url_falls_back_at_init() {
        let html = "<article><p>body</p></article>";

        let result = extract_article(html, "/relative");

        assert_eq!(
            result.extraction,
            Extraction::RawFallback,
            "a relative document URL must take the fallback"
        );
        assert_eq!(result.content_html, html);
    }
}
