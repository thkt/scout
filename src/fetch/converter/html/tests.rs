use super::convert;

/// [T-HMD001] Nested emphasis, links and images remain ordinary Markdown.
#[test]
fn renders_inline_formatting_and_link_destinations() {
    let html = r#"<p>Hello <strong>bold <em>and italic</em></strong>. <a href="https://example.com/a(b)" title="omit">Link</a> <img src="https://example.com/image.png" alt="an [image]"></p>"#;
    assert_eq!(
        convert(html),
        r"Hello **bold *and italic***. [Link](https://example.com/a\(b\)) ![an \[image\]](https://example.com/image.png)"
    );
}

/// [T-HMD002] A nested list remains inside the parent item; ordered starts survive.
#[test]
fn renders_nested_lists_and_ordered_start() {
    let markdown =
        convert("<ol start=3><li>first<ul><li>nested</li></ul></li><li>second</li></ol>");
    assert!(markdown.starts_with("3.  first"), "{markdown}");
    assert!(markdown.contains("\n    *   nested"), "{markdown}");
    assert!(markdown.contains("\n4.  second"), "{markdown}");
}

/// [T-HMD003] Quotes retain inline markup and nested paragraph boundaries.
#[test]
fn renders_blockquotes() {
    assert_eq!(
        convert("<blockquote><p>one <em>two</em></p><p>three</p></blockquote>"),
        "> one *two*\n> \n> three"
    );
}

/// [T-HMD004] Math spans preserve the prior syntax, except inside code blocks.
#[test]
fn preserves_math_spans_outside_preformatted_content() {
    assert_eq!(
        convert(
            r#"<p><span class="math math-inline">a_b</span> <span class="math math-display">c_d</span></p><pre><span class="math math-inline">a_b</span></pre>"#
        ),
        "$a_b$ $$c_d$$\n\n```\na_b\n```"
    );
}

/// [T-HMD005] Templates and comments never contribute text, including within code.
#[test]
fn suppresses_inert_content() {
    assert_eq!(
        convert(
            "<p>visible<!-- secret --><template>secret</template></p><pre>x<template>secret</template>y</pre>"
        ),
        "visible\n\n```\nxy\n```"
    );
}

/// [T-HMD006] Representative tags retain byte-for-byte output from htmd 0.5.6.
#[test]
fn matches_the_previous_converter_corpus() {
    let check = |html: &str, expected: &str| assert_eq!(convert(html), expected, "HTML: {html}");
    for (tags, marker) in [
        (&["strong", "b"][..], "**"),
        (&["em", "i"][..], "*"),
        (
            &[
                "del", "s", "strike", "u", "span", "a", "kbd", "sub", "sup", "mark", "small",
                "label",
            ][..],
            "",
        ),
    ] {
        for tag in tags {
            for (source, body) in [
                ("hello", "hello"),
                (" hello ", "hello"),
                ("a <em>b</em> c", "a *b* c"),
            ] {
                check(
                    &format!("<p>before <{tag}>{source}</{tag}> after</p>"),
                    &format!("before {marker}{body}{marker} after"),
                );
            }
        }
    }
    for tag in [
        "div",
        "section",
        "article",
        "main",
        "header",
        "footer",
        "aside",
        "address",
        "figure",
        "figcaption",
        "dl",
        "dt",
        "dd",
        "details",
        "summary",
    ] {
        check(
            &format!("<{tag}>one</{tag}><{tag}>two</{tag}>"),
            "one\n\ntwo",
        );
    }
    let cases: Vec<(String, String)> =
        serde_json::from_str(include_str!("compatibility.json")).expect("compatibility fixtures");
    for (html, expected) in cases {
        check(&html, &expected);
    }
}

/// [T-HMD007] A block marker behind leading whitespace stays literal text.
#[test]
fn escapes_block_markers_after_leading_whitespace() {
    for (html, expected) in [
        ("<p> # not a heading</p>", r"\# not a heading"),
        ("<p>\n  > not a quote</p>", r"\> not a quote"),
        ("<p> - not an item</p>", r"\- not an item"),
        ("<p> + not an item</p>", r"\+ not an item"),
        ("<p> 1. not an item</p>", r"1\. not an item"),
    ] {
        assert_eq!(convert(html), expected, "HTML: {html}");
    }
}

/// [T-HMD008] Text beside a `code` child inside `pre` becomes its own escaped
/// paragraph; the code keeps its closed fence and language.
#[test]
fn fences_pre_once_when_code_has_sibling_text() {
    assert_eq!(
        convert("<pre>prefix<code>x</code>suffix</pre><p>after</p>"),
        "prefix\n\n```\nx\n```\n\nsuffix\n\nafter"
    );
    assert_eq!(
        convert(
            "<pre><span># main.rs</span><code class=\"language-rust\">a\n</code><button>Copy</button></pre>"
        ),
        "\\# main.rs\n\n```rust\na\n```\n\nCopy"
    );
}

/// [T-HMD009] Only http/https and scheme-less hrefs become links; any other
/// scheme, including case and whitespace obfuscation, renders as inert text.
#[test]
fn renders_non_http_scheme_links_as_inert_text() {
    for (html, expected) in [
        (
            r#"<a href="javascript:alert(1)">x</a>"#,
            r"x (javascript:alert\(1\))",
        ),
        (
            r#"<a href=" JaVa&#9;Script:alert(1)">x</a>"#,
            r"x (JaVaScript:alert\(1\))",
        ),
        (
            r#"<a href="data:text/html,hi">x</a>"#,
            "x (data:text/html,hi)",
        ),
        (
            r#"<a href="mailto:a@example.com">x</a>"#,
            "x (mailto:a@example.com)",
        ),
        (r#"<a href="javascript:alert(1)"></a>"#, ""),
        (
            r#"<a href="x:<javascript:alert`1`>">t</a>"#,
            "t (x:%3Cjavascript:alert%601%60%3E)",
        ),
        (
            r#"<a href="HTTPS://example.com/">x</a>"#,
            "[x](HTTPS://example.com/)",
        ),
        (r#"<a href="/docs/a:b">x</a>"#, "[x](/docs/a:b)"),
        (r##"<a href="#frag">x</a>"##, "[x](#frag)"),
    ] {
        assert_eq!(convert(html), expected, "HTML: {html}");
    }
}

/// [T-HMD010] A math span whose text could open a block, a link or HTML is
/// rendered as ordinary escaped text.
#[test]
fn math_span_with_markdown_structure_is_escaped() {
    assert_eq!(
        convert(
            "<p><span class=\"math math-inline\">x\n\n# H\n\n[c](javascript:alert(1))</span></p>"
        ),
        r"x # H \[c\](javascript:alert(1))"
    );
    assert_eq!(
        convert(r#"<p><span class="math math-inline">a&lt;b&gt;c</span></p>"#),
        r"a\<b>c"
    );
}
