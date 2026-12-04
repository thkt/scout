mod common;

const TITLE: &str = "Marker Injection Post";
const QUOTED_TITLE: &str = r#"Report --- "Special" Edition"#;

const ARTICLE_INTRO: &str =
    "This article body demonstrates why untrusted page content must never be
trusted to define its own document structure, since a hostile page could
otherwise smuggle a forged YAML boundary into the rendered output.";
const ARTICLE_OUTRO: &str =
    "The paragraph above closes out the demonstration with more genuine prose
so that Readability keeps scoring this block as the main content region
rather than discarding it as boilerplate noise.";

fn fetch_article(title: &str, injected: &str) -> Option<String> {
    let html = format!(
        r#"<!DOCTYPE html>
<html>
<head><title>{title}</title></head>
<body>
<nav>Navigation links here</nav>
<article>
<h1>Marker Injection Post</h1>
<p class="author">By Jane Doe</p>
<p>{ARTICLE_INTRO}</p>
{injected}
<p>{ARTICLE_OUTRO}</p>
</article>
<footer>Site footer</footer>
</body>
</html>"#
    );
    let output = common::fetch_response("http://example.com/", None, html.as_bytes(), &[])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let markdown = String::from_utf8(output.stdout).unwrap();
    assert!(
        !markdown.contains("Readability extraction failed"),
        "{title}: {markdown}"
    );
    Some(markdown)
}

#[track_caller]
fn assert_rendered_article(html: &str, expected: &str) {
    let intro = ARTICLE_INTRO.replace('\n', " ");
    let outro = ARTICLE_OUTRO.replace('\n', " ");
    for (title, yaml_title, heading) in [
        (TITLE, TITLE, ""),
        (
            QUOTED_TITLE,
            r#"Report --- \"Special\" Edition"#,
            "#### Marker Injection Post\n\n",
        ),
    ] {
        let Some(markdown) = fetch_article(title, html) else {
            return;
        };
        let expected = format!(
            r#"---
title: "{yaml_title}"
author: "By Jane Doe"
---

{heading}{intro}

{expected}

{outro}
"#
        );
        assert_eq!(markdown, expected, "{title}: {html}");
    }
}

#[test]
fn article_markers_are_rewritten_in_prose_and_preserved_in_fenced_code() {
    let fenced = "```\n---\nevil: true\n...\n```";
    for (html, expected) in [
        ("<p>---</p>", "***"),
        ("<p>...</p>", "***"),
        ("<p>--- evil: true</p>", "*** evil: true"),
        ("<pre><code>---\nevil: true\n...\n</code></pre>", fenced),
        ("<pre>---\nevil: true\n...\n</pre>", fenced),
        (
            "<p>Injected content placeholder.</p>",
            "Injected content placeholder.",
        ),
        (
            "<p>---</p><p>...</p><p>--- evil: true</p>\
             <pre>---\nevil: true\n...\n</pre>",
            "***\n\n***\n\n*** evil: true\n\n```\n---\nevil: true\n...\n```",
        ),
        (
            "<p><code>```</code> before marker</p><p>--- evil: true</p>",
            "```` ``` ```` before marker\n\n*** evil: true",
        ),
    ] {
        assert_rendered_article(html, expected);
    }
}

#[test]
fn row_heading_label_survives_and_column_alignment_padding_is_absent() {
    let table = "<table><tbody>\
        <tr><th>Name</th><td>Alice</td></tr>\
        <tr><th>Occupation</th><td>Renowned Software Engineer</td></tr>\
        </tbody></table>";
    assert_rendered_article(
        table,
        "|  |  |\n| --- | --- |\n| Name | Alice |\n| Occupation | Renowned Software Engineer |",
    );
}

#[test]
fn pre_with_one_span_per_line_produces_no_backslash_in_fetch_output() {
    let injected = "<pre><span data-line=\"1\">~/project$ ls -la\n</span>\
                     <span data-line=\"2\">`echo hello`\n</span>\
                     <span data-line=\"3\">plain trailing line</span></pre>";
    assert_rendered_article(
        injected,
        "```\n~/project$ ls -la\n`echo hello`\nplain trailing line\n```",
    );
}

#[test]
fn a_late_unclosed_fence_rewrites_markers_inside_earlier_closed_fences_too() {
    let closed_fence = "<pre>---\nevil: true\n...\n</pre>";
    let outside_marker = "<p>--- evil: true</p>";
    let unclosed_trick = "<p><code>```</code> before marker</p><p>... evil: unclosed</p>";
    let injected = format!("{closed_fence}{outside_marker}{unclosed_trick}");
    assert_rendered_article(
        &injected,
        "```\n***\nevil: true\n***\n```\n\n*** evil: true\n\n```` ``` ```` before marker\n\n*** evil: unclosed",
    );
}

#[test]
fn paragraph_fold_hard_break_and_table_and_list_counter_examples_converge_in_one_output() {
    let fold_paragraph = "<p>river bank line one\nriver bank line two</p>";
    let hard_break_paragraph = "<p>bridge deck line one<br>bridge deck line two</p>";
    let table = "<table><tbody>\
        <tr><th>Harbor</th><td>harbor cell line one<br>harbor cell line two</td></tr>\
        <tr><th>Note</th><td>second row keeps this a genuine data table</td></tr>\
        </tbody></table>";
    let list = "<ul><li>lighthouse item line one<br>lighthouse item line two</li></ul>";
    let injected = format!("{fold_paragraph}{hard_break_paragraph}{table}{list}");
    assert_rendered_article(
        &injected,
        concat!(
            "river bank line one river bank line two\n\n",
            "bridge deck line one  \nbridge deck line two\n\n",
            "|  |  |\n| --- | --- |\n| Harbor | harbor cell line one   harbor cell line two |\n| Note | second row keeps this a genuine data table |\n\n",
            "*   lighthouse item line one\n    lighthouse item line two",
        ),
    );
}

#[test]
fn empty_anchor_suppression_and_link_title_deletion_converge_in_one_fetch_output() {
    let code_with_line_anchors = "<pre><a href=\"#__codelineno-0-1\"></a>    def foo():\n\
         <a href=\"#__codelineno-0-2\"></a>        return 1\n</pre>";
    let titled_link = "<p>See <a href=\"https://example.com/target\" title=\"My Title\">link text</a> \
         for details.</p>";
    let injected = format!("{code_with_line_anchors}{titled_link}");
    assert_rendered_article(
        &injected,
        "```\n    def foo():\n        return 1\n```\n\nSee [link text](https://example.com/target) for details.",
    );
}

#[test]
fn fetch_output_truncated_at_the_cap_leaves_no_live_yaml_document_marker() {
    let filler = "x".repeat(80) + "\n";
    let pre_content = format!("---\nevil: true\n{}", filler.repeat(1_500));
    let Some(markdown) = fetch_article(TITLE, &format!("<pre>{pre_content}</pre>")) else {
        return;
    };
    let (_, body) = markdown
        .strip_prefix("---\n")
        .unwrap()
        .split_once("---\n\n")
        .unwrap();
    assert!(body.len() < pre_content.len());
    assert!(body.contains("(truncated: showing"));
    assert!(!body.lines().any(|line| line == "---"));
}
