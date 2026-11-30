//! When a downloaded page may need JavaScript rendering.

use super::extractor::{ExtractedArticle, Extraction};
use super::find_ascii_ci;

/// Count characters, not bytes, so CJK and Latin text use the same threshold.
const BODY_TEXT_THRESHOLD: usize = 100;

/// Double-quoted app-root markers provide evidence for thin, script-free shells
/// (T-F023). Attribute values remain case-sensitive. Single/unquoted forms are
/// not detected here; a `<script` tag provides an independent heuristic.
const SPA_ROOT_IDS: &[&str] = &[
    r#"id="root""#,
    r#"id="app""#,
    r#"id="__next""#,
    r#"id="__nuxt""#,
];

/// A thin body with a `<script` tag or an app-root marker needs JS rendering.
/// The tag is matched case-insensitively over raw bytes because HTML tag names
/// are case-insensitive, unlike the attribute values in [`SPA_ROOT_IDS`].
pub(super) fn is_js_dependent(html: &str) -> bool {
    if !has_thin_body(html) {
        return false;
    }
    find_ascii_ci(html.as_bytes(), b"<script").is_some()
        || SPA_ROOT_IDS.iter().any(|p| html.contains(p))
}

fn has_thin_body(html: &str) -> bool {
    let body = if let Some(start) = find_ascii_ci(html.as_bytes(), b"<body") {
        let tag = &html[start..];
        let body = tag.split_once('>').map_or(tag, |(_, body)| body);
        &body[..find_ascii_ci(body.as_bytes(), b"</body>").unwrap_or(body.len())]
    } else {
        html
    };

    let mut visible_chars = 0usize;
    let mut tag_start = None;
    let mut skip_text = false;
    let mut in_whitespace = true;

    for (offset, ch) in body.char_indices() {
        match ch {
            '<' => tag_start = Some(offset + 1),
            '>' if let Some(start) = tag_start.take() => {
                let tag: &str = &body[start..offset];
                let name = tag
                    .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '/')
                    .next()
                    .unwrap_or_default();
                if name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style") {
                    skip_text = true;
                } else if name.eq_ignore_ascii_case("/script")
                    || name.eq_ignore_ascii_case("/style")
                {
                    skip_text = false;
                }
            }
            _ if tag_start.is_some() || skip_text => {}
            _ if ch.is_whitespace() => {
                if !in_whitespace {
                    visible_chars += 1;
                    in_whitespace = true;
                }
            }
            _ => {
                visible_chars += 1;
                in_whitespace = false;
                if visible_chars >= BODY_TEXT_THRESHOLD {
                    return false;
                }
            }
        }
    }
    true
}

/// Visible-text threshold for trying JS fallback on a thin extract.
const EXTRACT_TEXT_THRESHOLD: usize = 50;

/// Raw fallback is always thin because shell text (nav, footer) inflates
/// the count but the article body is missing.
pub(super) fn is_thin_extract(article: &ExtractedArticle) -> bool {
    article.extraction == Extraction::RawFallback
        || visible_text_len(&article.content_html, EXTRACT_TEXT_THRESHOLD) < EXTRACT_TEXT_THRESHOLD
}

