mod common;

use std::process::Output;
use std::time::Duration;

fn run_scout_fetch_via_proxy(html: &str, context: &str) -> Option<Output> {
    let (proxy_url, connection_count, _handle) =
        common::spawn_mock_proxy(200, Duration::ZERO, html.as_bytes())?;

    let mut cmd = common::scout_with_clean_env();
    cmd.env("HTTP_PROXY", &proxy_url)
        .args(["fetch", "http://example.com/"]);
    let output = cmd.output().expect("scout fetch failed to run");

    common::assert_proxy_was_dialed(
        &connection_count,
        context,
        "the stdout asserted below did not come from the fixture",
    );
    Some(output)
}

fn fetch_markdown(html: &str, context: &str) -> Option<String> {
    let output = run_scout_fetch_via_proxy(html, context)?;
    assert!(
        output.status.success(),
        "{context}: scout fetch should exit 0, got:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)
        .unwrap_or_else(|e| panic!("{context}: stdout should be valid UTF-8: {e}"));
    assert!(
        !stdout.contains("Readability extraction failed"),
        "{context}: fixture must extract cleanly (no RAW_FALLBACK_NOTE) so the \
         assertion below exercises neutralize_yaml_markers_outside_fences, not \
         the raw-HTML fallback path; got:\n{stdout}"
    );
    Some(stdout)
}

fn split_frontmatter<'a>(markdown: &'a str, context: &str) -> (&'a str, &'a str) {
    let open_at = if markdown.starts_with("---\n") {
        0
    } else {
        markdown.find("\n---\n").map_or_else(
            || panic!("{context}: output should contain an opening --- line, got:\n{markdown}"),
            |at| at + 1,
        )
    };
    let after_open = &markdown[open_at + "---\n".len()..];
    after_open.split_once("---\n\n").unwrap_or_else(|| {
        panic!("{context}: output should contain a closed frontmatter block, got:\n{markdown}")
    })
}

const SHORT_TITLE_THAT_READABILITY_KEEPS_VERBATIM: &str = r#"Report --- "Special" Edition"#;

const ARTICLE_INTRO: &str =
    "This article body demonstrates why untrusted page content must never be
trusted to define its own document structure, since a hostile page could
otherwise smuggle a forged YAML boundary into the rendered output.";
const ARTICLE_OUTRO: &str =
    "The paragraph above closes out the demonstration with more genuine prose
so that Readability keeps scoring this block as the main content region
rather than discarding it as boilerplate noise.";

fn article_html_with_title(title: &str, injected: &str) -> String {
    format!(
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
    )
}

fn article_html(injected: &str) -> String {
    article_html_with_title("Marker Injection Post", injected)
}

fn assert_rendered_article(html: &str, expected: &str, context: &str) {
    let Some(markdown) = fetch_markdown(&article_html(html), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);
    let intro = ARTICLE_INTRO.replace('\n', " ");
    let outro = ARTICLE_OUTRO.replace('\n', " ");
    assert_eq!(
        body,
        format!("{intro}\n\n{expected}\n\n{outro}\n"),
        "{context}"
    );
}

#[test]
fn body_originated_bare_dash_line_does_not_appear_after_frontmatter_close() {
    let context = "bare dash body line";
    let Some(markdown) = fetch_markdown(&article_html("<p>---</p>"), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        !body.lines().any(|l| l == "---"),
        "a body-originated column-0 --- line must not appear as a bare --- \
         line after the frontmatter close, got body:\n{body}"
    );
}

#[test]
fn body_originated_bare_dots_line_does_not_appear_after_frontmatter_close() {
    let context = "bare dots body line";
    let Some(markdown) = fetch_markdown(&article_html("<p>...</p>"), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        !body.lines().any(|l| l == "..."),
        "a body-originated column-0 ... line must not appear as a bare ... \
         line after the frontmatter close, got body:\n{body}"
    );
}

#[test]
fn body_dash_evil_true_line_is_rewritten_to_asterisks_evil_true() {
    let context = "dash marker with inline content";
    let Some(markdown) = fetch_markdown(&article_html("<p>--- evil: true</p>"), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.lines().any(|l| l == "*** evil: true"),
        "--- evil: true must be rewritten to a *** evil: true line, got body:\n{body}"
    );
    assert!(
        !body.lines().any(|l| l == "--- evil: true"),
        "the original --- evil: true line must not survive rewriting, got body:\n{body}"
    );
}

