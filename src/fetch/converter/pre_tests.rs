use super::test_helpers::{article, assert_bodies, assert_body, convert};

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
        ("line1<br>line2", "line1  \nline2"),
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
            "```\nline1\n**line2**\n```",
        ),
        (
            "<ul><li>intro<pre><code>line1\nline2</code></pre></li></ul>",
            "*   intro\n\n    ```\n    line1\n    line2\n    ```",
        ),
        (
            "<pre><pre>abc<span>X</span>`def</pre></pre>",
            "````\n```\nabcX`def\n```\n````",
        ),
        (
            "<pre><div>ALPHA</div><div>BETA</div></pre>",
            "```\nALPHA\n\nBETA\n```",
        ),
    ]);
}

#[test]
fn fence_width_alone_does_not_validate_an_html_language_class() {
    use pulldown_cmark::{Event, Parser, Tag};

    for (language, opens_block) in [("rs", true), ("r`s", false)] {
        let input = format!(r#"<pre><code class="language-{language}">x</code></pre>"#);
        let converted = convert(&article(&input));
        let body = converted.markdown().strip_prefix("---\n---\n\n").unwrap();
        assert_eq!(body, format!("```{language}\nx\n```"));
        assert_eq!(
            matches!(
                Parser::new(body).next(),
                Some(Event::Start(Tag::CodeBlock(_)))
            ),
            opens_block
        );
    }
}
