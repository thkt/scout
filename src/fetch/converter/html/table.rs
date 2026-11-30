//! Positional table rendering, including mixed header/data cells and code spans.

use super::{block, children, render as render_node, tag, trim};
use dom_query::NodeRef;

pub(super) fn render(table: NodeRef<'_>) -> String {
    let mut captions = Vec::new();
    let mut sourced = Vec::new();
    for child in table.children_it(false) {
        match tag(child).as_str() {
            "caption" => captions.push(trim(&children(child, false)).to_owned()),
            section @ ("thead" | "tbody" | "tfoot") => {
                let in_thead = section == "thead";
                for row in child.children_it(false).filter(|node| tag(*node) == "tr") {
                    push_row(row, in_thead, &mut sourced);
                }
            }
            "tr" => push_row(child, false, &mut sourced),
            _ => {}
        }
    }
    let header_index = sourced
        .iter()
        .position(|row| row.in_thead)
        .or_else(|| sourced.first().filter(|row| row.all_headers).map(|_| 0));
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    for (index, row) in sourced.into_iter().enumerate() {
        if Some(index) == header_index {
            headers = row.values;
        } else {
            rows.push(row.values);
        }
    }
    let width = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if width == 0 {
        return block(trim(&children(table, false)));
    }
    let mut out = String::new();
    for caption in captions {
        out.push_str(&caption);
        out.push('\n');
    }
    out.push_str(&format_row(&headers, width));
    out.push('|');
    for _ in 0..width {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in rows {
        out.push_str(&format_row(&row, width));
    }
    block(out.trim_end_matches('\n'))
}

struct SourcedRow {
    values: Vec<String>,
    in_thead: bool,
    all_headers: bool,
}

fn push_row(row: NodeRef<'_>, in_thead: bool, sourced: &mut Vec<SourcedRow>) {
    let values = cells(row);
    if values.is_empty() {
        return;
    }
    let all_headers = row
        .children_it(false)
        .filter(|node| matches!(tag(*node).as_str(), "th" | "td"))
        .all(|node| tag(node) == "th");
    sourced.push(SourcedRow {
        values,
        in_thead,
        all_headers,
    });
}

fn cells(row: NodeRef<'_>) -> Vec<String> {
    row.children_it(false)
        .filter(|cell| matches!(tag(*cell).as_str(), "th" | "td"))
        .map(|cell| {
            let content = render_node(cell, false)
                .replace('\n', " ")
                .replace('\r', "")
                .replace('|', "\\|");
            trim(&content).to_owned()
        })
        .collect()
}

fn format_row(values: &[String], width: usize) -> String {
    let mut out = String::from("|");
    for index in 0..width {
        out.push(' ');
        out.push_str(values.get(index).map(String::as_str).unwrap_or(""));
        out.push_str(" |");
    }
    out.push('\n');
    out
}
