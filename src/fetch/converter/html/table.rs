use dom_query::{NodeRef, Selection};
use std::iter::repeat;

use super::{block, children, trim};
use crate::markdown::fenced;

fn cells(row: NodeRef<'_>) -> impl Iterator<Item = NodeRef<'_>> {
    row.children_it(false)
        .filter(|cell| cell.has_name("th") || cell.has_name("td"))
}

const WITH_SPANS: &str = "table:has(:is(td, th):is([rowspan], [colspan]))";

pub(super) fn prepare(content: NodeRef<'_>) {
    for table in Selection::from(content).select(WITH_SPANS).nodes() {
        let nodes = table.descendants_it().collect::<Vec<_>>();
        table.remove_all_attrs();
        for node in nodes {
            if node.is_comment()
                || node.has_name("input")
                || node
                    .qual_name_ref()
                    .as_deref()
                    .is_some_and(super::suppressed)
            {
                node.remove_from_parent();
            } else if node.is_element() {
                node.retain_attrs(&[
                    "rowspan", "colspan", "scope", "headers", "id", "href", "src", "alt", "title",
                ]);
            }
        }
    }
}

pub(super) fn render(table: NodeRef<'_>) -> String {
    if table.is(WITH_SPANS) {
        return block(&fenced(&table.html(), "html").to_string());
    }
    let mut output = String::new();
    let mut rows = Vec::new();
    let mut width = 0;
    let mut header = None;
    let mut add_row = |row, in_head| {
        let count = cells(row).count();
        if count > 0 {
            if in_head && header.is_none() {
                header = Some(row);
            } else {
                rows.push(row);
            }
            width = width.max(count);
        }
    };
    for group in table.children_it(false) {
        let Some(name) = group.qual_name_ref() else {
            continue;
        };
        match name.local.as_ref() {
            "caption" => {
                output.push_str(trim(&children(group)));
                output.push('\n');
            }
            kind @ ("thead" | "tbody" | "tfoot") => {
                for row in group.children_it(false).filter(|node| node.has_name("tr")) {
                    add_row(row, kind == "thead");
                }
            }
            "tr" => add_row(group, false),
            _ => {}
        }
    }
    if width == 0 {
        return block(trim(&children(table)));
    }
    let mut rows = rows.into_iter().peekable();
    let header = header.or_else(|| rows.next_if(|row| cells(*row).all(|cell| cell.has_name("th"))));
    let values = |row| cells(row).map(|cell| children(cell));
    write_row(&mut output, header.into_iter().flat_map(values), width);
    write_row(&mut output, repeat("---"), width);
    for row in rows {
        write_row(&mut output, values(row), width);
    }
    block(output.trim_end_matches('\n'))
}

fn write_row(output: &mut String, mut cells: impl Iterator<Item = impl AsRef<str>>, width: usize) {
    output.push('|');
    for _ in 0..width {
        output.push(' ');
        if let Some(value) = cells.next() {
            for ch in trim(value.as_ref()).chars() {
                match ch {
                    '\r' => {}
                    '\n' => output.push(' '),
                    '|' => output.push_str("\\|"),
                    _ => output.push(ch),
                }
            }
        }
        output.push_str(" |");
    }
    output.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::words_over;

    #[test]
    fn cell_output_matches_replace_then_trim() {
        let alphabet = ['\r', '\n', '\t', ' ', '\\', '|', '雪', '\u{a0}'];
        for cell in words_over(alphabet, 3) {
            let old = cell
                .replace('\n', " ")
                .replace('\r', "")
                .replace('|', "\\|");
            let mut output = String::new();
            write_row(&mut output, [cell].into_iter(), 2);
            assert_eq!(output, format!("| {} |  |\n", trim(&old)));
        }
    }
}
