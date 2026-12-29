use super::*;
use crate::fetch::converter::html;

#[test]
fn renders_non_http_scheme_links_as_inert_text() {
    for (href, label, expected) in [
        ("javascript:alert(1)", "x", r"x (javascript:alert\(1\))"),
        (
            " JaVa&#9;Script:alert(1)",
            "x",
            r"x (JaVaScript:alert\(1\))",
        ),
        ("data:text/html,hi", "x", "x (data:text/html,hi)"),
        ("mailto:a@example.com", "x", "x (mailto:a@example.com)"),
        ("javascript:alert(1)", "", ""),
        (
            "x:<javascript:alert`1`>",
            "t",
            "t (x:%3Cjavascript:alert%601%60%3E)",
        ),
        ("HTTPS://example.com/", "x", "[x](HTTPS://example.com/)"),
        ("/docs/a:b", "x", "[x](/docs/a:b)"),
        ("#frag", "x", "[x](#frag)"),
    ] {
        assert_markdown(&format!(r#"<a href="{href}">{label}</a>"#), expected);
    }
}

#[test]
fn scheme_decisions_ignore_ascii_controls_and_space_at_every_boundary() {
    for (href, inert) in [
        ("HtTp://e/猫", false),
        ("hTtPs://e:2", false),
        ("p/q:a", false),
        ("a#b:c", false),
        ("1x:y", false),
        (":z", false),
        ("猫:x", false),
        ("x+1.2-y:猫:a", true),
        ("httpx:q", true),
        ("a:b", true),
        ("x\u{00a0}:a", false),
        ("x:\u{00a0}猫", true),
        ("relative", false),
    ] {
        for noise in (0u8..=32).chain([127]) {
            for at in href.char_indices().map(|(at, _)| at).chain([href.len()]) {
                let mut input = href.to_owned();
                input.insert(at, char::from(noise));
                assert_eq!(
                    html::non_http_scheme_href(&input).as_deref(),
                    inert.then_some(href),
                    "{input:?}"
                );
            }
        }
    }
}

#[test]
fn adjacent_destination_escapes_and_title_placement() {
    let document = parse("<img title='  A&#13;&#10;B  '>");
    let selection = document.select_single("img");
    let titled = Some(selection.nodes()[0]);
    let fragments = [
        ("", ""),
        ("雪", "雪"),
        (" ", " "),
        ("\t", "\t"),
        ("\r", ""),
        ("\n", ""),
        ("\\", "\\\\"),
        ("&", "\\&"),
        ("(", "\\("),
        (")", "\\)"),
        ("<", "%3C"),
        (">", "%3E"),
        ("%3C", "%3C"),
    ];
    for (a, x) in fragments {
        for (b, y) in fragments {
            let value = format!("{a}{b}");
            let expected = if value.contains(' ') {
                format!("<{x}{y}>")
            } else {
                format!("{x}{y}")
            };
            assert_eq!(html::link_target(&value, None), expected);
            assert_eq!(
                html::link_target(&value, titled),
                format!("{expected} \"A B\"")
            );
        }
    }
}
