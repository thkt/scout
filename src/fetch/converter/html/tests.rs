mod links;
mod markdown_syntax;

use super::{document_title, markdown, parse};

fn convert(html: &str) -> String {
    markdown(parse(html).root())
}

#[track_caller]
fn assert_markdown(html: &str, expected: &str) {
    assert_eq!(convert(html), expected, "{html:?}");
}

#[test]
fn definition_terms_label_their_descriptions() {
    assert_markdown(
        "<dl><dt><code>sync</code> [path]</dt> <dd><p>Copy files.</p><p>On error, stop.</p></dd><dt>reset</dt><dd>Clear state.</dd></dl>",
        "###### `sync` \\[path\\]\n\nCopy files.\n\nOn error, stop.\n\n###### reset\n\nClear state.",
    );
}

#[test]
fn nested_raw_text_emits_each_visible_leaf_once() {
    fn old(node: dom_query::NodeRef<'_>, returned_bytes: &mut usize) -> String {
        let text = if node
            .qual_name_ref()
            .is_some_and(|name| super::suppressed(&name))
        {
            String::new()
        } else if node.is_text() {
            node.text().to_string()
        } else if node.has_name("br") {
            "\n".into()
        } else {
            node.children_it(false)
                .map(|child| old(child, returned_bytes))
                .collect()
        };
        *returned_bytes += text.len();
        text
    }

    let body = "猫".repeat(2048);
    for depth in [0, 1, 32, 128] {
        let source = format!(
            "<pre>{}{body}<br><svg><desc>skip</desc></svg>{}</pre>",
            "<span>".repeat(depth),
            "</span>".repeat(depth)
        );
        let document = parse(&source);
        let selection = document.select_single("pre");
        let node = selection.nodes()[0];
        let mut returned_bytes = 0;
        let expected = old(node, &mut returned_bytes);
        assert_eq!(expected, format!("{body}\n"));
        assert_eq!(super::raw_text(node), expected);
        assert_eq!(returned_bytes, expected.len() * (depth + 2));
    }
}

#[test]
fn raw_preformatted_text_has_distinct_dom_text_rules() {
    let document = parse(
        "<table><tr><td><pre>A  猫<br>B<script>hidden</script><!--comment-->末</pre></td></tr></table>",
    );
    let pre = document.select_single("pre");
    let node = pre.nodes()[0];
    assert_eq!(super::raw_text(node), "A  猫\nB末");
    assert_eq!(&*node.text(), "A  猫Bhidden末");
    assert_ne!(&*node.formatted_text(), "A  猫\nB末");
}

#[test]
fn preformatted_whitespace_is_independent_of_element_boundaries() {
    for (body, expected) in [
        ("文\n\n\n  末", "文\n\n\n  末"),
        ("文\n\n\n<!--empty-->  末", "文\n\n\n  末"),
        ("文\n\n\n<span>  末</span>", "文\n\n\n  末"),
        ("文\n\n\n<span>\n  末</span>", "文\n\n\n\n  末"),
        ("文\n\n\n<span>\n\n\n  末</span>", "文\n\n\n\n\n\n  末"),
        ("文 <span>  末</span>", "文   末"),
    ] {
        assert_eq!(
            convert(&format!("<pre>{body}</pre>")),
            format!("```\n{expected}\n```")
        );
    }
}

#[test]
fn renders_nested_lists_and_ordered_start() {
    let markdown =
        convert("<ol start=3><li>first<ul><li>nested</li></ul></li><li>second</li></ol>");
    assert!(markdown.starts_with("3.  first"), "{markdown}");
    assert!(markdown.contains("\n    *   nested"), "{markdown}");
    assert!(markdown.contains("\n4.  second"), "{markdown}");
}

