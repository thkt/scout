use std::borrow::Cow;
use std::fmt::Write;
use std::iter::repeat_n;

use crate::markdown::{dangling_report_fence, track_fence, truncate_with_note};
use crate::search::engine::MAX_PAGE_BYTES;

pub(crate) fn neutralize_yaml_markers(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for (i, line) in body.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        append_marker_rewritten(&mut out, line);
    }
    out
}

fn append_marker_rewritten(out: &mut String, line: &str) {
    match yaml_marker_rest(line) {
        Some(rest) if rest.trim_matches([' ', '\t', '\r']).is_empty() => out.push_str("***"),
        Some(rest) => {
            out.push_str("***");
            out.push_str(rest);
        }
        None => out.push_str(line),
    }
}

pub(crate) fn neutralize_yaml_markers_outside_fences(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fence: Option<(char, usize)> = None;
    for (i, line) in body.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if track_fence(&mut fence, line) {
            out.push_str(line);
        } else {
            append_marker_rewritten(&mut out, line);
        }
    }
    if fence.is_some() {
        return neutralize_yaml_markers(body);
    }
    out
}

pub(crate) fn reneutralize_dangling_fence(truncated: &str) -> Cow<'_, str> {
    let dangling_start = conservative_dangling_start(truncated);
    match dangling_start {
        Some(start) => {
            let mut out = String::with_capacity(truncated.len());
            out.push_str(&truncated[..start]);
            out.push_str(&neutralize_yaml_markers(&truncated[start..]));
            Cow::Owned(out)
        }
        None => Cow::Borrowed(truncated),
    }
}

fn conservative_dangling_start(truncated: &str) -> Option<usize> {
    let mut fence: Option<(char, usize)> = None;
    let mut dangling_start: Option<usize> = None;
    let mut offset = 0usize;
    for line in truncated.split('\n') {
        let was_open = fence.is_some();
        track_fence(&mut fence, line);
        match (was_open, fence.is_some()) {
            (false, true) => dangling_start = Some(offset),
            (true, false) => dangling_start = None,
            _ => {}
        }
        offset += line.len() + 1;
    }
    dangling_start
}

#[derive(Clone, Copy)]
pub(crate) enum ReportBody {
    Fetched,
    Readme,
}

pub(crate) fn finish_report_body(body: &str, kind: ReportBody) -> Cow<'_, str> {
    let actual = dangling_report_fence(body);
    let conservative = conservative_dangling_start(body);
    let fetched = matches!(kind, ReportBody::Fetched);
    let rewrite_from = match (conservative, actual) {
        (Some(_), _) if !fetched => Some(0),
        (Some(start), Some((actual_start, _, _))) => Some(start.min(actual_start)),
        (Some(start), None) => Some(start),
        (None, Some((start, _, _))) => Some(start),
        (None, None) => None,
    };
    if fetched && rewrite_from.is_none() {
        return Cow::Borrowed(body);
    }
    let mut out = String::with_capacity(body.len() + 8);
    let mut fence = None;
    let mut offset = 0;
    for (i, line) in body.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if rewrite_from.is_some_and(|start| offset >= start)
            || (!fetched && !track_fence(&mut fence, line))
        {
            append_marker_rewritten(&mut out, line);
        } else {
            out.push_str(line);
        }
        offset += line.len() + 1;
    }
    if let Some((_, marker, width)) = actual {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.extend(repeat_n(marker, width));
    }
    Cow::Owned(out)
}

pub(crate) fn truncate_and_reneutralize(s: &str, max_bytes: usize) -> Cow<'_, str> {
    let truncated = match truncate_with_note(s, max_bytes) {
        unchanged @ Cow::Borrowed(_) => return unchanged,
        Cow::Owned(truncated) => truncated,
    };
    match reneutralize_dangling_fence(&truncated) {
        Cow::Borrowed(_) => Cow::Owned(truncated),
        Cow::Owned(rewritten) => Cow::Owned(rewritten),
    }
}

