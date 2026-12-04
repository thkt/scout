use dom_query::Document;
use url::Url;

use super::find_ascii_ci;

const MAX_AGENT_ENDPOINT_BYTES: usize = 2_048;

fn may_contain_endpoint_name(markup: &str) -> bool {
    // Only numeric references and &colon; can encode part of "agent:endpoint".
    markup.contains("&#")
        || markup.contains("&colon;")
        || find_ascii_ci(markup.as_bytes(), b"agent:endpoint").is_some()
}

pub(super) fn endpoint(html: &str, page_url: &Url) -> Option<String> {
    let first_meta = find_ascii_ci(html.as_bytes(), b"<meta")?;
    if !may_contain_endpoint_name(&html[first_meta..]) {
        return None;
    }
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

#[cfg(test)]
mod tests {
    use html5ever::data::NAMED_ENTITIES;

    use super::*;

    const TEMPLATE: &str = "https://developers.example.com/.well-known/search?q={query}";

    fn meta(template: &str, method: &str) -> String {
        format!(
            r#"<meta name="agent:endpoint" content="{template}"><meta name="agent:method" content="{method}">"#
        )
    }

    fn announced(head: &str) -> Option<String> {
        let page = Url::parse("https://developers.example.com/docs/page").unwrap();
        endpoint(&format!("<html><head>{head}</head></html>"), &page)
    }

    #[test]
    fn endpoint_uses_the_first_element_even_when_content_is_missing() {
        let valid = meta(TEMPLATE, "GET");
        for name in ["AgEnT:MeThOd", "agent&#58;endpoint"] {
            for (wrapper, expected) in [
                ("<meta name='NAME'>", None),
                ("<template><meta name='NAME'></template>", Some(TEMPLATE)),
                ("<svg><meta name='NAME'></meta></svg>", None),
            ] {
                let head = format!("{}{valid}", wrapper.replace("NAME", name));
                assert_eq!(announced(&head).as_deref(), expected, "{head}");
            }
        }
    }

    #[test]
    fn endpoint_prefilter_covers_the_html_tokenizers_character_references() {
        assert!(!may_contain_endpoint_name(
            "<meta charset=utf-8><p>Tom &amp; Jerry</p>"
        ));
        assert!(may_contain_endpoint_name("agent&#x3a;endpoint"));
        for (name, &(first, second)) in NAMED_ENTITIES.entries() {
            if first == 0 {
                continue; // The tokenizer also records incomplete name prefixes.
            }
            let decoded: String = [first, second]
                .into_iter()
                .filter(|&point| point != 0)
                .map(|point| char::from_u32(point).unwrap().to_ascii_lowercase())
                .collect();
            if "agent:endpoint".contains(&decoded) {
                let encoded = "agent:endpoint".replacen(&decoded, &format!("&{name}"), 1);
                assert!(may_contain_endpoint_name(&encoded), "{encoded}");
            }
        }
    }

    #[test]
    fn accepted_templates_preserve_the_announced_text() {
        let default_port = "https://developers.example.com:443/search?q={query}";
        let decoded = "https://developers.example.com/search?q={query}&lang=en";
        for (head, expected) in [
            (meta(TEMPLATE, "GET"), TEMPLATE),
            (
                format!(
                    r#"<meta name="&#97;GeNt&colon;eNdPoInT" content="{TEMPLATE}"><meta name="agent&#58;method" content="GET">"#
                ),
                TEMPLATE,
            ),
            (
                format!(
                    "<META NAME=\"Agent:Endpoint\" CONTENT=\"  {TEMPLATE}\n\"><meta name=\"AGENT:METHOD\" content=\" get \">"
                ),
                TEMPLATE,
            ),
            (meta(default_port, "GET"), default_port),
            (meta(&decoded.replace('&', "&amp;"), "GET"), decoded),
        ] {
            assert_eq!(announced(&head).as_deref(), Some(expected), "{head}");
        }
    }

    #[test]
    fn both_first_meta_tags_must_announce_a_get_search() {
        let valid = meta(TEMPLATE, "GET");
        for head in [
            "",
            &format!(r#"<meta name="agent:endpoint" content="{TEMPLATE}">"#),
            r#"<meta name="agent:method" content="GET">"#,
            r#"<meta name="agent:endpoint"><meta name="agent:method" content="GET">"#,
            &meta(TEMPLATE, "POST"),
            &meta(TEMPLATE, "GETX"),
            &meta(TEMPLATE, ""),
            &format!(
                "{}{valid}",
                meta("https://example.net/search?q={query}", "GET")
            ),
            &format!(r#"<meta name="agent:method" content="POST">{valid}"#),
        ] {
            assert_eq!(announced(head), None, "{head}");
        }
    }

    #[test]
    fn only_unambiguous_same_origin_query_templates_are_accepted() {
        for template in [
            "/.well-known/search?q={query}",
            "//developers.example.com/s?q={query}",
            "ftp://developers.example.com/search?q={query}",
            "javascript:alert('{query}')",
            "data:text/html,{query}",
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
            "https://developers.example.com/search?q=",
        ] {
            assert_eq!(announced(&meta(template, "GET")), None, "{template:?}");
        }
    }

    #[test]
    fn template_size_is_measured_in_bytes() {
        for suffix in ["x", "é"] {
            let at_cap = format!(
                "{TEMPLATE}{}{suffix}",
                "a".repeat(2_048 - TEMPLATE.len() - suffix.len())
            );
            let over_cap = format!("{at_cap}a");
            assert_eq!(
                announced(&meta(&at_cap, "GET")).as_deref(),
                Some(at_cap.as_str())
            );
            assert_eq!(announced(&meta(&over_cap, "GET")), None);
        }
    }
}
