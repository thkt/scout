use dom_query::Document;
use url::Url;

use super::find_ascii_ci;

const MAX_AGENT_ENDPOINT_BYTES: usize = 2_048;

const ENDPOINT_NAME: &[u8] = b"agent:endpoint";

fn may_contain_endpoint_name(markup: &str) -> bool {
    let bytes = markup.as_bytes();
    // why-not: only numeric references can encode the initial a or g, so skip other prefixes.
    bytes.iter().enumerate().any(|(i, b)| match b {
        b'a' | b'A' if matches!(bytes.get(i + 1), Some(b'g' | b'G' | b'&')) => {
            starts_with_endpoint_name(&bytes[i..])
        }
        b'&' if bytes.get(i + 1) == Some(&b'#') => starts_with_endpoint_name(&bytes[i..]),
        _ => false,
    })
}

fn starts_with_endpoint_name(mut markup: &[u8]) -> bool {
    ENDPOINT_NAME.iter().all(|&expected| {
        decode_character_as_html_tokenizer(markup).is_some_and(|(code, rest)| {
            markup = rest;
            u8::try_from(code).is_ok_and(|byte| byte.eq_ignore_ascii_case(&expected))
        })
    })
}

fn decode_character_as_html_tokenizer(markup: &[u8]) -> Option<(u32, &[u8])> {
    if let Some(rest) = markup.strip_prefix(b"&colon;") {
        return Some((u32::from(b':'), rest));
    }
    let Some(reference) = markup.strip_prefix(b"&#") else {
        return markup
            .split_first()
            .map(|(&byte, rest)| (u32::from(byte), rest));
    };
    let (radix, mut rest) = match reference {
        [b'x' | b'X', digits @ ..] => (16, digits),
        digits => (10, digits),
    };
    let mut code = None;
    while let Some((&byte, after)) = rest.split_first()
        && let Some(digit) = char::from(byte).to_digit(radix)
    {
        code = Some(
            code.unwrap_or(0_u32)
                .saturating_mul(radix)
                .saturating_add(digit),
        );
        rest = after;
    }
    Some((code?, rest.strip_prefix(b";").unwrap_or(rest)))
}

pub(super) fn may_announce(html: &str) -> bool {
    find_ascii_ci(html.as_bytes(), b"<meta").is_some_and(|i| may_contain_endpoint_name(&html[i..]))
}

pub(super) fn endpoint(document: &Document, page_url: &Url) -> Option<String> {
    let method = document
        .select("meta[name='agent:method' i]")
        .attr("content")?;
    if !method.trim().eq_ignore_ascii_case("GET") {
        return None;
    }
    let content = document
        .select("meta[name='agent:endpoint' i]")
        .attr("content")?;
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
        endpoint(&Document::from(head), &page)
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
            let is_incomplete_name_prefix = first == 0;
            if is_incomplete_name_prefix {
                continue;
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
    fn endpoint_prefilter_agrees_with_the_parser_on_encoded_names() {
        let encoders: [fn(char) -> String; 7] = [
            |c| c.to_string(),
            |c| c.to_ascii_uppercase().to_string(),
            |c| format!("&#{};", u32::from(c)),
            |c| format!("&#{}", u32::from(c)),
            |c| format!("&#x{:x};", u32::from(c)),
            |c| format!("&#X{:06X};", u32::from(c)),
            |c| format!("&#x{:x}", u32::from(c)),
        ];
        let name = "agent:endpoint";
        let mut spellings = vec![
            "agent&colon;endpoint".to_owned(),
            "agent&colonendpoint".to_owned(),
            "agent&#;endpoint".to_owned(),
            "agent&#x;endpoint".to_owned(),
            "agent&#4294967354;endpoint".to_owned(),
            "agent&#59;endpoint".to_owned(),
            "agent&amp;#58;endpoint".to_owned(),
        ];
        for whole in encoders {
            spellings.push(name.chars().map(whole).collect());
            for (at, _) in name.char_indices() {
                let encoded = name
                    .char_indices()
                    .map(|(i, c)| if i == at { whole(c) } else { c.to_string() });
                spellings.push(encoded.collect());
            }
        }
        for spelling in spellings {
            let html = format!("<p>&#8217;</p><meta name=\"{spelling}\">");
            let parsed = Document::from(html.as_str())
                .select("meta[name='agent:endpoint' i]")
                .exists();
            assert_eq!(may_announce(&html), parsed, "{spelling}");
        }
    }

    #[test]
    fn ordinary_character_references_do_not_request_a_second_parse() {
        for body in ["&#8217;", "&#x3a;", "user agent&#58; endpoint", "&#97;gent"] {
            let html = format!("<meta charset=utf-8><p>{body}</p>");
            assert!(!may_announce(&html), "{body}");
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
