use dom_query::Document;
use dom_smoothie::{Config, Readability};
use tracing::warn;
use url::Url;

use super::RedactedLogUrl;

pub(super) struct ExtractedArticle {
    pub(super) title: Option<String>,
    pub(super) byline: Option<String>,
    pub(super) published_time: Option<String>,
    pub(super) content_html: String,
    pub(super) extraction: Extraction,
    pub(super) agent_search_endpoint: Option<String>,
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

const MAX_AGENT_ENDPOINT_BYTES: usize = 2_048;

pub(super) fn agent_search_endpoint(html: &str, page_url: &Url) -> Option<String> {
    find_ascii_ci(html.as_bytes(), b"agent:endpoint")?;
    let document = Document::from(html);
    let metas = document.select("meta");
    let first_content = |name: &str| {
        metas
            .nodes()
            .iter()
            .find(|meta| {
                meta.attr("name")
                    .is_some_and(|value| value.eq_ignore_ascii_case(name))
            })
            .and_then(|meta| meta.attr("content"))
    };

    let method = first_content("agent:method")?;
    if !method.trim().eq_ignore_ascii_case("GET") {
        return None;
    }
    let content = first_content("agent:endpoint")?;
    let endpoint = content.trim();
    if endpoint.len() > MAX_AGENT_ENDPOINT_BYTES || !endpoint.contains("{query}") {
        return None;
    }
    if !authority_reads_alike_in_every_parser(endpoint) {
        return None;
    }
    let parsed = Url::parse(endpoint).ok()?;
    let same_origin =
        matches!(parsed.scheme(), "http" | "https") && parsed.origin() == page_url.origin();
    same_origin.then(|| endpoint.to_owned())
}

fn authority_reads_alike_in_every_parser(endpoint: &str) -> bool {
    if endpoint.contains('\\') {
        return false;
    }
    let Some((_, rest)) = endpoint.split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    !authority.is_empty() && !authority.contains(['@', '%', '\t', '\n', '\r'])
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
            return raw_fallback(html);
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
                agent_search_endpoint: None,
            }
        }
        Err(e) => {
            warn!(url = %RedactedLogUrl(url), error = %e, "readability parse failed, using raw fallback");
            raw_fallback(html)
        }
    }
}

pub(super) fn extract_raw(html: &str) -> ExtractedArticle {
    make_raw(html, Extraction::RawRequested)
}

fn raw_fallback(html: &str) -> ExtractedArticle {
    make_raw(html, Extraction::RawFallback)
}

