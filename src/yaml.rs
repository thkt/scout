use std::borrow::Cow;
use std::fmt::Write;

use crate::markdown::{ReportFences, track_fence, truncate_with_note};
use crate::search::engine::MAX_PAGE_BYTES;

pub(crate) fn neutralize_yaml_markers(body: &str) -> String {
    rewrite_markers(body, |_, _| true)
}

fn marker_lines(body: &str) -> impl Iterator<Item = (usize, &str)> {
    // For CRLF the LF chunk has an empty line. It cannot open or close a fence.
    let mut offset = 0;
    body.split_inclusive(['\r', '\n']).map(move |chunk| {
        let start = offset;
        offset += chunk.len();
        (start, chunk.trim_end_matches(['\r', '\n']))
    })
}

fn rewrite_markers(body: &str, mut rewrite: impl FnMut(usize, &str) -> bool) -> String {
    let mut out = String::with_capacity(body.len());
    let mut copied = 0;
    for (offset, line) in marker_lines(body) {
        if !rewrite(offset, line) {
            continue;
        }
        let suffix = line
            .strip_prefix("---")
            .or_else(|| line.strip_prefix("..."));
        let width = match suffix {
            Some(rest) if rest.trim_start_matches([' ', '\t']).is_empty() => line.len(),
            Some(rest) if rest.starts_with([' ', '\t']) => 3,
            _ => continue,
        };
        out.push_str(&body[copied..offset]);
        out.push_str("***");
        copied = offset + width;
    }
    out.push_str(&body[copied..]);
    out
}

pub(crate) fn neutralize_yaml_markers_outside_fences(body: &str) -> String {
    let mut fence = None;
    let out = rewrite_markers(body, |offset, line| !track_fence(&mut fence, offset, line));
    if fence.is_some() {
        return neutralize_yaml_markers(body);
    }
    out
}

fn conservative_dangling_start(body: &str) -> Option<usize> {
    let mut fence = None;
    for (offset, line) in marker_lines(body) {
        track_fence(&mut fence, offset, line);
    }
    fence.map(|(start, _, _)| start)
}

#[derive(Clone, Copy)]
pub(crate) enum ReportBody {
    Fetched,
    Readme,
}

pub(crate) fn finish_report_body(body: &str, kind: ReportBody) -> Cow<'_, str> {
    let fences = ReportFences::observe(body);
    let conservative = conservative_dangling_start(body);
    let fetched = matches!(kind, ReportBody::Fetched);
    let rewrite_from = conservative
        .map(|start| if fetched { start } else { 0 })
        .into_iter()
        .chain(fences.dangling.map(|(start, _, _)| start))
        .min();
    let mut body = Cow::Borrowed(body);
    if fetched {
        body = fences.normalize_closing_tabs(body);
        if rewrite_from.is_none() {
            return body;
        }
    }
    let mut fence = None;
    let mut out = rewrite_markers(&body, |offset, line| {
        rewrite_from.is_some_and(|start| offset >= start)
            || (!fetched && !track_fence(&mut fence, offset, line))
    });
    fences.close_dangling(&mut out);
    Cow::Owned(out)
}

