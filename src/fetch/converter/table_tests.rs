use super::test_helpers::{article, assert_bodies, convert};
use pulldown_cmark::{Event, Options, Parser, Tag};

const COLUMNS: &str = "| Name | Age |\n| --- | --- |\n| Alice | 30 |";
const CAPTION_ONLY: &str = "<table><caption>Empty</caption></table>";
const PIPE_IN_CODE: &str =
    "<table><tbody><tr><td><pre><code>a | b</code></pre></td><td>x</td></tr></tbody></table>";

fn render_table(html: &str) -> String {
    convert(&article(html)).markdown().to_owned()
}

#[test]
fn table_rows_headers_and_captions() {
    let explicit_thead_becomes_column_headers_with_separator = (
        "<table><thead><tr><th>Name</th><th>Age</th></tr></thead>\
         <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
        COLUMNS,
    );
    let mixed_row_headers_get_an_empty_column_header = (
        "<table><tbody><tr><th>Name</th><td>Alice</td></tr>\
         <tr><th>Age</th><td>30</td></tr></tbody></table>",
        "|  |  |\n| --- | --- |\n| Name | Alice |\n| Age | 30 |",
    );
    let column_widths_add_no_padding = (
        "<table><thead><tr><th>Name</th><th>City</th></tr></thead>\
         <tbody><tr><td>Al</td><td>Springfield</td></tr></tbody></table>",
        "| Name | City |\n| --- | --- |\n| Al | Springfield |",
    );
    let nonbreaking_space_stays_inside_the_cell = (
        "<table><thead><tr><th>Name</th><th>Value</th></tr></thead>\
         <tbody><tr><td>A\u{00A0}B</td><td>x</td></tr></tbody></table>",
        "| Name | Value |\n| --- | --- |\n| A\u{00A0}B | x |",
    );
    let first_thead_row_may_hold_a_data_cell = (
        "<table><thead><tr><th>Name</th><td>Alice</td></tr></thead>\
         <tbody><tr><td>Bob</td><td>30</td></tr></tbody></table>",
        "| Name | Alice |\n| --- | --- |\n| Bob | 30 |",
    );
    let all_th_row_after_a_data_row_stays_in_the_body = (
        "<table><tbody><tr><td>Alice</td><td>30</td></tr>\
         <tr><th>Bob</th><th>40</th></tr></tbody></table>",
        "|  |  |\n| --- | --- |\n| Alice | 30 |\n| Bob | 40 |",
    );
    let later_thead_rows_precede_tbody_rows = (
        "<table><thead><tr><th>Name</th><th>Age</th></tr>\
         <tr><th>Category A</th><th>Category B</th></tr></thead>\
         <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
        "| Name | Age |\n| --- | --- |\n| Category A | Category B |\n| Alice | 30 |",
    );
    let first_all_th_body_row_supplies_column_headers = (
        "<table><tbody><tr><th>Name</th><th>Age</th></tr>\
         <tr><td>Alice</td><td>30</td></tr></tbody></table>",
        COLUMNS,
    );
    let rowless_table_keeps_its_caption = (CAPTION_ONLY, "Empty");
    let newlines_between_tr_children_do_not_split_rows = (
        "<table>\n  <tr>\n    <th>Name</th>\n    <th>Age</th>\n  </tr>\n\
         \n  <tr>\n    <td>Alice</td>\n    <td>30</td>\n  </tr>\n</table>",
        COLUMNS,
    );
    let caption_sits_directly_above_the_header = (
        "<table><caption>Cap</caption><thead><tr><th>A</th><th>B</th></tr></thead>\
         <tbody><tr><td>1</td><td>2</td></tr></tbody></table>",
        "Cap\n| A | B |\n| --- | --- |\n| 1 | 2 |",
    );
    assert_bodies(&[
        explicit_thead_becomes_column_headers_with_separator,
        mixed_row_headers_get_an_empty_column_header,
        column_widths_add_no_padding,
        nonbreaking_space_stays_inside_the_cell,
        first_thead_row_may_hold_a_data_cell,
        all_th_row_after_a_data_row_stays_in_the_body,
        later_thead_rows_precede_tbody_rows,
        first_all_th_body_row_supplies_column_headers,
        rowless_table_keeps_its_caption,
        newlines_between_tr_children_do_not_split_rows,
        caption_sits_directly_above_the_header,
    ]);
}