fn make_raw(html: &str, extraction: Extraction) -> ExtractedArticle {
    ExtractedArticle {
        title: extract_title_from_html(html),
        byline: None,
        published_time: None,
        content_html: html.to_owned(),
        extraction,
        agent_search_endpoint: None,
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

/// Byte offset of the first case-insensitive (ASCII) match of `needle` in `haystack`,
/// or `None`. Offsets index into the original bytes, so slicing the source `&str` at
/// the returned position stays on a char boundary (`needle` is ASCII).
fn find_ascii_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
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

    /// [T-FX001]
    #[test]
    fn extracts_article_content() {
        let result = extract_article(BLOG_HTML, "https://example.com");

        assert_eq!(result.extraction, Extraction::Readability);
        assert_eq!(result.title.as_deref(), Some("Test Blog Post"));
        assert_eq!(result.byline.as_deref(), Some("By John Doe"));
        assert!(
            result.content_html.contains("ownership system"),
            "article text must be extracted, got: {}",
            result.content_html
        );
        assert!(
            !result.content_html.contains("Navigation links here"),
            "nav text must be dropped, got: {}",
            result.content_html
        );
        assert!(
            !result.content_html.contains("Site footer"),
            "footer text must be dropped, got: {}",
            result.content_html
        );
    }

    /// [T-FX002]
    #[test]
    fn raw_mode_returns_full_html() {
        let result = extract_raw(BLOG_HTML);

        assert_eq!(result.extraction, Extraction::RawRequested);
        assert!(result.content_html.contains("<nav>"));
        assert!(result.content_html.contains("<footer>"));
    }

    /// [T-FX003]
    #[test]
    fn uses_parsed_result_for_minimal_html() {
        let minimal = "<html><body><p>hi</p></body></html>";
        let result = extract_article(minimal, "https://example.com");

        assert_eq!(result.extraction, Extraction::Readability);
        assert!(result.content_html.contains("hi"));
    }

    /// [T-FX004]
    #[test]
    fn extracts_title_from_html_tag() {
        let html = "<html><head><title>My Page</title></head><body></body></html>";
        assert_eq!(extract_title_from_html(html), Some("My Page".to_owned()));
    }

    /// [T-FX005]
    #[test]
    fn title_extraction_returns_none_for_empty() {
        let html = "<html><head><title></title></head><body></body></html>";
        assert_eq!(extract_title_from_html(html), None);
    }

    /// [T-FX006]
    #[test]
    fn title_extraction_returns_none_when_missing() {
        let html = "<html><head></head><body></body></html>";
        assert_eq!(extract_title_from_html(html), None);
    }

    /// [T-FX007]
    #[test]
    fn title_extraction_handles_attributes() {
        let html = r#"<html><head><title lang="en">Attributed Title</title></head></html>"#;
        assert_eq!(
            extract_title_from_html(html),
            Some("Attributed Title".to_owned())
        );
    }

    /// [T-FX008]
    #[test]
    fn extracts_title_from_minimal_html() {
        let html = "<html><head><title>Minimal Page</title></head><body><p>hi</p></body></html>";
        let result = extract_article(html, "https://example.com");

        assert_eq!(result.extraction, Extraction::Readability);
        assert_eq!(result.title, Some("Minimal Page".to_owned()));
    }

    /// [T-FX009]
    #[test]
    fn title_extraction_handles_multibyte() {
        let html = "<html><head><title>日本語タイトル</title></head><body></body></html>";
        assert_eq!(
            extract_title_from_html(html),
            Some("日本語タイトル".to_owned())
        );
    }

    /// [T-FX010]
    #[test]
    fn title_extraction_safe_with_unicode_case_expansion() {
        // The byte-window scan matches the uppercase <TITLE> tag without lowercasing,
        // and returns byte offsets, so slicing the source &str past multibyte content
        // (İ, U+0130, 2 bytes) stays on a char boundary and does not panic.
        let html = "<html><head><TITLE>My Title</TITLE></head><body>İİİ</body></html>";
        assert_eq!(extract_title_from_html(html), Some("My Title".to_owned()));
    }

    /// [T-FX013] the raw-fallback title decodes character references
    ///
    /// dom_smoothie decodes the title it returns, and the converter decodes the
    /// body on the way to Markdown — so without this the frontmatter is the one
    /// place a page reads differently depending on whether Readability succeeded.
    #[test]
    fn raw_title_decodes_character_references() {
        let cases = [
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

    /// [T-FX014] an `&` that starts no reference stays literal, while a legacy
    /// reference without `;` decodes as it does on the Readability path
    #[test]
    fn raw_title_leaves_bare_ampersand_alone() {
        for input in ["R&D", "AT&T rules", "&"] {
            let html = format!("<html><head><title>{input}</title></head></html>");
            assert_eq!(
                extract_title_from_html(&html).as_deref(),
                Some(input),
                "input: {input}"
            );
        }
        assert_eq!(
            extract_title_from_html("<html><head><title>&amp</title></head></html>").as_deref(),
            Some("&")
        );
    }

    /// [T-FX015] `&nbsp;` decodes and then trims away on its own
    #[test]
    fn raw_title_of_only_nbsp_is_none() {
        let html = "<html><head><title>&nbsp;</title></head></html>";
        assert_eq!(extract_title_from_html(html), None);
    }

    /// [T-FX016] Readability drops chrome and keeps the article body (ADR-0014).
    /// A library upgrade returning the whole page must fail this contract.
    #[test]
    fn readability_removes_nav_and_footer() {
        let result = extract_article(BLOG_HTML, "https://example.com");

        assert_eq!(
            result.extraction,
            Extraction::Readability,
            "this fixture must extract cleanly"
        );
        assert!(
            result.content_html.contains("ownership system"),
            "article body must survive: {}",
            result.content_html
        );
        for chrome in ["<nav>", "Navigation links", "Site footer"] {
            assert!(
                !result.content_html.contains(chrome),
                "{chrome} should have been dropped: {}",
                result.content_html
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

    const PAGE_URL: &str = "https://developers.example.com/docs/page";
    const TEMPLATE: &str = "https://developers.example.com/.well-known/search?q={query}";

    fn page_with_head(head: &str) -> String {
        format!("<html><head><title>Docs</title>{head}</head><body><p>body</p></body></html>")
    }

    fn agent_meta(endpoint: &str, method: &str) -> String {
        format!(
            "<meta name=\"agent:endpoint\" content=\"{endpoint}\">\
            <meta name=\"agent:method\" content=\"{method}\">"
        )
    }

    fn endpoint_for(head: &str) -> Option<String> {
        let page_url = Url::parse(PAGE_URL).unwrap();
        agent_search_endpoint(&page_with_head(head), &page_url)
    }

    /// [T-FX019] A same-origin GET template comes back as written, `{query}` unencoded
    #[test]
    fn same_origin_get_template_is_returned_verbatim() {
        assert_eq!(
            endpoint_for(&agent_meta(TEMPLATE, "GET")).as_deref(),
            Some(TEMPLATE)
        );
    }

    /// [T-FX020] Names and the method match without ASCII case, and the
    /// content is trimmed
    #[test]
    fn names_and_method_match_case_insensitively_and_content_is_trimmed() {
        let head = format!(
            "<META NAME=\"Agent:Endpoint\" CONTENT=\"  {TEMPLATE}\n\">\
            <meta name=\"AGENT:METHOD\" content=\" get \">"
        );
        assert_eq!(endpoint_for(&head).as_deref(), Some(TEMPLATE));
    }

    /// [T-FX021] A page without both meta tags yields no endpoint
    #[test]
    fn missing_endpoint_or_method_yields_none() {
        assert_eq!(endpoint_for(""), None);
        assert_eq!(
            endpoint_for(&format!(
                "<meta name=\"agent:endpoint\" content=\"{TEMPLATE}\">"
            )),
            None
        );
        assert_eq!(
            endpoint_for("<meta name=\"agent:method\" content=\"GET\">"),
            None
        );
        assert_eq!(
            endpoint_for(
                "<meta name=\"agent:endpoint\"><meta name=\"agent:method\" content=\"GET\">"
            ),
            None,
            "an endpoint meta without content must not count"
        );
    }

    /// [T-FX022] A method other than GET yields no endpoint
    #[test]
    fn non_get_method_yields_none() {
        for method in ["POST", "GETX", ""] {
            assert_eq!(
                endpoint_for(&agent_meta(TEMPLATE, method)),
                None,
                "method: {method:?}"
            );
        }
    }

    /// [T-FX023] A relative endpoint yields no endpoint
    #[test]
    fn relative_endpoint_yields_none() {
        for endpoint in [
            "/.well-known/search?q={query}",
            "//developers.example.com/s?q={query}",
        ] {
            assert_eq!(
                endpoint_for(&agent_meta(endpoint, "GET")),
                None,
                "endpoint: {endpoint}"
            );
        }
    }

    /// [T-FX024] A scheme other than http or https yields no endpoint
    #[test]
    fn non_http_scheme_yields_none() {
        for endpoint in [
            "ftp://developers.example.com/search?q={query}",
            "javascript:alert('{query}')",
            "data:text/html,{query}",
        ] {
            assert_eq!(
                endpoint_for(&agent_meta(endpoint, "GET")),
                None,
                "endpoint: {endpoint}"
            );
        }
    }

    /// [T-FX025] Host, scheme or port differing from the final URL yields no
    /// endpoint, nor does a template whose authority another URL parser could
    /// read differently (a backslash anywhere, no `//`, an empty authority, or
    /// `@`, `%`, tab, LF or CR in the authority), while the explicit default
    /// port is the same origin
    #[test]
    fn endpoint_must_share_the_final_url_origin() {
        for endpoint in [
            "https://evil.example.net/search?q={query}",
            "https://search.developers.example.com/search?q={query}",
            "http://developers.example.com/search?q={query}",
            "https://developers.example.com:8443/search?q={query}",
            "https://developers.example.com\\@evil.example.net/search?q={query}",
            "https://developers.example.com/search\\?q={query}",
            "https://evil.example.net@developers.example.com/search?q={query}",
            "https://developers.exa\tmple.com/search?q={query}",
            "https://developers.exa\nmple.com/search?q={query}",
            "https:developers.example.com/search?q={query}",
            "https:///developers.example.com/search?q={query}",
            "https://developers%2Eexample.com/search?q={query}",
        ] {
            assert_eq!(
                endpoint_for(&agent_meta(endpoint, "GET")),
                None,
                "endpoint: {endpoint}"
            );
        }
        let default_port = "https://developers.example.com:443/search?q={query}";
        assert_eq!(
            endpoint_for(&agent_meta(default_port, "GET")).as_deref(),
            Some(default_port)
        );
    }

    /// [T-FX026] A template without `{query}` yields no endpoint
    #[test]
    fn template_without_query_placeholder_yields_none() {
        assert_eq!(
            endpoint_for(&agent_meta(
                "https://developers.example.com/search?q=",
                "GET"
            )),
            None
        );
    }

    /// [T-FX027] A 2,048-byte template is returned and a 2,049-byte one is not
    #[test]
    fn template_length_cap_is_2048_bytes() {
        let prefix = "https://developers.example.com/search?q={query}&pad=";
        let at_cap = format!("{prefix}{}", "a".repeat(2_048 - prefix.len()));
        let over_cap = format!("{at_cap}a");
        assert_eq!(at_cap.len(), 2_048);

        assert_eq!(
            endpoint_for(&agent_meta(&at_cap, "GET")).as_deref(),
            Some(at_cap.as_str())
        );
        assert_eq!(endpoint_for(&agent_meta(&over_cap, "GET")), None);
    }

    /// [T-FX028] Only the first meta per name counts; a later valid one does
    /// not replace an invalid first one
    #[test]
    fn first_meta_in_document_order_decides() {
        let later_valid_endpoint = format!(
            "{}{}",
            agent_meta("https://evil.example.net/search?q={query}", "GET"),
            agent_meta(TEMPLATE, "GET")
        );
        assert_eq!(endpoint_for(&later_valid_endpoint), None);

        let later_valid_method = format!(
            "<meta name=\"agent:method\" content=\"POST\">{}",
            agent_meta(TEMPLATE, "GET")
        );
        assert_eq!(endpoint_for(&later_valid_method), None);
    }

    /// [T-FX029] Character references in the content are decoded
    #[test]
    fn content_character_references_are_decoded() {
        let head = agent_meta(
            "https://developers.example.com/search?q={query}&amp;lang=en",
            "GET",
        );
        assert_eq!(
            endpoint_for(&head).as_deref(),
            Some("https://developers.example.com/search?q={query}&lang=en")
        );
    }
}
