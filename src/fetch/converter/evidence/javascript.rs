use dom_query::Document;

pub(super) fn required(doc: &Document, body: &str) -> bool {
    let message = body.trim().trim_end_matches(['.', '…', '。']).trim_end();
    if !super::super::blank(body)
        && !message.eq_ignore_ascii_case("loading")
        && !message.eq_ignore_ascii_case("loading, please wait")
        && !message.eq_ignore_ascii_case("enable javascript")
        && !message.eq_ignore_ascii_case("please enable javascript")
        && !matches!(message, "読み込み中" | "読み込み中です")
    {
        return false;
    }
    doc.root().descendants_it().any(|node| {
        if !node.is_element() {
            return false;
        }
        let candidate = if node.has_name("script") {
            let kind = node.attr("type").unwrap_or_default();
            matches!(
                kind.trim_ascii().to_ascii_lowercase().as_str(),
                "" | "module"
                    | "application/ecmascript"
                    | "application/javascript"
                    | "application/x-ecmascript"
                    | "application/x-javascript"
                    | "text/ecmascript"
                    | "text/javascript"
                    | "text/jscript"
                    | "text/livescript"
                    | "text/x-ecmascript"
                    | "text/x-javascript"
                    | "text/javascript1.0"
                    | "text/javascript1.1"
                    | "text/javascript1.2"
                    | "text/javascript1.3"
                    | "text/javascript1.4"
                    | "text/javascript1.5"
            )
        } else {
            matches!(
                node.attr("id").as_deref(),
                Some("root" | "app" | "__next" | "__nuxt")
            )
        };
        candidate && !node.ancestors_it(None).any(|n| n.has_name("template"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shows_warning(html: &str) -> bool {
        required(&Document::from(html), "Loading")
    }

    #[test]
    fn inert_markup_does_not_require_javascript() {
        for source in [
            r#"<script type="application/ld+json">{"@type":"WebPage"}</script>"#,
            r#"<script type="application/json">{"html":"<div id='app'>"}</script>"#,
            r#"<script type="text/plain">sample</script>"#,
            r#"<script type="importmap">{}</script>"#,
            r#"<!-- <script src="old.js"></script><div id="root"></div> -->"#,
            r#"<textarea><script src="example.js"></script></textarea>"#,
            r#"<template><script src="example.js"></script></template>"#,
        ] {
            let html = format!("{source}<article>Loading</article>");
            assert!(!shows_warning(&html), "{source}");
        }
    }

    #[test]
    fn data_blocks_do_not_mask_an_executable_script() {
        for kind in ["module", "", "TEXT/JAVASCRIPT", "application/ecmascript"] {
            let html = format!(
                r#"<script type="application/json">{{}}</script><script type="{kind}" src="app.js"></script>"#
            );
            assert!(shows_warning(&html), "{kind}");
        }
    }

    #[test]
    fn app_roots_depend_on_the_element_id_not_quotes_or_comments() {
        for id in ["root", "app", "__next", "__nuxt"] {
            for quote in ["\"", "'", ""] {
                let html = format!("<div id={quote}{id}{quote}>Loading</div>");
                assert!(shows_warning(&html), "{html}");
                assert!(shows_warning(&format!(r#"{html}<!-- id="other" -->"#)));
                assert!(!shows_warning(&format!("<!-- {html} -->")));
            }
        }
        assert!(!shows_warning(r#"<div data-id="app">Loading</div>"#));
    }
}