#[test]
fn table_row_groups_preserve_headers_body_order_and_column_count() {
    let late_thead_keeps_earlier_data_and_later_rows = (
        "<table><tr><td>D</td></tr>\
         <thead><tr><th>A</th><td>B</td></tr><tr><th>second</th></tr></thead>\
         <tfoot><tr><th>F</th></tr></tfoot></table>",
        "| A | B |\n| --- | --- |\n| D |  |\n| second |  |\n| F |  |",
    );
    let cell_less_thead_leaves_first_all_th_body_row_promotable = (
        "<table><thead></thead><tbody><tr><th>C</th></tr></tbody>\
         <tr><td>D</td></tr></table>",
        "| C |\n| --- |\n| D |",
    );
    let widest_data_row_sets_header_and_final_row_width = (
        "<table><thead><tr><td>explicit</td></tr></thead>\
         <tbody><tr><td>a</td><td>b</td><td>c</td></tr></tbody>\
         <tr><td>D</td></tr></table>",
        "| explicit |  |  |\n| --- | --- | --- |\n| a | b | c |\n| D |  |  |",
    );
    let empty_th_occupies_a_header_cell_and_next_row_is_data = (
        "<table><thead><tr><th></th></tr><tr><th>Name</th></tr></thead></table>",
        "|  |\n| --- |\n| Name |",
    );
    assert_bodies(&[
        late_thead_keeps_earlier_data_and_later_rows,
        cell_less_thead_leaves_first_all_th_body_row_promotable,
        widest_data_row_sets_header_and_final_row_width,
        empty_th_occupies_a_header_cell_and_next_row_is_data,
    ]);
}

#[test]
fn thead_after_an_all_th_row_becomes_the_header_and_keeps_the_earlier_row() {
    assert_bodies(&[(
        "<table><tr><th>Early</th><th>Row</th></tr>\
         <thead><tr><th>Name</th><th>Age</th></tr></thead>\
         <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
        "| Name | Age |\n| --- | --- |\n| Early | Row |\n| Alice | 30 |",
    )]);
}

#[test]
fn second_thead_row_stays_a_data_row_under_the_first_thead_header() {
    assert_bodies(&[(
        "<table><thead><tr><th>First</th></tr></thead>\
         <tbody><tr><td>a</td></tr></tbody>\
         <thead><tr><th>Second</th></tr></thead>\
         <tbody><tr><td>b</td></tr></tbody></table>",
        "| First |\n| --- |\n| a |\n| Second |\n| b |",
    )]);
}

#[test]
fn thead_row_after_a_cell_less_thead_row_becomes_the_header() {
    assert_bodies(&[(
        "<table><thead><tr></tr><tr><th>Name</th><th>Age</th></tr></thead>\
         <tbody><tr><th>Bob</th><th>40</th></tr></tbody></table>",
        "| Name | Age |\n| --- | --- |\n| Bob | 40 |",
    )]);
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
        for (head, row, expected) in [
            (
                "<thead><tr><th>H</th></tr></thead>",
                cell.clone(),
                format!("| H |\n| --- |\n| {code} |"),
            ),
            (
                "",
                format!("{cell}<td>{neighbor}</td>"),
                format!("|  |  |\n| --- | --- |\n| {code} | {neighbor} |"),
            ),
        ] {
            let html = format!("<table>{head}<tbody><tr>{row}</tr></tbody></table>");
            assert_bodies(&[(&html, &expected)]);
        }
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