fn visible_text_len(html: &str, limit: usize) -> usize {
    let mut count = 0usize;
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag || ch.is_whitespace() => {}
            _ => {
                count += 1;
                if count >= limit {
                    return count;
                }
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [T-F020] [T-F023] Any of the supported app roots can trigger rendering without a script.
    #[test]
    fn all_spa_frameworks_detected() {
        for id in [
            r#"id="root""#,
            r#"id="app""#,
            r#"id="__next""#,
            r#"id="__nuxt""#,
        ] {
            let html = format!("<html><body><div {id}></div></body></html>");
            assert!(is_js_dependent(&html), "{html}");
        }
    }

    /// [T-F021] [T-F022] [T-F024] [T-F025] [T-F026] [T-F075] Both a thin body and a script or root are required.
    #[test]
    fn thin_pages_with_script_evidence_request_rendering() {
        let rich = "x".repeat(200);
        for (html, needs_js) in [
            (
                r#"<html><HEAD><SCRIPT src="bundle.js"></SCRIPT></HEAD>
        <BODY><div class="app"></div></BODY></html>"#,
                true,
            ),
            (
                r#"<html><body><article>
        <h1>Title</h1><p>Long paragraph with enough content to exceed
        the threshold of one hundred characters easily.</p>
        </article></body></html>"#,
                false,
            ),
            (
                r#"<html><head><script src="bundle.js"></script></head>
        <body><div class="app"></div></body></html>"#,
                true,
            ),
            (
                &format!(
                    r#"<html><head><script src="app.js"></script></head>
            <body><div id="root"><p>{rich}</p></div></body></html>"#
                ),
                false,
            ),
            ("<html><body><p>short</p></body></html>", false),
            (
                r#"<div id="root"></div><script src="app.js"></script>"#,
                true,
            ),
        ] {
            assert_eq!(is_js_dependent(html), needs_js, "{html}");
        }
    }

    /// [T-F030] [T-F031] [T-F078] The threshold counts Unicode characters.
    #[test]
    fn visible_text_needs_the_same_number_of_latin_and_cjk_characters() {
        for letter in ["x", "a", "あ"] {
            for (count, thin) in [(99, true), (100, false)] {
                let text = letter.repeat(count);
                assert_eq!(
                    has_thin_body(&format!("<html><body><p>{text}</p></body></html>")),
                    thin,
                    "{letter:?} × {count}"
                );
            }
        }
    }

    /// [T-F027] [T-F028] [T-F029] [T-F032] Only visible body text can reach the threshold.
    #[test]
    fn visible_body_text_skips_markup_and_collapses_whitespace() {
        let long = "x".repeat(200);
        let near = "x".repeat(98);
        for (html, thin) in [
            (
                "<html><body><style>.big{font-size:9999px;color:red;margin:0 auto;padding:10px 20px 30px 40px}</style><p>hi</p></body></html>",
                true,
            ),
            (
                "<html><body><SCRIPT>var x = 'lots of javascript code that should be ignored by the parser';</SCRIPT><p>hi</p></body></html>",
                true,
            ),
            ("<html><body>   \n\t  \n   </body></html>", true),
            (&format!("<html><BODY><p>{long}</p></BODY></html>"), false),
            (
                &format!(
                    "<head>{long}</head><BODY><style>{long}</style><SCRIPT>{long}</SCRIPT>hi</BODY>"
                ),
                true,
            ),
            (
                &format!("<body><script>{long}</script>{long}</body>"),
                false,
            ),
            (&format!("<body>  {near}\t \na</body>"), false),
            (&format!("<body>  {near}\t \n</body>"), true),
        ] {
            assert_eq!(has_thin_body(html), thin, "{html}");
        }
    }

    /// [T-F033] [T-F034] A fallback cannot establish that an article was found, even on a long page.
    /// [T-F035] [T-F036] [T-F037] [T-F038] [T-F039] [T-F040] Extracted content counts only visible non-whitespace characters.
    #[test]
    fn thin_extract_depends_on_the_source_and_visible_characters() {
        let rich = format!("<p>{}</p>", "x".repeat(100));
        let at_threshold = format!("<p>{}</p>", "x".repeat(50));
        let below_threshold = format!("<p>{}</p>", "x".repeat(49));
        let padded = format!("<p>{}</p>", " x ".repeat(30));
        for (content, extraction, thin) in [
            ("<p>short</p>", Extraction::RawFallback, true),
            (&rich, Extraction::RawFallback, true),
            ("<p>hi</p>", Extraction::Readability, true),
            (&rich, Extraction::Readability, false),
            (&at_threshold, Extraction::Readability, false),
            (&below_threshold, Extraction::Readability, true),
            (
                r#"<div class="very-long-class-name"><span>ab</span></div>"#,
                Extraction::Readability,
                true,
            ),
            (&padded, Extraction::Readability, true),
        ] {
            let article = ExtractedArticle {
                title: None,
                byline: None,
                published_time: None,
                content_html: content.into(),
                extraction,
            };
            assert_eq!(
                is_thin_extract(&article),
                thin,
                "{extraction:?} {content:?}"
            );
        }
    }
}
