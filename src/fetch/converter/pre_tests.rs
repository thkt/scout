use super::test_helpers::{article, assert_bodies, convert};

#[test]
fn pre_and_inline_code_preserve_their_contents_and_delimiters() {
    assert_bodies(&[
        (
            r"<pre><code>\ * _ ` [ ] end</code></pre>",
            "```\n\\ * _ ` [ ] end\n```",
        ),
        ("<pre><code>a ``` b</code></pre>", "````\na ``` b\n````"),
        ("<pre>a ``` b</pre>", "````\na ``` b\n````"),
        (
            r#"<pre><code class="language-rust">fn main() {}</code></pre>"#,
            "```rust\nfn main() {}\n```",
        ),
        (
            r#"<pre class="language-rust"><code>x</code></pre>"#,
            "```rust\nx\n```",
        ),
        (
            r#"<pre class="language-rust"><code class="">x</code></pre>"#,
            "```\nx\n```",
        ),
        ("<pre>plain text</pre>", "```\nplain text\n```"),
        (
            "<pre><code>fn main() {}</code></pre>",
            "```\nfn main() {}\n```",
        ),
        ("<pre>`hello</pre>", "```\n`hello\n```"),
        ("<pre><!-- c -->`hello</pre>", "```\n`hello\n```"),
        ("<pre>abc\n\\` def</pre>", "```\nabc\n\\` def\n```"),
        ("<pre>\\`hello</pre>", "```\n\\`hello\n```"),
        ("<pre><span>`x`</span></pre>", "```\n`x`\n```"),
        ("<pre>abc<span>X</span>`def</pre>", "```\nabcX`def\n```"),
        ("<pre><span>abc</span>`def</pre>", "```\nabc`def\n```"),
        (
            "<pre><span>line1\n</span><span>line2\n</span><span>line3</span></pre>",
            "```\nline1\nline2\nline3\n```",
        ),
        (
            "<pre><span data-line=\"1\">line1\n</span>\
         <span data-line=\"2\">line2\n</span>\
         <span data-line=\"3\">line3</span></pre>",
            "```\nline1\nline2\nline3\n```",
        ),
        ("<pre>line1<br>line2</pre>", "```\nline1  \nline2\n```"),
        ("<pre><mark>a_b*c</mark></pre>", "```\na_b*c\n```"),
        (
            "<pre><span>line1\n</span>line2</pre>",
            "```\nline1\nline2\n```",
        ),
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