pub(crate) fn truncate_and_reneutralize(s: Cow<'_, str>, max_bytes: usize) -> Cow<'_, str> {
    let mut truncated = match truncate_with_note(&s, max_bytes) {
        Cow::Borrowed(_) => return s,
        Cow::Owned(truncated) => truncated,
    };
    if let Some(start) = conservative_dangling_start(&truncated) {
        let suffix = neutralize_yaml_markers(&truncated[start..]);
        truncated.replace_range(start.., &suffix);
    }
    Cow::Owned(truncated)
}

const MAX_FIELD_BYTES: usize = MAX_PAGE_BYTES / 10;
const FRONTMATTER_FIELDS: usize = 3;
const MAX_ESCAPED_FIELD_BYTES: usize = 2 * MAX_FIELD_BYTES;
const _: () =
    assert!(FRONTMATTER_FIELDS * (MAX_ESCAPED_FIELD_BYTES + '…'.len_utf8()) < MAX_PAGE_BYTES);

pub(crate) fn write_yaml_str(out: &mut String, key: &str, value: &str) {
    write_yaml_field(out, key, value, MAX_FIELD_BYTES, MAX_ESCAPED_FIELD_BYTES);
}

pub(crate) fn write_yaml_str_whole(out: &mut String, key: &str, value: &str) {
    write_yaml_field(out, key, value, value.len(), usize::MAX);
}

fn write_yaml_field(out: &mut String, key: &str, value: &str, limit: usize, escaped_limit: usize) {
    let prefix = &value[..value.floor_char_boundary(limit)];
    let mut truncated = prefix.len() < value.len();
    let _ = write!(out, "{key}: \"");
    let start = out.len();
    for c in prefix.chars() {
        let before = out.len();
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => {}
            c if c.is_control() => {
                let _ = write!(out, "\\x{:02X}", u32::from(c));
            }
            '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}' => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            _ => out.push(c),
        }
        if out.len() - start > escaped_limit {
            out.truncate(before);
            truncated = true;
            break;
        }
    }
    if truncated {
        out.push('…');
    }
    out.push_str("\"\n");
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn marker_edits_copy_original_gaps_and_visit_every_chunk() {
        let lines = [
            ("猫", "猫"),
            ("---", "***"),
            ("... \t", "***"),
            ("---  犬\t", "***  犬\t"),
            ("...\t猫", "***\t猫"),
            ("---犬", "---犬"),
            ("...\u{a0}", "...\u{a0}"),
            ("", ""),
        ];
        for (first, replacement) in lines {
            for (last, _) in lines {
                for ending in ["\n", "\r", "\r\n"] {
                    let body = format!("{first}{ending}{last}");
                    let mut visited = Vec::new();
                    let out = rewrite_markers(&body, |offset, line| {
                        visited.push((offset, line.to_owned()));
                        offset == 0
                    });
                    assert_eq!(out, format!("{replacement}{ending}{last}"));
                    let mut expected = vec![(0, first.to_owned())];
                    if ending == "\r\n" {
                        expected.push((first.len() + 1, String::new()));
                    }
                    if !last.is_empty() {
                        expected.push((first.len() + ending.len(), last.to_owned()));
                    }
                    assert_eq!(visited, expected);
                }
            }
        }
    }

    #[test]
    fn open_fence_location_is_the_line_start_in_original_bytes() {
        for newline in ["\r", "\n", "\r\n"] {
            let before = ["猫", "```", "---", "```", ""].join(newline);
            let body = format!("{before}  ~~~~{newline}~~~{newline}...");
            assert_eq!(conservative_dangling_start(&body), Some(before.len()));
            let closed = format!("{body}{newline}  ~~~~");
            assert_eq!(conservative_dangling_start(&closed), None);
        }
    }

    #[test]
    fn truncation_borrows_uncut_neutralized_body() {
        let body = "---\n---\n\n```yaml\n***\nbody\n\n";
        let output = truncate_and_reneutralize(body.into(), body.len());
        assert_matches!(output, Cow::Borrowed(_));
        assert_eq!(output, body);
        let owned = body.to_owned();
        let pointer = owned.as_ptr();
        let output = truncate_and_reneutralize(Cow::Owned(owned), body.len());
        assert_matches!(output, Cow::Owned(_));
        assert_eq!(output.as_ptr(), pointer);
        assert_eq!(output, body);
    }

    #[test]
    fn truncation_bytes_are_independent_of_input_ownership() {
        for body in ["", "猫\r\nA", "~~~\n---\n猫\n~~~\nend", "text\r... value\n"] {
            for cap in 0..=body.len() + 1 {
                let borrowed = truncate_and_reneutralize(Cow::Borrowed(body), cap);
                let owned = truncate_and_reneutralize(Cow::Owned(body.to_owned()), cap);
                assert_eq!(borrowed, owned, "{cap} bytes from {body:?}");
                assert_eq!(matches!(borrowed, Cow::Borrowed(_)), body.len() <= cap);
            }
        }
    }

    #[test]
    fn truncation_rewrites_only_from_the_last_unclosed_fence() {
        let kept = "猫\n~~~\n---\n~~~\n````\n```\n... \t\n";
        let body = format!("{kept}discard");
        let expected = format!(
            "猫\n~~~\n---\n~~~\n````\n```\n***\n\n\n(truncated: showing {} / {} bytes)",
            kept.len(),
            body.len()
        );
        assert_eq!(
            truncate_and_reneutralize(body.as_str().into(), kept.len()),
            expected
        );
    }

    #[test]
    fn quoted_fields_escape_once_and_append_to_the_destination() {
        let mut fields = String::from("---\n");
        write_yaml_str_whole(&mut fields, "whole", "猫\\\"\n\r\t\0犬");
        write_yaml_str(&mut fields, "short", "plain");
        assert_eq!(
            fields,
            "---\nwhole: \"猫\\\\\\\"\\n\\r\\t犬\"\nshort: \"plain\"\n"
        );
    }

    #[test]
    fn quoted_fields_escape_yaml_controls_and_line_separators() {
        let mut line = String::new();
        write_yaml_str_whole(
            &mut line,
            "value",
            "\u{1}\u{c}\u{1f}\u{7f}\u{80}\u{85}\u{9f}\u{a0}\u{2028}\u{2029}\u{fffe}\u{ffff}猫",
        );
        assert_eq!(
            line,
            "value: \"\\x01\\x0C\\x1F\\x7F\\x80\\x85\\x9F\u{a0}\\u2028\\u2029\\uFFFE\\uFFFF猫\"\n"
        );
    }

    #[test]
    fn discarded_nuls_count_toward_the_source_budget() {
        for (count, expected) in [(MAX_FIELD_BYTES, ""), (MAX_FIELD_BYTES + 1, "…")] {
            let value = "\0".repeat(count);
            let mut field = String::new();
            write_yaml_str(&mut field, "field", &value);
            assert_eq!(field, format!("field: \"{expected}\"\n"));
        }
    }

    #[test]
    fn encoded_cap_keeps_only_complete_escapes_and_whole_fields_keep_the_tail() {
        let prefix = "\u{1}".repeat(MAX_ESCAPED_FIELD_BYTES / 4);
        let escapes = "\\x01".repeat(MAX_ESCAPED_FIELD_BYTES / 4);
        let mut fields = String::new();
        write_yaml_str(&mut fields, "exact", &prefix);
        let over = format!("{prefix}x");
        write_yaml_str(&mut fields, "cut", &over);
        write_yaml_str_whole(&mut fields, "whole", &over);
        assert_eq!(
            fields,
            format!("exact: \"{escapes}\"\ncut: \"{escapes}…\"\nwhole: \"{escapes}x\"\n")
        );

        // Three bytes remain when a four-byte escape is encountered.
        let value = format!("x{prefix}");
        let mut field = String::new();
        write_yaml_str(&mut field, "cut", &value);
        assert_eq!(field, format!("cut: \"x{}…\"\n", &escapes[4..]));
    }

    #[test]
    fn neutralize_yaml_markers_rewrites_bare_doc_markers() {
        assert_eq!(
            neutralize_yaml_markers("before\n---\nmiddle\n...\nafter"),
            "before\n***\nmiddle\n***\nafter"
        );
        assert_eq!(neutralize_yaml_markers("---  "), "***");
        assert_eq!(neutralize_yaml_markers("...\r"), "***\r");
    }

    #[test]
    fn neutralize_yaml_markers_preserves_non_markers() {
        assert_eq!(neutralize_yaml_markers("  ---"), "  ---");
        assert_eq!(neutralize_yaml_markers("a --- b"), "a --- b");
        assert_eq!(neutralize_yaml_markers("----"), "----");
        assert_eq!(neutralize_yaml_markers("...foo"), "...foo");
        assert_eq!(neutralize_yaml_markers("plain"), "plain");
    }

    #[test]
    fn neutralize_yaml_markers_rewrites_marker_with_content() {
        assert_eq!(neutralize_yaml_markers("--- evil: true"), "*** evil: true");
        assert_eq!(neutralize_yaml_markers("--- #x"), "*** #x");
        assert_eq!(neutralize_yaml_markers("---\tfoo"), "***\tfoo");
        assert_eq!(neutralize_yaml_markers("... bar"), "*** bar");
    }

    #[test]
    fn yaml_marker_after_unclosed_fence_is_still_rewritten() {
        assert_eq!(
            neutralize_yaml_markers_outside_fences("```yaml\n---\nfoo"),
            "```yaml\n***\nfoo"
        );
        assert_eq!(
            neutralize_yaml_markers_outside_fences(
                "```\n---\n...\n```\n--- outside\n```` ``` ```` before marker\n... tail"
            ),
            "```\n***\n***\n```\n*** outside\n```` ``` ```` before marker\n*** tail"
        );
    }

    #[test]
    fn dangling_fence_changes_a_marker_in_an_earlier_closed_block() {
        for eol in ["\n", "\r\n", "\r"] {
            let lines = ["---  ", "雪", "```", "...\t", "```", "--- keep", "~~~"];
            let expected = ["***", "雪", "```", "***", "```", "*** keep", "~~~"];
            assert_eq!(
                neutralize_yaml_markers_outside_fences(&lines.join(eol)),
                expected.join(eol)
            );
        }
    }

    #[test]
    fn yaml_marker_inside_closed_fence_is_preserved() {
        assert_eq!(
            neutralize_yaml_markers_outside_fences("```\n---\n```\n...\nafter"),
            "```\n---\n```\n***\nafter"
        );
    }

    #[test]
    fn yaml_marker_outside_fence_is_rewritten() {
        assert_eq!(
            neutralize_yaml_markers_outside_fences("---\n```\ncode\n```\n..."),
            "***\n```\ncode\n```\n***"
        );
    }

    #[test]
    fn three_backtick_line_inside_four_backtick_fence_does_not_close_it() {
        assert_eq!(
            neutralize_yaml_markers_outside_fences("````\n```\n---\n````\n..."),
            "````\n```\n---\n````\n***"
        );
    }

    #[test]
    fn field_cap_applies_before_escaping_at_utf8_boundaries() {
        let prefix = "\\".repeat(MAX_FIELD_BYTES - 2);
        for (tail, expected_tail) in [("é", "é"), ("éx", "é…"), ("猫", "…")] {
            let value = format!("{prefix}{tail}");
            let mut fields = String::new();
            write_yaml_str(&mut fields, "title", &value);
            write_yaml_str_whole(&mut fields, "whole", &value);
            let escaped = "\\\\".repeat(MAX_FIELD_BYTES - 2);
            assert_eq!(
                fields,
                format!("title: \"{escaped}{expected_tail}\"\nwhole: \"{escaped}{tail}\"\n")
            );
        }
    }

    #[test]
    fn truncated_all_escapable_value_still_closes_the_quote() {
        let long_backslashes = "\\".repeat(10_000);
        let mut fields = String::new();
        write_yaml_str(&mut fields, "title", &long_backslashes);
        let title_line = fields.lines().next().expect("title line");

        assert!(
            title_line.starts_with("title: \""),
            "title line must open its quoted scalar: {title_line}"
        );
        assert!(
            title_line.ends_with('"'),
            "title line must close its quoted scalar, not trail off unterminated: {title_line}"
        );
        let before_closing_quote = &title_line[..title_line.len() - 1];
        let trailing_backslashes = before_closing_quote
            .chars()
            .rev()
            .take_while(|&c| c == '\\')
            .count();
        assert!(
            trailing_backslashes % 2 == 0,
            "an odd run of backslashes right before the closing quote would escape it: {title_line}"
        );
        assert!(
            fields.len() < long_backslashes.len(),
            "an all-backslash title over the cap must be truncated"
        );
    }

    #[test]
    fn value_within_the_cap_is_not_truncated_and_carries_no_ellipsis() {
        let title = "A plain title well under any byte cap";
        let mut fields = String::new();
        write_yaml_str(&mut fields, "title", title);
        assert_eq!(fields, format!("title: \"{title}\"\n"));
    }
}
