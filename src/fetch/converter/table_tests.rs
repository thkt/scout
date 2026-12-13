use super::test_helpers::{article, assert_body, convert};
use pulldown_cmark::{Event, Options, Parser, Tag};

const COLUMNS: &str = "| Name | Age |\n| --- | --- |\n| Alice | 30 |";
const CAPTION_ONLY: &str = "<table><caption>Empty</caption></table>";
const PIPE_IN_CODE: &str =
    "<table><tbody><tr><td><pre><code>a | b</code></pre></td><td>x</td></tr></tbody></table>";

fn render_table(html: &str) -> String {
    convert(&article(html)).markdown
}

#[test]
fn empty_code_does_not_add_backticks_to_a_blank_cell() {
    assert_body(
        "<table><tr><td><code></code></td><td><code><nil></code></td><td><code>&lt;nil&gt;</code></td></tr></table>",
        "|  |  |  |\n| --- | --- | --- |\n|  |  | `<nil>` |",
    );
}

#[test]
fn table_rows_headers_and_captions() {
    for (kind, column, left, right) in [
        ("th", "Age", "Alice", "30"),
        ("th", "City", "Al", "Springfield"),
        ("th", "Value", "A\u{00A0}B", "x"),
        ("td", "Alice", "Bob", "30"),
    ] {
        let html = format!(
            "<table><thead><tr><th>Name</th><{kind}>{column}</{kind}></tr></thead>\
             <tbody><tr><td>{left}</td><td>{right}</td></tr></tbody></table>"
        );
        assert_body(
            &html,
            &format!("| Name | {column} |\n| --- | --- |\n| {left} | {right} |"),
        );
    }
    assert_body(
        "<table><tbody><tr><th>Name</th><td>Alice</td></tr>\
         <tr><th>Age</th><td>30</td></tr></tbody></table>",
        "|  |  |\n| --- | --- |\n| Name | Alice |\n| Age | 30 |",
    );
    assert_body(
        "<table><tbody><tr><td>Alice</td><td>30</td></tr>\
         <tr><th>Bob</th><th>40</th></tr></tbody></table>",
        "|  |  |\n| --- | --- |\n| Alice | 30 |\n| Bob | 40 |",
    );
    assert_body(
        "<table><thead><tr><th>Name</th><th>Age</th></tr>\
         <tr><th>Category A</th><th>Category B</th></tr></thead>\
         <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
        "| Name | Age |\n| --- | --- |\n| Category A | Category B |\n| Alice | 30 |",
    );
    assert_body(
        "<table><tbody><tr><th>Name</th><th>Age</th></tr>\
         <tr><td>Alice</td><td>30</td></tr></tbody></table>",
        COLUMNS,
    );
    assert_body(CAPTION_ONLY, "Empty");
    assert_body(
        "<table>\n  <tr>\n    <th>Name</th>\n    <th>Age</th>\n  </tr>\n\
         \n  <tr>\n    <td>Alice</td>\n    <td>30</td>\n  </tr>\n</table>",
        COLUMNS,
    );
    assert_body(
        "<table><caption>Cap</caption><thead><tr><th>A</th><th>B</th></tr></thead>\
         <tbody><tr><td>1</td><td>2</td></tr></tbody></table>",
        "Cap\n| A | B |\n| --- | --- |\n| 1 | 2 |",
    );
}

#[test]
fn first_nonempty_thead_row_precedes_body_rows_and_sets_the_header() {
    for (rows, expected) in [
        (
            "<tr><td>D</td></tr>\
             <thead><tr><th>A</th><td>B</td></tr><tr><th>second</th></tr></thead>\
             <tfoot><tr><th>F</th></tr></tfoot>",
            "| A | B |\n| --- | --- |\n| D |  |\n| second |  |\n| F |  |",
        ),
        (
            "<thead></thead><tbody><tr><th>C</th></tr></tbody>\
             <tr><td>D</td></tr>",
            "| C |\n| --- |\n| D |",
        ),
        (
            "<thead><tr><td>explicit</td></tr></thead>\
             <tbody><tr><td>a</td><td>b</td><td>c</td></tr></tbody>\
             <tr><td>D</td></tr>",
            "| explicit |  |  |\n| --- | --- | --- |\n| a | b | c |\n| D |  |  |",
        ),
        (
            "<thead><tr><th></th></tr><tr><th>Name</th></tr></thead>",
            "|  |\n| --- |\n| Name |",
        ),
        (
            "<tr><th>Early</th><th>Row</th></tr>\
             <thead><tr><th>Name</th><th>Age</th></tr></thead>\
             <tbody><tr><td>Alice</td><td>30</td></tr></tbody>",
            "| Name | Age |\n| --- | --- |\n| Early | Row |\n| Alice | 30 |",
        ),
        (
            "<thead><tr><th>First</th></tr></thead>\
             <tbody><tr><td>a</td></tr></tbody>\
             <thead><tr><th>Second</th></tr></thead>\
             <tbody><tr><td>b</td></tr></tbody>",
            "| First |\n| --- |\n| a |\n| Second |\n| b |",
        ),
        (
            "<thead><tr></tr><tr><th>Name</th><th>Age</th></tr></thead>\
             <tbody><tr><th>Bob</th><th>40</th></tr></tbody>",
            "| Name | Age |\n| --- | --- |\n| Bob | 40 |",
        ),
    ] {
        assert_body(&format!("<table>{rows}</table>"), expected);
    }
}