#[test]
fn list_numbers_count_only_items_and_saturate() {
    for start in [0, 9, 99, usize::MAX - 1, usize::MAX] {
        let html = format!(
            "<ol start='{start}'>ignored<li>a<br>b</li><!--ignored--><li>c</li><li>d</li></ol>"
        );
        let mut number = start;
        let mut lines = Vec::new();
        for item in ["a", "c", "d"] {
            let marker = format!("{number}.  ");
            lines.push(format!("{marker}{item}"));
            if item == "a" {
                lines.push(format!("{}b", " ".repeat(marker.len())));
            }
            number = number.saturating_add(1);
        }
        assert_eq!(convert(&html), lines.join("\n"));
    }
}

#[test]
fn html_fragments_render_exact_markdown() {
    for (html, expected) in [
        (
            r#"<p>Hello <strong>bold <em>and italic</em></strong>. <a href="https://example.com/a(b)" title="omit">Link</a> <img src="https://example.com/image.png" alt="an [image]"></p>"#,
            r"Hello **bold *and italic***. [Link](https://example.com/a\(b\)) ![an \[image\]](https://example.com/image.png)",
        ),
        (
            "<img src='a' alt=' \t文\u{a0}\u{3000}字\n\x0c'>",
            "![ 文\u{a0}\u{3000}字 ](a)",
        ),
        (
            "<blockquote><p>one <em>two</em></p><p>three</p></blockquote>",
            "> one *two*\n> \n> three",
        ),
        (
            r#"<p><span class="math math-inline">a_b</span> <span class="math math-display">c_d</span></p><pre><span class="math math-inline">a_b</span></pre>"#,
            "$a_b$ $$c_d$$\n\n```\na_b\n```",
        ),
        (
            "<p>visible<!-- secret --><template>secret</template></p><pre>x<template>secret</template>y</pre>",
            "visible\n\n```\nxy\n```",
        ),
        (
            "<pre>prefix<code>x</code>suffix</pre><p>after</p>",
            "prefix\n\n```\nx\n```\n\nsuffix\n\nafter",
        ),
        (
            "<pre><span># main.rs</span><code class=\"language-rust\">a\n</code><button>Copy</button></pre>",
            "\\# main.rs\n\n```rust\na\n```\n\nCopy",
        ),
        (
            "<p><span class=\"math math-inline\">x\n\n# H\n\n[c](javascript:alert(1))</span></p>",
            r"x # H \[c\](javascript:alert(1))",
        ),
        (
            r#"<p><span class="math math-inline">a&lt;b&gt;c</span></p>"#,
            r"a\<b>c",
        ),
        ("<p> # not a heading</p>", r"\# not a heading"),
        ("<p>\n  > not a quote</p>", r"\> not a quote"),
        ("<p> - not an item</p>", r"\- not an item"),
        ("<p> + not an item</p>", r"\+ not an item"),
        ("<p> 1. not an item</p>", r"1\. not an item"),
    ] {
        assert_markdown(html, expected);
    }
}

#[test]
fn representative_inline_and_block_tags_render_the_compatibility_corpus() {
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
                assert_markdown(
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
        assert_markdown(
            &format!("<{tag}>one</{tag}><{tag}>two</{tag}>"),
            "one\n\ntwo",
        );
    }
    for (before, after) in [("before", "after"), ("x", "y")] {
        for (source, code) in [
            ("hello", "hello"),
            (" hello ", "  hello  "),
            ("a <em>b</em> c", "a b c"),
            (" a ", "  a  "),
            ("a\nb", "a b"),
            ("a<br>b", "a b"),
        ] {
            assert_markdown(
                &format!("<p>{before} <code>{source}</code> {after}</p>"),
                &format!("{before} `{code}` {after}"),
            );
        }
    }
    for level in 1..=6 {
        let marker = "#".repeat(level);
        assert_markdown(
            &format!("<h{level}>one</h{level}><h{level}>two</h{level}>"),
            &format!("{marker} one\n\n{marker} two"),
        );
    }
    let cases: Vec<(String, String)> =
        serde_json::from_str(include_str!("compatibility.json")).expect("compatibility fixtures");
    for (html, expected) in cases {
        assert_markdown(&html, &expected);
    }
}

