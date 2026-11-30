use super::test_helpers::{article, assert_bodies, convert};
use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

/// [T-FC026] [T-FC048] [T-FC049] [T-FC050] [T-FC051] [T-FC073] [T-FC074]
/// [T-FC075] [T-FC076] [T-FC077] Link labels, destinations and optional titles.
#[test]
fn anchor_output_depends_on_label_and_destination() {
    assert_bodies(&[
        (
            r#"<p><a href="https://example.com/wiki/Foo_(bar)">Foo</a></p>"#,
            r"[Foo](https://example.com/wiki/Foo_\(bar\))",
        ),
        (
            "<pre><a href=\"#__codelineno-0-1\"></a>    def foo():\n\
          <a href=\"#__codelineno-0-2\"></a>        return 1\n</pre>",
            "```\n    def foo():\n        return 1\n```",
        ),
        (
            r##"<p>See <a href="https://example.com/target" title="Target page"></a> and <a href="#top"></a> for details.</p>"##,
            r#"See [](https://example.com/target "Target page") and for details."#,
        ),
        (
            r##"<h2>Section<a class="headerlink" href="#section" title="Link to this heading"></a></h2>"##,
            "## Section",
        ),
        (
            r##"<p><a>plain text</a> and <a href="#nav"></a></p>"##,
            "plain text and",
        ),
        (
            r#"<p><a href="https://example.com/target" title="My Title">link text</a></p>"#,
            "[link text](https://example.com/target)",
        ),
        (
            r#"<p><a href="https://example.com/target" title="say &quot;hi&quot;"></a></p>"#,
            r#"[](https://example.com/target "say \"hi\"")"#,
        ),
        (
            "<p><a href=\"https://example.com/target\" title=\"  line1  \n\n   line2 \"></a></p>",
            r#"[](https://example.com/target "line1 line2")"#,
        ),
        (
            r#"<p><a href="https://example.com/target" title="   "></a></p>"#,
            r#"[](https://example.com/target "")"#,
        ),
        (r#"<p><a href="" title="here"></a>tail</p>"#, "tail"),
    ]);
}

fn body_events(markdown: &str) -> Vec<Event<'_>> {
    let body = markdown
        .strip_prefix("---\n---\n\n")
        .expect("an article without metadata must start with an empty frontmatter");
    Parser::new(body).collect()
}

fn lone_paragraph(element: Tag<'_>) -> Vec<Event<'_>> {
    let end = element.to_end();
    vec![
        Event::Start(Tag::Paragraph),
        Event::Start(element),
        Event::End(end),
        Event::End(TagEnd::Paragraph),
    ]
}

/// A lone CR reaches the attribute only through `&#13;`; html5ever turns a
/// literal CR into LF.
const LINE_BREAK_TITLES: [(&str, &str); 10] = [
    ("a&#10;# Heading", "a # Heading"),
    ("a&#10;```rust", "a ```rust"),
    ("a&#10;~~~", "a ~~~"),
    ("a&#10;> quote", "a > quote"),
    ("a&#10;- item", "a - item"),
    ("a&#10;---&#10;b", "a --- b"),
    ("a&#10;...&#10;b", "a ... b"),
    ("a&#13;# Heading", "a # Heading"),
    ("a&#13;&#10;# Heading", "a # Heading"),
    ("&#10;# Heading&#10;", "# Heading"),
];

const BACKSLASH_TITLES: [(&str, &str); 3] = [
    (r"a\", r"a\"),
    (r"a\&quot;b", r#"a\"b"#),
    (r"a\*b", r"a\*b"),
];

/// [T-FC106] [T-FC107] [T-FC108] CommonMark reads the entire title back from one inline element.
#[test]
fn image_and_empty_anchor_titles_round_trip() {
    for (attribute, title) in LINE_BREAK_TITLES.into_iter().chain(BACKSLASH_TITLES) {
        for (html, expected) in [
            (
                format!("<p><img src=\"https://example.com/x.png\" title=\"{attribute}\"></p>"),
                Tag::Image {
                    link_type: LinkType::Inline,
                    dest_url: "https://example.com/x.png".into(),
                    title: title.into(),
                    id: "".into(),
                },
            ),
            (
                format!("<p><a href=\"https://example.com/target\" title=\"{attribute}\"></a></p>"),
                Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url: "https://example.com/target".into(),
                    title: title.into(),
                    id: "".into(),
                },
            ),
        ] {
            let result = convert(&article(&html));
            let markdown = result.markdown();

            assert_eq!(
                body_events(markdown),
                lone_paragraph(expected),
                "title attribute {attribute:?} must close and read back unchanged:\n{markdown}"
            );
        }
    }
}
