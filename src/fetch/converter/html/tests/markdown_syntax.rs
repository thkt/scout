use super::*;
use crate::fetch::converter::html;

#[test]
fn raw_math_requires_one_class_and_exactly_one_text_child() {
    for (extra, children, expected) in [
        ("", " ", "$ $"),
        ("", "a_b", "$a_b$"),
        (" title=x", "a_b", r"a\_b"),
        ("", "a<!-- split -->_b", r"a\_b"),
        ("", "<em>x</em>", "*x*"),
    ] {
        let html = format!("<span class='math math-inline'{extra}>{children}</span>");
        assert_markdown(&html, expected);
    }
}

#[test]
fn inline_code_uses_the_first_missing_width_only_away_from_a_backtick_edge() {
    for a in 0..=4 {
        for b in 0..=4 {
            for c in 0..=4 {
                let widths = [a, b, c];
                let core = widths.map(|w| "`".repeat(w)).join("x");
                for (left, right) in [("x", "x"), (" ", " "), ("", ""), ("猫", "")] {
                    let content = format!("{left}{core}{right}");
                    let edge = content.starts_with('`') || content.ends_with('`');
                    for ordinary in [true, false] {
                        let width = if ordinary && !edge {
                            (1..).find(|w| !widths.contains(w)).unwrap()
                        } else {
                            widths.into_iter().max().unwrap() + 1
                        };
                        let delimiter = "`".repeat(width);
                        let pad = if edge || (ordinary && left == " " && right == " ") {
                            " "
                        } else {
                            ""
                        };
                        assert_eq!(
                            html::inline_code(&content, ordinary),
                            format!("{delimiter}{pad}{content}{pad}{delimiter}")
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn block_parts_frame_only_nonempty_output_and_keep_separators_between_parts() {
    for a in ["", "x", "\n", "> ", "猫"] {
        for b in ["", " ", "犬", "x\ny", "\r\n"] {
            for c in ["", "```\n\n```", "> ", "x"] {
                for separator in ["", "\n", "\n\n"] {
                    let parts = [a, b, c];
                    let joined = parts
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(separator);
                    let expected = if joined.is_empty() {
                        String::new()
                    } else {
                        format!("\n\n{joined}\n\n")
                    };
                    assert_eq!(html::block_parts(parts.into_iter(), separator), expected);
                }
            }
        }
    }
}

#[test]
fn markdown_escapes_use_collapsed_ascii_whitespace() {
    for ws in [" ", "\t", "\n", "\r", "\x0c", "\r\n", "\t \n"] {
        for (input, expected) in [
            (" ~~", r" \~~"),
            (" + item", r" \+ item"),
            ("### title", r"\### title"),
            (" 123. 猫", r" 123\. 猫"),
            (" a. x", " a. x"),
            ("< tag [x] &amp;", r"< tag \[x\] \&amp;"),
            ("<tag> # x ", r"\<tag> # x "),
        ] {
            let raw = input.replace(' ', ws);
            assert_eq!(html::escape_text(&raw), expected, "{raw:?}");
        }
    }
    for other in ['\x0b', '\u{00a0}', '\u{3000}'] {
        for marker in ["-", "+", "##", "123."] {
            let text = format!("{marker}{other}猫");
            assert_eq!(html::escape_text(&text), text);
        }
    }
}

#[test]
fn math_spans_inside_code_keep_only_their_text() {
    let span = "<span class='math math-inline'>a_b</span>";
    for (open, close, expected) in [
        ("<code>", "</code>", "`a_b`"),
        ("<pre><ul><li>", "</li></ul></pre>", "```\na_b\n```"),
        (
            "<pre><table><tr><td>",
            "</td></tr></table></pre>",
            "```\na_b\n```",
        ),
        (
            "<table><tr><td><pre><code>",
            "</code></pre></td></tr></table>",
            "|  |\n| --- |\n| `a_b` |",
        ),
    ] {
        assert_markdown(&format!("{open}{span}{close}"), expected);
    }
}
