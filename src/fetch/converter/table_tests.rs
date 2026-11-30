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
    assert_bodies(&[
        // [T-FC023] [T-FC062] Explicit column headers and their separator.
        (
            "<table><thead><tr><th>Name</th><th>Age</th></tr></thead>\
             <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
            COLUMNS,
        ),
        // [T-FC060] [T-FC067] Mixed row headers keep an empty column header.
        (
            "<table><tbody><tr><th>Name</th><td>Alice</td></tr>\
             <tr><th>Age</th><td>30</td></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| Name | Alice |\n| Age | 30 |",
        ),
        // [T-FC061] Column widths do not add padding.
        (
            "<table><thead><tr><th>Name</th><th>City</th></tr></thead>\
             <tbody><tr><td>Al</td><td>Springfield</td></tr></tbody></table>",
            "| Name | City |\n| --- | --- |\n| Al | Springfield |",
        ),
        // [T-FC063] A nonbreaking space remains inside the cell.
        (
            "<table><thead><tr><th>Name</th><th>Value</th></tr></thead>\
             <tbody><tr><td>A\u{00A0}B</td><td>x</td></tr></tbody></table>",
            "| Name | Value |\n| --- | --- |\n| A\u{00A0}B | x |",
        ),
        // [T-FC064] The first thead row can contain a data cell.
        (
            "<table><thead><tr><th>Name</th><td>Alice</td></tr></thead>\
             <tbody><tr><td>Bob</td><td>30</td></tr></tbody></table>",
            "| Name | Alice |\n| --- | --- |\n| Bob | 30 |",
        ),
        // [T-FC065] An all-th row after the first data row stays in the body.
        (
            "<table><tbody><tr><td>Alice</td><td>30</td></tr>\
             <tr><th>Bob</th><th>40</th></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| Alice | 30 |\n| Bob | 40 |",
        ),
        // [T-FC066] Later thead rows precede the tbody rows.
        (
            "<table><thead><tr><th>Name</th><th>Age</th></tr>\
             <tr><th>Category A</th><th>Category B</th></tr></thead>\
             <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
            "| Name | Age |\n| --- | --- |\n| Category A | Category B |\n| Alice | 30 |",
        ),
        // [T-FC069] The first all-th body row supplies column headers.
        (
            "<table><tbody><tr><th>Name</th><th>Age</th></tr>\
             <tr><td>Alice</td><td>30</td></tr></tbody></table>",
            COLUMNS,
        ),
        // [T-FC071] A rowless table preserves its caption.
        (CAPTION_ONLY, "Empty"),
        // [T-FC072] Newlines between tr and its children do not split rows.
        (
            "<table>\n  <tr>\n    <th>Name</th>\n    <th>Age</th>\n  </tr>\n\
             \n  <tr>\n    <td>Alice</td>\n    <td>30</td>\n  </tr>\n</table>",
            COLUMNS,
        ),
        // [T-FC082] The caption sits immediately above the header.
        (
            "<table><caption>Cap</caption><thead><tr><th>A</th><th>B</th></tr></thead>\
             <tbody><tr><td>1</td><td>2</td></tr></tbody></table>",
            "Cap\n| A | B |\n| --- | --- |\n| 1 | 2 |",
        ),
    ]);
}

#[test]
fn table_row_groups_preserve_headers_body_order_and_column_count() {
    assert_bodies(&[
        // A late explicit header keeps both the preceding data and the later rows.
        (
            "<table><tr><td>D</td></tr>\
             <thead><tr><th>A</th><td>B</td></tr><tr><th>second</th></tr></thead>\
             <tfoot><tr><th>F</th></tr></tfoot></table>",
            "| A | B |\n| --- | --- |\n| D |  |\n| second |  |\n| F |  |",
        ),
        // A thead with no tr leaves the first all-th body row eligible for promotion.
        (
            "<table><thead></thead><tbody><tr><th>C</th></tr></tbody>\
             <tr><td>D</td></tr></table>",
            "| C |\n| --- |\n| D |",
        ),
        // The widest data row determines the width of the header and the final row.
        (
            "<table><thead><tr><td>explicit</td></tr></thead>\
             <tbody><tr><td>a</td><td>b</td><td>c</td></tr></tbody>\
             <tr><td>D</td></tr></table>",
            "| explicit |  |  |\n| --- | --- | --- |\n| a | b | c |\n| D |  |  |",
        ),
        // An empty th still occupies a header cell. The next row is data.
        (
            "<table><thead><tr><th></th></tr><tr><th>Name</th></tr></thead></table>",
            "|  |\n| --- |\n| Name |",
        ),
    ]);
}

