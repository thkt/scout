use dom_query::NodeRef;
use std::iter::repeat;

use super::{block, children, trim};

fn cells(row: NodeRef<'_>) -> impl Iterator<Item = NodeRef<'_>> {
    row.children_it(false)
        .filter(|cell| cell.has_name("th") || cell.has_name("td"))
}

pub(super) fn render(table: NodeRef<'_>) -> String {
    let mut output = String::new();
    let mut rows = Vec::new();
    let mut width = 0;
    let mut add_row = |row| {
        let count = cells(row).count();
        if count > 0 {
            rows.push(row);
            width = width.max(count);
        }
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
            "thead" | "tbody" | "tfoot" => {
                group
                    .children_it(false)
                    .filter(|node| node.has_name("tr"))
                    .for_each(&mut add_row);
            }
            "tr" => add_row(group),
            _ => {}
        }
    }
    let Some(&first) = rows.first() else {
        return block(trim(&children(table, false)));
    };
    let header = rows
        .iter()
        .position(|row| row.parent().is_some_and(|p| p.has_name("thead")))
        .or_else(|| cells(first).all(|cell| cell.has_name("th")).then_some(0))
        .map(|i| rows.remove(i));
    let values = |row| cells(row).map(|cell| children(cell, false));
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

    #[test]
    fn cell_output_matches_replace_then_trim() {
        let alphabet = ["\r", "\n", "\t", " ", "\\", "|", "雪", "\u{a0}"];
        for a in alphabet {
            for b in alphabet {
                for c in alphabet {
                    let cell = format!("{a}{b}{c}");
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
    }
}
