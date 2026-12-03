use super::{block, children, render as render_node, trim};
use dom_query::NodeRef;
use std::iter::repeat;

pub(super) fn render(table: NodeRef<'_>) -> String {
    let mut output = String::new();
    let mut rows = Vec::new();
    let mut first_thead = None;
    let mut first_row_all_th = false;
    let mut add_row = |row: NodeRef<'_>, in_thead: bool| {
        let mut values = Vec::new();
        let mut all_th = true;
        for cell in row.children_it(false) {
            let Some(name) = cell.qual_name_ref() else {
                continue;
            };
            match name.local.as_ref() {
                "th" => {}
                "td" => all_th = false,
                _ => continue,
            }
            let value = render_node(cell, false)
                .replace('\n', " ")
                .replace('\r', "")
                .replace('|', "\\|");
            values.push(trim(&value).to_owned());
        }
        if values.is_empty() {
            return;
        }
        if rows.is_empty() {
            first_row_all_th = all_th;
        }
        if in_thead {
            first_thead.get_or_insert(rows.len());
        }
        rows.push(values);
    };
    for group in table.children_it(false) {
        let Some(name) = group.qual_name_ref() else {
            continue;
        };
        match name.local.as_ref() {
            "caption" => {
                output.push_str(trim(&children(group, false)));
                output.push('\n');
            }
            section @ ("thead" | "tbody" | "tfoot") => {
                let rows = group.children_it(false).filter(|node| node.has_name("tr"));
                for row in rows {
                    add_row(row, section == "thead");
                }
            }
            "tr" => add_row(group, false),
            _ => {}
        }
    }
    let header = first_thead
        .or(first_row_all_th.then_some(0))
        .map_or_default(|index| rows.remove(index));
    let width = rows.iter().map(Vec::len).fold(header.len(), usize::max);
    if width == 0 {
        return block(trim(&children(table, false)));
    }
    write_row(&mut output, header.iter().map(String::as_str), width);
    write_row(&mut output, repeat("---"), width);
    for row in rows {
        write_row(&mut output, row.iter().map(String::as_str), width);
    }
    block(output.trim_end_matches('\n'))
}

fn write_row<'a>(output: &mut String, cells: impl Iterator<Item = &'a str>, width: usize) {
    output.push('|');
    for cell in cells.chain(repeat("")).take(width) {
        output.push(' ');
        output.push_str(cell);
        output.push_str(" |");
    }
    output.push('\n');
}
