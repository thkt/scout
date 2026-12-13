use super::test_helpers::{article, assert_bodies, assert_body, convert};

#[test]
fn code_lines_preserve_empty_rows_comments_and_indented_tokens() {
    assert_body(
        "<pre>\n<div>a</div>\n<div>  b</div>\n</pre>",
        "```\na\n  b\n```",
    );
    let source = r#"<pre><div><span class="token comment"># Options</span></div><div></div><div>cache:</div><div><span>  path:</span> data</div></pre>"#;
    assert_body(source, "```\n# Options\n\ncache:\n  path: data\n```");
    assert_body(
        "<pre><div>first</div><div><span>\n</span></div><div>last</div></pre>",
        "```\nfirst\n\nlast\n```",
    );
}

#[test]
fn line_breaks_in_prose_keep_the_markdown_hard_break() {
    assert_body("<p>line1<br>line2</p>", "line1  \nline2");
}

#[test]
fn highlighted_code_keeps_indentation_and_blank_lines_between_tokens() {
    assert_body(
        "<pre><code><span>if ready:\n</span><span>    run()</span>\n\n\n<span>  end</span></code></pre>",
        "```\nif ready:\n    run()\n\n\n  end\n```",
    );
}

#[test]
fn syntax_markup_does_not_change_code_or_indentation() {
    let source =
        r##"type Pair {<br>	<a href="#Reader">Reader</a><br> <span>   <b>Writer</b></span><br>}"##;
    for block in [source.to_owned(), format!("<code>{source}</code>")] {
        assert_body(
            &format!("<pre>{block}</pre>"),
            "```\ntype Pair {\n\tReader\n    Writer\n}\n```",
        );
    }
    assert_body(
        "<pre><code>struct Map<div>where Key: Ord,</div>{}</code></pre>",
        "```\nstruct Map\nwhere Key: Ord,\n{}\n```",
    );
    assert_body(
        r##"<code><a href="#Reader">Reader</a> &amp; <b>Writer</b></code>"##,
        "`Reader & Writer`",
    );
}

#[test]
fn code_references_keep_the_label_without_markdown_syntax() {
    assert_body(
        r##"<pre><code class="language-rust">fn <a href="#method">write</a>(<strong>value</strong>: &amp;str)</code></pre>"##,
        "```rust\nfn write(value: &str)\n```",
    );
}

#[test]
fn pre_and_inline_code_preserve_their_contents_and_delimiters() {
    for (inner, text) in [
        ("plain text", "plain text"),
        ("fn main() {}", "fn main() {}"),
        (r"\ * _ ` [ ] end", r"\ * _ ` [ ] end"),
        ("`hello", "`hello"),
        ("<!-- c -->`hello", "`hello"),
        ("abc\n\\` def", "abc\n\\` def"),
        ("\\`hello", "\\`hello"),
        ("<span>`x`</span>", "`x`"),
        ("abc<span>X</span>`def", "abcX`def"),
        ("<span>abc</span>`def", "abc`def"),
        (
            "<span>line1\n</span><span>line2\n</span><span>line3</span>",
            "line1\nline2\nline3",
        ),
        (
            "<span data-line=\"1\">line1\n</span><span data-line=\"2\">line2\n</span><span data-line=\"3\">line3</span>",
            "line1\nline2\nline3",
        ),
        ("line1<br>line2", "line1\nline2"),
        ("<mark>a_b*c</mark>", "a_b*c"),
        ("<span>line1\n</span>line2", "line1\nline2"),
    ] {
        for contents in [inner.to_owned(), format!("<code>{inner}</code>")] {
            assert_body(
                &format!("<pre>{contents}</pre>"),
                &format!("```\n{text}\n```"),
            );
        }
    }
    for contents in ["a ``` b", "<code>a ``` b</code>"] {
        assert_body(&format!("<pre>{contents}</pre>"), "````\na ``` b\n````");
    }
    for (parent, child, lang, text) in [
        ("", " class=\"language-rust\"", "rust", "fn main() {}"),
        (" class=\"language-rust\"", "", "rust", "x"),
        (" class=\"language-rust\"", " class=\"\"", "", "x"),
    ] {
        assert_body(
            &format!("<pre{parent}><code{child}>{text}</code></pre>"),
            &format!("```{lang}\n{text}\n```"),
        );
    }
    assert_bodies(&[
        (
            "<p><code><span>line1\n</span>line2</code></p>",
            "`line1 line2`",
        ),
        (
            "<pre><span>line1\n</span><span><b>line2</b></span></pre>",
            "```\nline1\nline2\n```",
        ),
        (
            "<ul><li>intro<pre><code>line1\nline2</code></pre></li></ul>",
            "*   intro\n\n    ```\n    line1\n    line2\n    ```",
        ),
        (
            "<pre><pre>abc<span>X</span>`def</pre></pre>",
            "```\nabcX`def\n```",
        ),
        (
            "<pre><div>ALPHA</div><div>BETA</div></pre>",
            "```\nALPHA\nBETA\n```",
        ),
    ]);
}

#[test]
fn an_html_language_class_with_a_backtick_is_dropped_so_the_fence_still_opens() {
    use pulldown_cmark::{Event, Parser, Tag};

    for (language, info) in [("rs", "rs"), ("r`s", "")] {
        let input = format!(r#"<pre><code class="language-{language}">x</code></pre>"#);
        let converted = convert(&article(&input));
        let body = converted.body();
        assert_eq!(body, format!("```{info}\nx\n```"));
        assert!(matches!(
            Parser::new(body).next(),
            Some(Event::Start(Tag::CodeBlock(_)))
        ));
    }
}

#[test]
fn preformatted_references_keep_destinations_outside_the_literal_text() {
    for html in [
        r##"<pre>See <a href="/spec">the spec</a> and <a href="#local">notes</a>.</pre>"##,
        r#"<pre><code>See <a href="/spec">the spec</a> and notes.</code></pre>"#,
    ] {
        assert_body(
            html,
            "```\nSee the spec and notes.\n```\n\n[the spec](/spec)",
        );
    }
}
