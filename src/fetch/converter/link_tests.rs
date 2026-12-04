use super::test_helpers::{article, assert_bodies, assert_body, convert};
use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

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
            "<pre><a href='x'> \t\n</a>end</pre>",
            "```\n[](x) \t\nend\n```",
        ),
        (r#"<p><a href="" title="here"></a>tail</p>"#, "tail"),
    ]);
    let url = "https://example.com/target";
    for (label, title, suffix) in [
        ("link text", "My Title", ""),
        ("", "say &quot;hi&quot;", r#" "say \"hi\"""#),
        ("", "  line1  \n\n   line2 ", r#" "line1 line2""#),
        ("", "   ", r#" """#),
    ] {
        assert_body(
            &format!(r#"<p><a href="{url}" title="{title}">{label}</a></p>"#),
            &format!("[{label}]({url}{suffix})"),
        );
    }
}

#[test]
fn visible_text_preserves_literal_character_references() {
    for html in [
        r#"<img src="x.png" alt="&amp;copy; &amp;#38;">"#,
        r#"<a href="x">&amp;copy; &amp;#38;</a>"#,
    ] {
        let page = convert(&article(html));
        let text: String = Parser::new(page.body())
            .filter_map(|event| match event {
                Event::Text(text) => Some(text.into_string()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "&copy; &#38;", "{html}");
    }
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

#[test]
fn image_and_empty_anchor_titles_round_trip() {
    for (attribute, title) in [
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
        (r"a\", r"a\"),
        (r"a\&quot;b", r#"a\"b"#),
        (r"a\*b", r"a\*b"),
        ("literal &amp;copy; &amp;#38;", "literal &copy; &#38;"),
    ] {
        let url_attribute = "../symbols?name=&amp;copy;&amp;number=&amp;#38;&amp;x=2";
        let url = "../symbols?name=&copy;&number=&#38;&x=2";
        for (html, expected) in [
            (
                format!("<p><img src=\"{url_attribute}\" title=\"{attribute}\"></p>"),
                Tag::Image {
                    link_type: LinkType::Inline,
                    dest_url: url.into(),
                    title: title.into(),
                    id: "".into(),
                },
            ),
            (
                format!("<p><a href=\"{url_attribute}\" title=\"{attribute}\"></a></p>"),
                Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url: url.into(),
                    title: title.into(),
                    id: "".into(),
                },
            ),
        ] {
            let result = convert(&article(&html));

            assert_eq!(
                Parser::new(result.body()).collect::<Vec<_>>(),
                lone_paragraph(expected),
                "title attribute {attribute:?} must close and read back unchanged:\n{}",
                result.markdown()
            );
        }
    }
}