/// [T-FC115] A late thead promotes its header and preserves the earlier all-th row.
#[test]
fn thead_after_an_all_th_row_becomes_the_header_and_keeps_the_earlier_row() {
    assert_bodies(&[(
        "<table><tr><th>Early</th><th>Row</th></tr>\
         <thead><tr><th>Name</th><th>Age</th></tr></thead>\
         <tbody><tr><td>Alice</td><td>30</td></tr></tbody></table>",
        "| Name | Age |\n| --- | --- |\n| Early | Row |\n| Alice | 30 |",
    )]);
}

/// [T-FC116] Later thead rows stay in document order among the data rows.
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

/// [T-FC117] The first thead row with cells supplies the header.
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
    assert_bodies(&[
        // [T-FC025] Code lines stay in one cell.
        (
            "<table><thead><tr><th>H</th></tr></thead><tbody><tr><td>\
             <pre><code>line1\nline2</code></pre></td></tr></tbody></table>",
            "| H |\n| --- |\n| `line1 line2` |",
        ),
        // [T-FC078] Preformatted code uses an inline delimiter.
        (
            "<table><thead><tr><th>H</th></tr></thead><tbody><tr><td>\
             <pre><code>let x = 1;</code></pre></td></tr></tbody></table>",
            "| H |\n| --- |\n| `let x = 1;` |",
        ),
        // [T-FC079] The delimiter is longer than the backtick run in the content.
        (
            "<table><thead><tr><th>H</th></tr></thead><tbody><tr><td>\
             <pre><code>a ``` b</code></pre></td></tr></tbody></table>",
            "| H |\n| --- |\n| ````a ``` b```` |",
        ),
        // [T-FC080] Edge backticks need padding inside the delimiter.
        (
            "<table><thead><tr><th>H</th></tr></thead><tbody><tr><td>\
             <pre><code>`code`</code></pre></td></tr></tbody></table>",
            "| H |\n| --- |\n| `` `code` `` |",
        ),
        // [T-FC093] A bare pre folds its newline into a space.
        (
            "<table><tbody><tr><td><pre>x\ny</pre></td><td>b</td></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| `x y` | b |",
        ),
        // [T-FC094] Content on both sides of the code child survives.
        (
            "<table><tbody><tr><td><pre>prefix<code>x</code>suffix</pre></td>\
             <td>b</td></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| `prefixxsuffix` | b |",
        ),
        // [T-FC095] Script text stays out of the cell.
        (
            "<table><tbody><tr><td><pre><code>visible\
             <script>hidden()</script></code></pre></td><td>b</td></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| `visible` | b |",
        ),
        // [T-FC096] A br separates the words.
        (
            "<table><tbody><tr><td><pre><code>a<br>b</code></pre></td>\
             <td>c</td></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| `a b` | c |",
        ),
        // [T-FC098] A literal pipe stays inside the code span.
        (PIPE_IN_CODE, "|  |  |\n| --- | --- |\n| `a \\| b` | x |"),
        // [T-FC099] A trailing literal backslash stays inside the code span.
        (
            "<table><tbody><tr><td><pre><code>a\\</code></pre></td><td>second</td></tr></tbody></table>",
            "|  |  |\n| --- | --- |\n| `a\\` | second |",
        ),
    ]);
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