#[test]
fn pre_code_column_zero_marker_survives_verbatim_inside_closed_fence() {
    let context = "pre element marker";
    let Some(markdown) = fetch_markdown(
        &article_html("<pre><code>---\nevil: true\n...\n</code></pre>"),
        context,
    ) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.contains("```\n---\nevil: true\n...\n```"),
        "column-0 markers inside a closed <pre>-derived fenced code block must \
         survive verbatim, not be rewritten to ***, got body:\n{body}"
    );
    assert!(
        !body.lines().any(|l| l == "***"),
        "no line inside the closed code fence should be rewritten to ***, got body:\n{body}"
    );
}

#[test]
fn bare_pre_column_zero_marker_survives_verbatim_inside_closed_fence() {
    let context = "bare pre element marker";
    let Some(markdown) =
        fetch_markdown(&article_html("<pre>---\nevil: true\n...\n</pre>"), context)
    else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.contains("```\n---\nevil: true\n...\n```"),
        "a bare <pre> (no <code> child) must be wrapped in a fence, and that \
         closed fence's column-0 YAML markers must \
         survive verbatim, not be rewritten to ***, the same combination \
         pre_code_column_zero_marker_survives_verbatim_inside_closed_fence pins for \
         <pre><code>, got body:\n{body}"
    );
    assert!(
        !body.lines().any(|l| l == "***"),
        "no line inside the closed code fence should be rewritten to ***, got body:\n{body}"
    );
}

#[test]
fn title_with_double_quotes_and_dashes_is_escaped_without_creating_a_new_line() {
    let title = SHORT_TITLE_THAT_READABILITY_KEEPS_VERBATIM;
    let context = "quoted-dash title";
    let Some(markdown) = fetch_markdown(
        &article_html_with_title(title, "<p>Injected content placeholder.</p>"),
        context,
    ) else {
        return;
    };
    let (frontmatter, _) = split_frontmatter(&markdown, context);

    let title_lines: Vec<&str> = frontmatter
        .lines()
        .filter(|l| l.starts_with("title:"))
        .collect();
    assert_eq!(
        title_lines,
        vec![r#"title: "Report --- \"Special\" Edition""#],
        "the title's \" must be escaped to \\\" and the whole value must stay \
         on write_yaml_str's single title: \"...\" line, got frontmatter:\n{frontmatter}"
    );
    assert!(
        !frontmatter.lines().any(|l| l == "---" || l == "..."),
        "an escaped title must not produce a bare --- or ... line inside the \
         frontmatter block, got frontmatter:\n{frontmatter}"
    );
}

#[test]
fn row_heading_label_survives_and_column_alignment_padding_is_absent() {
    let context = "row heading table with column alignment";
    let table = "<table><tbody>\
        <tr><th>Name</th><td>Alice</td></tr>\
        <tr><th>Occupation</th><td>Renowned Software Engineer</td></tr>\
        </tbody></table>";
    assert_rendered_article(
        table,
        "|  |  |\n| --- | --- |\n| Name | Alice |\n| Occupation | Renowned Software Engineer |",
        context,
    );
}

#[test]
fn marker_after_an_inline_code_span_that_looks_like_an_unclosed_fence_is_rewritten() {
    let context = "inline code opens an unmatched fence-looking line before a marker";
    let injected = "<p><code>```</code> before marker</p><p>--- evil: true</p>";
    let Some(markdown) = fetch_markdown(&article_html(injected), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.lines().any(|l| l == "*** evil: true"),
        "the marker following the unclosed fence-looking line must still be rewritten to \
         *** evil: true, got body:\n{body}"
    );
    assert!(
        !body.lines().any(|l| l == "--- evil: true"),
        "the original --- evil: true line must not survive rewriting, got body:\n{body}"
    );
}

#[test]
fn markers_outside_a_closed_fence_are_rewritten_while_the_fences_own_markers_survive_verbatim() {
    let title = SHORT_TITLE_THAT_READABILITY_KEEPS_VERBATIM;
    let injected = "<p>---</p><p>...</p><p>--- evil: true</p>\
                     <pre>---\nevil: true\n...\n</pre>";
    let context = "combined title and body markers";
    let Some(markdown) = fetch_markdown(&article_html_with_title(title, injected), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.contains("```\n---\nevil: true\n...\n```"),
        "the closed fence's own column-0 YAML markers must survive verbatim, \
         not be rewritten to ***, got body:\n{body}"
    );
    assert_eq!(
        body.lines().filter(|l| *l == "***").count(),
        2,
        "the bare --- paragraph and the bare ... paragraph, both outside any \
         fence, must each be rewritten to their own *** line, got body:\n{body}"
    );
    assert!(
        body.lines().any(|l| l == "*** evil: true"),
        "the --- evil: true paragraph, outside any fence, must be rewritten to \
         *** evil: true, got body:\n{body}"
    );
    let outside_fence = body.replacen("```\n---\nevil: true\n...\n```", "", 1);
    assert!(
        !outside_fence
            .lines()
            .any(|l| l.starts_with("---") || l.starts_with("...")),
        "no line outside the closed fence should start with --- or ..., \
         got body:\n{body}"
    );
}

#[test]
fn pre_with_one_span_per_line_produces_no_backslash_in_fetch_output() {
    let context = "syntax-highlighted pre with one span per line";
    let injected = "<pre><span data-line=\"1\">~/project$ ls -la\n</span>\
                     <span data-line=\"2\">`echo hello`\n</span>\
                     <span data-line=\"3\">plain trailing line</span></pre>";
    assert_rendered_article(
        injected,
        "```\n~/project$ ls -la\n`echo hello`\nplain trailing line\n```",
        context,
    );
}

#[test]
fn a_late_unclosed_fence_rewrites_markers_inside_earlier_closed_fences_too() {
    let context = "closed fence, paragraph, and unclosed fence combined";
    let closed_fence = "<pre>---\nevil: true\n...\n</pre>";
    let outside_marker = "<p>--- evil: true</p>";
    let unclosed_trick = "<p><code>```</code> before marker</p><p>... evil: unclosed</p>";
    let injected = format!("{closed_fence}{outside_marker}{unclosed_trick}");
    let Some(markdown) = fetch_markdown(&article_html(&injected), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.contains("```\n***\nevil: true\n***\n```"),
        "the <pre> block must still render as a fenced code block, got body:\n{body}"
    );
    assert!(
        !body.contains("```\n---\nevil: true\n...\n```"),
        "the closed fence's own markers must not survive verbatim once a \
         later fence in the same page never closes, got body:\n{body}"
    );
    assert!(
        body.lines().any(|l| l == "*** evil: true"),
        "the outside-fence paragraph marker must be rewritten to \
         *** evil: true, got body:\n{body}"
    );
    assert!(
        body.lines().any(|l| l == "*** evil: unclosed"),
        "the marker following the unclosed fence-looking line must be \
         rewritten to *** evil: unclosed, got body:\n{body}"
    );
    assert!(
        !body
            .lines()
            .any(|l| l.starts_with("---") || l.starts_with("...")),
        "no line anywhere in the page should start with --- or ... once the \
         page carries an unclosed fence, got body:\n{body}"
    );
}

#[test]
fn paragraph_fold_hard_break_and_table_and_list_counter_examples_converge_in_one_output() {
    let context = "paragraph fold, hard break, and table/list counter-examples combined";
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
        context,
    );
}

