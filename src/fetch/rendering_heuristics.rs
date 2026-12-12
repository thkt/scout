use super::extractor::{ExtractedArticle, Extraction};
use super::{PageOptions, find_ascii_ci};
use tracing::{info, warn};

const BODY_TEXT_THRESHOLD: usize = 100;

const SPA_ROOT_IDS: &[&str] = &[
    r#"id="root""#,
    r#"id="app""#,
    r#"id="__next""#,
    r#"id="__nuxt""#,
];

pub(super) fn is_js_dependent(html: &str) -> bool {
    has_thin_body(html)
        && (find_ascii_ci(html.as_bytes(), b"<script").is_some()
            || SPA_ROOT_IDS.iter().any(|id| html.contains(id)))
}

fn has_thin_body(html: &str) -> bool {
    let body = if let Some(start) = find_ascii_ci(html.as_bytes(), b"<body") {
        let tag = &html[start..];
        let body = tag.split_once('>').map_or(tag, |(_, body)| body);
        &body[..find_ascii_ci(body.as_bytes(), b"</body>").unwrap_or(body.len())]
    } else {
        html
    };

    let mut count = 0;
    let mut pending_space = false;
    for ch in visible_text(body, true) {
        if ch.is_whitespace() {
            pending_space = count != 0;
        } else {
            count += 1 + usize::from(pending_space);
            if count >= BODY_TEXT_THRESHOLD {
                return false;
            }
            pending_space = false;
        }
    }
    true
}

fn visible_text(html: &str, skip_script_style: bool) -> impl Iterator<Item = char> {
    let mut tag_start = None;
    let mut hidden = false;
    html.char_indices().filter_map(move |(offset, ch)| {
        match ch {
            '<' => tag_start = Some(offset + 1),
            '>' if let Some(start) = tag_start.take() => {
                if skip_script_style {
                    let tag: &str = &html[start..offset];
                    let name = tag
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '/')
                        .next()
                        .unwrap_or_default();
                    let bare = name.strip_prefix('/').unwrap_or(name);
                    if bare.eq_ignore_ascii_case("script") || bare.eq_ignore_ascii_case("style") {
                        hidden = !name.starts_with('/');
                    }
                }
            }
            _ if tag_start.is_none() && !hidden => return Some(ch),
            _ => {}
        }
        None
    })
}

const EXTRACT_TEXT_THRESHOLD: usize = 50;

pub(super) enum RenderPlan {
    Ready(ExtractedArticle),
    Forced,
    Shell,
    Thin(ExtractedArticle),
}

impl RenderPlan {
    pub(super) fn choose(
        opts: PageOptions,
        js_shell: bool,
        recover: impl FnOnce() -> Option<ExtractedArticle>,
        extract: impl FnOnce() -> ExtractedArticle,
    ) -> Self {
        if opts.js {
            info!("--js flag set, requesting JS rendering");
            return Self::Forced;
        }
        if let Some(article) = recover() {
            return Self::Ready(article);
        }
        if js_shell {
            warn!("JS-dependent page detected, trying JS rendering fallback");
            return Self::Shell;
        }
        let article = extract();
        if !opts.raw && is_thin_extract(&article) {
            warn!(
                js_rendering_enabled = cfg!(feature = "js-rendering"),
                "extraction yielded too little content for the downloaded page"
            );
            Self::Thin(article)
        } else {
            Self::Ready(article)
        }
    }
}

fn is_thin_extract(article: &ExtractedArticle) -> bool {
    article.extraction == Extraction::RawFallback
        || visible_text(&article.content_html, false)
            .filter(|ch| !ch.is_whitespace())
            .nth(EXTRACT_TEXT_THRESHOLD - 1)
            .is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_boundaries_and_script_suppression_are_independent() {
        for (html, extract, body) in [
            (">雪 <unfinished", ">雪 ", ">雪 "),
            ("x<bad<ScRiPt q>y</STYLE>z", "xyz", "xz"),
            ("<script/>a<style-x>b<//style>c</style>d", "abcd", "ad"),
            ("<style x>\t</foo>\n</style> ", "\t\n ", " "),
            ("<scrİpt>猫</scrİpt>", "猫", "猫"),
        ] {
            for (skip_scripts, expected) in [(false, extract), (true, body)] {
                let mut text = visible_text(html, skip_scripts);
                assert_eq!(text.by_ref().collect::<String>(), expected);
                assert_eq!(text.next(), None);
            }
        }
    }

    #[test]
    fn all_spa_frameworks_detected() {
        for id in ["root", "app", "__next", "__nuxt"] {
            let html = format!(r#"<html><body><div id="{id}"></div></body></html>"#);
            assert!(is_js_dependent(&html), "{html}");
        }
    }

    #[test]
    fn thin_pages_with_script_evidence_request_rendering() {
        let shell = r#"<html><HEAD><SCRIPT src="bundle.js"></SCRIPT></HEAD>
        <BODY><div class="app"></div></BODY></html>"#;
        let article = r#"<html><body><article>
        <h1>Title</h1><p>Long paragraph with enough content to exceed
        the threshold of one hundred characters easily.</p>
        </article></body></html>"#;
        let rich = "x".repeat(200);
        let rich_shell = format!(
            r#"<html><head><script src="app.js"></script></head>
            <body><div id="root"><p>{rich}</p></div></body></html>"#
        );
        for (html, needs_js) in [
            (shell, true),
            (article, false),
            (&shell.to_ascii_lowercase(), true),
            (&rich_shell, false),
            ("<html><body><p>short</p></body></html>", false),
            (
                r#"<div id="root"></div><script src="app.js"></script>"#,
                true,
            ),
        ] {
            assert_eq!(is_js_dependent(html), needs_js, "{html}");
        }
    }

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
            (
                &format!("<body>{near}x \t<style>ignored</style></body>"),
                true,
            ),
            (
                &format!("<body>{near} \t<style>ignored</style>x</body>"),
                false,
            ),
        ] {
            assert_eq!(has_thin_body(html), thin, "{html}");
        }
    }

    #[test]
    fn thin_extract_depends_on_the_source_and_visible_characters() {
        use Extraction::{RawFallback, Readability};

        let rich = format!("<p>{}</p>", "x".repeat(100));
        let at_threshold = format!("<p>{}</p>", "x".repeat(50));
        let below_threshold = format!("<p>{}</p>", "x".repeat(49));
        let padded = format!("<p>{}</p>", " x ".repeat(30));
        let cjk = format!("{}<tag>\u{2003}", "猫".repeat(49));
        let markup = r#"<div class="very-long-class-name"><span>ab</span></div>"#;
        for (content, extraction, thin) in [
            ("<p>short</p>", RawFallback, true),
            (&rich, RawFallback, true),
            ("<p>hi</p>", Readability, true),
            (&rich, Readability, false),
            (&at_threshold, Readability, false),
            (&below_threshold, Readability, true),
            (&format!("{cjk}>"), Readability, false),
            (&format!("{cjk}<unfinished"), Readability, true),
            (markup, Readability, true),
            (&padded, Readability, true),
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
