use super::test_helpers::{article, assert_bodies, convert};

/// [T-FC015] [T-FC016] [T-FC017] [T-FC019] [T-FC020] [T-FC083] Fence width and language.
/// [T-FC021] [T-FC022] [T-FC027] [T-FC028] [T-FC034] [T-FC035] Literal backticks and backslashes.
/// [T-FC037] [T-FC039] [T-FC040] [T-FC052] [T-FC053] [T-FC054] [T-FC055] Child and sibling whitespace.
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
    ]);
}

/// [T-FC024] A nested pre must stay inside its list item.
#[test]
fn li_pre_stays_in_the_same_item_as_the_list_marker() {
    let article = article("<ul><li>intro<pre><code>line1\nline2</code></pre></li></ul>");

    let result = convert(&article);
    let markdown = result.markdown();

    let marker_line = markdown
        .lines()
        .find(|line| line.contains("intro"))
        .expect("the list marker line must carry the li's leading text");
    assert!(
        marker_line.trim_start().starts_with(['-', '*']),
        "the li's leading text must carry a list marker:\n{markdown}"
    );

    let fence_body_lines: Vec<&str> = markdown
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed == "```" || trimmed == "line1" || trimmed == "line2"
        })
        .collect();
    assert_eq!(
        fence_body_lines.len(),
        4,
        "expected two fence delimiters and two content lines:\n{markdown}"
    );
    for line in fence_body_lines {
        assert!(
            line.starts_with(' '),
            "a <pre> block inside <li> must stay indented under the list marker, \
             not break out as a column-0 block: {line:?}\n{markdown}"
        );
    }
}

/// [T-FC036] A backtick-led text node after an element child survives
/// unescaped when its pre is nested inside another pre.
#[test]
fn backtick_led_text_in_a_nested_pre_survives_unescaped() {
    let article = article("<pre><pre>abc<span>X</span>`def</pre></pre>");

    let result = convert(&article);
    let markdown = result.markdown();

    assert!(
        markdown.contains("abcX`def"),
        "the inner pre's second text node's leading backtick must survive unescaped:\n{markdown}"
    );
    assert!(
        !markdown.contains(r"abcX\`def"),
        "no backslash may precede the inner pre's second text node's backtick:\n{markdown}"
    );
}

/// [T-FC038] Adjacent block children must not accumulate extra blank lines.
#[test]
fn adjacent_block_children_boundary_keeps_newlines_capped_at_two() {
    let article = article("<pre><div>ALPHA</div><div>BETA</div></pre>");

    let result = convert(&article);
    let markdown = result.markdown();

    let alpha_end = markdown
        .find("ALPHA")
        .expect("first block child's text must be present")
        + "ALPHA".len();
    let beta_start = markdown
        .find("BETA")
        .expect("second block child's text must be present");
    let between = &markdown[alpha_end..beta_start];
    let newline_run = between.chars().filter(|&c| c == '\n').count();

    assert!(
        newline_run <= 2,
        "the boundary between adjacent block children must carry at most 2 newlines, \
         got {newline_run}:\n{markdown}"
    );
}