#[test]
fn empty_anchor_suppression_and_link_title_deletion_converge_in_one_fetch_output() {
    let context = "empty per-line code anchor and titled prose link combined";
    let code_with_line_anchors = "<pre><a href=\"#__codelineno-0-1\"></a>    def foo():\n\
         <a href=\"#__codelineno-0-2\"></a>        return 1\n</pre>";
    let titled_link = "<p>See <a href=\"https://example.com/target\" title=\"My Title\">link text</a> \
         for details.</p>";
    let injected = format!("{code_with_line_anchors}{titled_link}");
    assert_rendered_article(
        &injected,
        "```\n    def foo():\n        return 1\n```\n\nSee [link text](https://example.com/target) for details.",
        context,
    );
}

#[test]
fn fetch_output_truncated_at_the_cap_leaves_no_live_yaml_document_marker() {
    let context = "marker inside a fence whose close falls past the truncation cap";
    let filler = "x".repeat(80) + "\n";
    let pre_content = format!("---\nevil: true\n{}", filler.repeat(1_500));
    let injected = format!("<pre>{pre_content}</pre>");
    let Some(markdown) = fetch_markdown(&article_html(&injected), context) else {
        return;
    };
    let (_, body) = split_frontmatter(&markdown, context);

    assert!(
        body.len() < pre_content.len(),
        "{context}: output must actually be truncated for this scenario to be \
         meaningful, got {} bytes of body against a {}-byte <pre>, body:\n{body}",
        body.len(),
        pre_content.len()
    );
    assert!(
        body.contains("(truncated: showing"),
        "{context}: output should carry the truncation note, got body:\n{body}"
    );
    assert!(
        !body.lines().any(|l| l == "---"),
        "{context}: a marker that survived verbatim only because its fence \
         looked closed must be re-neutralized once truncation removes that \
         fence's own closing delimiter, got body:\n{body}"
    );
}