#[test]
fn raw_title_handles_missing_empty_attributed_and_multibyte_elements() {
    assert_eq!(
        document_title(&parse("<svg><title>Diagram only</title></svg>")),
        None
    );
    for (head, expected) in [
        ("<title>My Page</title>", Some("My Page")),
        ("<title></title>", None),
        ("", None),
        ("<title data-x='>'>Published</title>", Some("Published")),
        ("<title>First</title><title>Second</title>", Some("First")),
        (
            r#"<title lang="en">Attributed Title</title>"#,
            Some("Attributed Title"),
        ),
        ("<title>日本語タイトル</title>", Some("日本語タイトル")),
        ("<TITLE>My Title</TITLE>", Some("My Title")),
        ("<title>&nbsp;</title>", None),
    ] {
        assert_title_in_document(head, expected);
    }
}

fn assert_title_in_document(head: &str, expected: Option<&str>) {
    let head = format!("<head>{head}</head>");
    for html in [
        head.clone(),
        format!("<html>{head}</html>"),
        format!("<html>{head}<body></body></html>"),
        format!("<html>{head}<body>İİİ</body></html>"),
    ] {
        assert_eq!(document_title(&parse(&html)).as_deref(), expected, "{html}");
    }
}

#[test]
fn raw_title_decodes_character_references() {
    for (input, expected) in [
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
    ] {
        assert_title_in_document(&format!("<title>{input}</title>"), Some(expected));
    }
}

#[test]
fn head_noscript_keeps_its_image_out_of_the_rendered_body() {
    let html = "<head><noscript><img src=x></noscript></head><body>visible</body>";
    assert_eq!(convert(html), "visible");
    let other = dom_query::Document::from(html);
    assert_eq!(markdown(other.root()), "![](x)visible");
}

#[test]
fn endpoint_discovery_and_markdown_require_distinct_trees_for_some_raw_articles() {
    use crate::fetch::agent_search::endpoint;
    use url::Url;

    let page = Url::parse("https://example.org/page").unwrap();
    let template = "https://example.org/search?q={query}";
    let meta = format!(
        r#"<meta name="agent:method" content="GET"><meta name="agent:endpoint" content="{template}">"#
    );
    for (head, advertised, converter_metas) in [
        (format!("<noscript>{meta}</noscript>"), Some(template), 0),
        (format!("<script/>{meta}"), None, 2),
    ] {
        let html = format!("<html><head>{head}</head><body>article</body></html>");
        assert_eq!(
            endpoint(&dom_query::Document::from(html.as_str()), &page).as_deref(),
            advertised
        );
        assert_eq!(parse(&html).select("meta").length(), converter_metas);
    }
}

#[test]
#[ignore = "manual HTML conversion benchmark"]
fn benchmark_html_conversion() {
    use crate::fetch::{extractor::extract_article, to_fetch_result};
    use std::{hint::black_box, time::Instant};

    let url = "https://example.org/";
    for (name, paragraph) in [
        (
            "text",
            "<p>Rust makes it possible to write efficient and reliable software. 日本語の文章も含みます。</p>",
        ),
        (
            "inline",
            "<p>Read <span>the <strong>guide</strong></span> and <a href='/docs'>docs</a> for details.</p>",
        ),
        (
            "long",
            &format!(
                "<p>{}</p>",
                "日本語の文章です。 Rust &amp; Markdown. ".repeat(40)
            ),
        ),
    ] {
        let source = format!("<main>{}</main>", paragraph.repeat(1000));
        let article = extract_article(&source, url, false);
        for render_only in [true, false] {
            let mut times = Vec::new();
            for _ in 0..21 {
                let start = Instant::now();
                if render_only {
                    black_box(markdown(article.document().root()));
                } else {
                    let page = extract_article(&source, url, false);
                    black_box(to_fetch_result(&page, None, url.to_owned(), false, true));
                }
                times.push(start.elapsed());
            }
            times.sort();
            eprintln!("{name} render_only={render_only} {:?}", times[10]);
        }
    }
}