#[test]
fn preformatted_table_cells() {
    for (pre, code, neighbor) in [
        ("<code>line1\nline2</code>", "`line1 line2`", "b"),
        ("<code>let x = 1;</code>", "`let x = 1;`", "b"),
        ("<code>a ``` b</code>", "````a ``` b````", "b"),
        ("<code>`code`</code>", "`` `code` ``", "b"),
        ("x\ny", "`x y`", "b"),
        ("prefix<code>x</code>suffix", "`prefixxsuffix`", "b"),
        (
            "<code>visible<script>hidden()</script></code>",
            "`visible`",
            "b",
        ),
        ("<code>a<br>b</code>", "`a b`", "c"),
        ("<code>a | b</code>", r"`a \| b`", "x"),
        (r"<code>a\</code>", r"`a\`", "second"),
    ] {
        let cell = format!("<td><pre>{pre}</pre></td>");
        assert_body(
            &format!(
                "<table><thead><tr><th>H</th></tr></thead><tbody><tr>{cell}</tr></tbody></table>"
            ),
            &format!("| H |\n| --- |\n| {code} |"),
        );
        assert_body(
            &format!("<table><tbody><tr>{cell}<td>{neighbor}</td></tr></tbody></table>"),
            &format!("|  |  |\n| --- | --- |\n| {code} | {neighbor} |"),
        );
    }
}

#[test]
fn gfm_keeps_the_literal_pipe_inside_a_single_code_cell() {
    let markdown = render_table(PIPE_IN_CODE);
    let events: Vec<_> = Parser::new_ext(&markdown, Options::ENABLE_TABLES).collect();
    let cells = events
        .iter()
        .filter(|e| matches!(e, Event::Start(Tag::TableCell)))
        .count();
    assert_eq!(cells, 4, "two header cells and two body cells: {markdown}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Code(code) if code.as_ref() == "a | b"))
    );
}

#[test]
fn a_rowless_table_has_no_gfm_table_node() {
    let markdown = render_table(CAPTION_ONLY);
    assert!(
        !Parser::new_ext(&markdown, Options::ENABLE_TABLES)
            .any(|event| matches!(event, Event::Start(Tag::Table(_))))
    );
}

#[test]
fn nested_table_rows_are_rendered_only_inside_their_own_cell() {
    let output = render_table(
        "<table><tr><td>OUTER<table><tr><th>INNER</th></tr></table></td></tr></table>",
    );
    assert_eq!(output.matches("INNER").count(), 1, "{output}");
    assert_eq!(output.matches("OUTER").count(), 1, "{output}");
}

#[test]
fn source_fidelity_keeps_cell_spans_without_inventing_columns() {
    for rows in [
        r#"<tr><th>Service</th><th>Price</th></tr><tr><td rowspan="2">Mail</td><td>10 USD</td></tr><tr><td>15 USD</td></tr>"#,
        r#"<tr><th colspan="2">料金</th><th>期限</th></tr><tr><td>A</td><td>B</td><td>30 日</td></tr>"#,
        r#"<tr><td rowspan="0">A &amp; B</td><td>15</td></tr><tr><td>20</td></tr>"#,
    ] {
        let html = format!("<table><tbody>{rows}</tbody></table>");
        assert_body(&html, &format!("```html\n{html}\n```"));
    }
}

#[test]
fn source_fidelity_fences_complex_tables_without_exposing_scripts_or_styles() {
    let html = r#"<table><tr><td colspan="2">A ``` B<script>private()</script><style>rule{}</style></td></tr></table>"#;
    assert_body(
        html,
        "````html\n<table><tbody><tr><td colspan=\"2\">A ``` B</td></tr></tbody></table>\n````",
    );
}

#[test]
fn source_fidelity_only_shows_table_content_and_structure_in_markdown() {
    assert_body(
        r#"<table data-key="private"><tr><td colspan="2" onclick="private()">A<!--private--><input type="hidden" value="private"><a href="/b">B</a></td></tr></table>"#,
        "```html\n<table><tbody><tr><td colspan=\"2\">A<a href=\"/b\">B</a></td></tr></tbody></table>\n```",
    );
}