fn yaml_marker_rest(line: &str) -> Option<&str> {
    let token = line
        .strip_prefix("---")
        .or_else(|| line.strip_prefix("..."))?;
    (token.is_empty() || token.starts_with([' ', '\t', '\r'])).then_some(token)
}

const MAX_FIELD_BYTES: usize = MAX_PAGE_BYTES / 10;
const FRONTMATTER_FIELDS: usize = 3;
const WORST_CASE_ESCAPE_GROWTH: usize = 2;
const _: () =
    assert!(FRONTMATTER_FIELDS * WORST_CASE_ESCAPE_GROWTH * MAX_FIELD_BYTES < MAX_PAGE_BYTES);

fn truncate_field(value: &str) -> Cow<'_, str> {
    if value.len() <= MAX_FIELD_BYTES {
        return Cow::Borrowed(value);
    }
    let boundary = value.floor_char_boundary(MAX_FIELD_BYTES);
    let mut out = value[..boundary].to_string();
    out.push('…');
    Cow::Owned(out)
}

pub(crate) fn write_yaml_str(out: &mut String, key: &str, value: &str) {
    write_yaml_str_whole(out, key, &truncate_field(value));
}

pub(crate) fn write_yaml_str_whole(out: &mut String, key: &str, value: &str) {
    let _ = writeln!(out, "{key}: \"{}\"", escape_yaml(value));
}

fn escape_yaml(s: &str) -> Cow<'_, str> {
    if !s
        .bytes()
        .any(|b| matches!(b, b'\\' | b'"' | b'\n' | b'\r' | b'\t' | b'\0'))
    {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => {}
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn truncation_borrows_uncut_neutralized_body() {
        let body = "---\n---\n\n```yaml\n***\nbody\n\n";
        let output = truncate_and_reneutralize(body, body.len());
        assert_matches!(output, Cow::Borrowed(_));
        assert_eq!(output, body);
    }

    #[test]
    fn escapes_yaml_special_chars() {
        assert_eq!(escape_yaml(r#"He said "hello""#), r#"He said \"hello\""#);
        assert_eq!(escape_yaml(r"back\slash"), r"back\\slash");
        assert_eq!(escape_yaml("line\nbreak"), "line\\nbreak");
        assert_eq!(escape_yaml("cr\rreturn"), "cr\\rreturn");
        assert_eq!(escape_yaml("tab\there"), "tab\\there");
        assert_eq!(escape_yaml("null\0byte"), "nullbyte");
    }

    #[test]
    fn escapes_combined_special_chars() {
        assert_eq!(
            escape_yaml("She said \"hi\"\nand left\\"),
            "She said \\\"hi\\\"\\nand left\\\\"
        );
    }

    #[test]
    fn escape_yaml_borrows_when_no_escape_needed() {
        assert_matches!(escape_yaml("plain title 2026"), Cow::Borrowed(_));
    }

    #[test]
    fn escape_yaml_passes_control_characters_through() {
        let with_esc = "title\u{1b}[31m";
        assert_matches!(
            escape_yaml(with_esc),
            Cow::Borrowed(_),
            "ESC is outside the escape scan, so the value is not copied"
        );
        assert_eq!(escape_yaml(with_esc), with_esc);
        assert_eq!(escape_yaml("bell\u{7}"), "bell\u{7}");
    }

    #[test]
    fn neutralize_yaml_markers_rewrites_bare_doc_markers() {
        assert_eq!(
            neutralize_yaml_markers("before\n---\nmiddle\n...\nafter"),
            "before\n***\nmiddle\n***\nafter"
        );
        assert_eq!(neutralize_yaml_markers("---  "), "***");
        assert_eq!(neutralize_yaml_markers("...\r"), "***");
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
    fn truncates_title_over_the_cap() {
        let long_title = "A".repeat(10_000);
        let mut fields = String::new();
        write_yaml_str(&mut fields, "title", &long_title);

        assert!(
            fields.len() < long_title.len(),
            "a title over the cap must be truncated, not passed through whole"
        );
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
