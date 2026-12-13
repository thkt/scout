use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};

pub(crate) fn starts_character_reference(after_amp: &str) -> bool {
    let name = after_amp.strip_prefix('#').unwrap_or(after_amp);
    let suffix = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    suffix.len() < name.len() && suffix.starts_with(';')
}

pub(crate) fn escape_md_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (offset, c) in s.char_indices() {
        let reference = c == '&' && starts_character_reference(&s[offset + 1..]);
        if reference || matches!(c, '\\' | '[' | ']' | '(' | ')') || matches!(c, '|' | '<') {
            out.push('\\');
        }
        out.push(if matches!(c, '\n' | '\r') { ' ' } else { c });
    }
    out
}

pub(crate) fn truncation_note(shown: usize, total: usize) -> impl fmt::Display {
    fmt::from_fn(move |f| write!(f, "(truncated: showing {shown} / {total} bytes)"))
}

pub(crate) fn line_bounded_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let prefix = &s[..s.floor_char_boundary(max_bytes)];
    let without_split_crlf = if s[prefix.len()..].starts_with('\n') {
        prefix.strip_suffix('\r').unwrap_or(prefix)
    } else {
        prefix
    };
    without_split_crlf
        .rfind(['\r', '\n'])
        .map_or(prefix, |i| &prefix[..=i])
}

pub(crate) fn truncate_with_note(s: &str, max_bytes: usize) -> Cow<'_, str> {
    let shown = line_bounded_prefix(s, max_bytes);
    if shown.len() == s.len() {
        return Cow::Borrowed(s);
    }
    Cow::Owned(format!(
        "{shown}\n\n{}",
        truncation_note(shown.len(), s.len())
    ))
}

pub(crate) fn backtick_runs(content: &str) -> impl Iterator<Item = usize> {
    content
        .as_bytes()
        .split(|&b| b != b'`')
        .filter(|run| !run.is_empty())
        .map(<[u8]>::len)
}

pub(crate) fn fence_delimiter<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let longest = parts.into_iter().flat_map(backtick_runs).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

pub(crate) fn fenced<'a>(content: &'a str, language: &'a str) -> impl fmt::Display + 'a {
    let fence = fence_delimiter([content]);
    fmt::from_fn(move |f| write!(f, "{fence}{language}\n{content}\n{fence}"))
}

pub(crate) fn events_with_depth(
    parser: Parser<'_>,
) -> impl Iterator<Item = (usize, Event<'_>, Range<usize>)> {
    let mut depth = 0;
    parser.into_offset_iter().map(move |(event, range)| {
        if matches!(event, Event::End(_)) {
            depth -= 1;
        }
        let parent_depth = depth;
        if matches!(event, Event::Start(_)) {
            depth += 1;
        }
        (parent_depth, event, range)
    })
}

#[derive(Default)]
pub(crate) struct ReportFences {
    closed: Vec<Range<usize>>,
    pub(crate) dangling: Option<usize>,
}

impl ReportFences {
    pub(crate) fn observe(body: &str) -> Self {
        let parsed = report_parser_input(body);
        let mut fences = Self::default();
        for (depth, event, range) in events_with_depth(Parser::new(&parsed)) {
            if depth == 0
                && matches!(
                    event,
                    Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_)))
                )
            {
                let block = &parsed[range.clone()];
                let Some((marker, width)) = fence_marker(block) else {
                    break;
                };
                let closing_line = block
                    .split_once('\n')
                    .and_then(|(_, rest)| rest.lines().last())
                    .filter(|line| closes_fence(line, (marker, width)));
                let Some(line) = closing_line else {
                    let start = parsed[..range.start].rfind('\n').map_or(0, |p| p + 1);
                    fences.dangling = Some(start);
                    break;
                };
                let close = parsed
                    .substr_range(line)
                    .expect("closing line belongs to parser input");
                let start = parsed[..range.start].rfind('\n').map_or(0, |p| p + 1);
                fences.closed.push(start..close.end);
            }
        }
        fences
    }

    pub(crate) fn protects(&self, offset: usize) -> bool {
        let after = self.closed.partition_point(|fence| fence.start <= offset);
        after > 0 && self.closed[after - 1].contains(&offset)
    }
}

pub(crate) fn normalize_lone_cr(text: &str) -> Cow<'_, str> {
    let mut normalized = Cow::Borrowed(text);
    for (offset, _) in text.match_indices('\r') {
        if text.as_bytes().get(offset + 1) != Some(&b'\n') {
            normalized.to_mut().replace_range(offset..offset + 1, "\n");
        }
    }
    normalized
}

fn report_parser_input(body: &str) -> Cow<'_, str> {
    let body = normalize_lone_cr(body);
    if !body.as_bytes().contains(&b'\t') {
        return body;
    }
    let mut bytes = body.into_owned().into_bytes();
    let mut trailing = true;
    for byte in bytes.iter_mut().rev() {
        if *byte == b'\t' && trailing {
            *byte = b' ';
        }
        trailing = matches!(*byte, b'\r' | b'\n') || (trailing && *byte == b' ');
    }
    Cow::Owned(String::from_utf8(bytes).expect("ASCII replacements preserve UTF-8"))
}

fn fence_marker(trimmed: &str) -> Option<(char, usize)> {
    let c = trimmed.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|&x| x == c).count();
    (run >= 3).then_some((c, run))
}

fn closes_fence(line: &str, (marker, width): (char, usize)) -> bool {
    let trimmed = line.trim_start_matches(' ');
    let run = trimmed.trim_end_matches([' ', '\t', '\r']);
    line.len() - trimmed.len() <= 3 && run.len() >= width && run.chars().all(|c| c == marker)
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn parser_normalization_preserves_offsets_across_mixed_line_endings() {
        use crate::test_support::words_over;
        for input in words_over(['猫', ' ', '\t', '\r', '\n', '\0'], 6) {
            let line_endings = input
                .split("\r\n")
                .map(|segment| segment.replace('\r', "\n"))
                .collect::<Vec<_>>()
                .join("\r\n");
            let normalized = normalize_lone_cr(&input);
            assert_eq!(normalized, line_endings, "{input:?}");
            assert_eq!(
                matches!(normalized, Cow::Borrowed(_)),
                input == line_endings
            );
            let mut expected = String::new();
            for line in line_endings.split_inclusive(['\r', '\n']) {
                let body = line.trim_end_matches(['\r', '\n']);
                let prefix = body.trim_end_matches([' ', '\t']);
                expected.push_str(prefix);
                expected.push_str(&body[prefix.len()..].replace('\t', " "));
                expected.push_str(&line[body.len()..]);
            }
            let actual = report_parser_input(&input);
            assert_eq!(actual, expected, "{input:?}");
            assert_eq!(actual.len(), input.len());
            assert_eq!(
                matches!(actual, Cow::Borrowed(_)),
                !input.contains('\t') && input == expected
            );
        }
    }

    #[test]
    fn lone_cr_edits_keep_source_offsets_and_only_copy_when_needed() {
        assert_matches!(normalize_lone_cr("猫\r\n犬"), Cow::Borrowed(_));
        assert_eq!(normalize_lone_cr("猫\r\r\n犬\r"), "猫\n\r\n犬\n");
    }

    #[test]
    fn escape_inline_pipe() {
        assert_eq!(escape_md_inline("col1 | col2"), r"col1 \| col2");
    }

    #[test]
    fn report_fence_offsets_follow_the_final_cut() {
        let source = "# 猫\n\n```\n---\n```\nend";
        assert!(ReportFences::observe(source).dangling.is_none());
        let cut = &source[..source.rfind("```").unwrap()];
        assert_eq!(ReportFences::observe(cut).dangling, source.find("```"));
    }

    #[test]
    fn prefix_keeps_the_best_available_boundary_for_each_budget() {
        for a in ["", "\r", "\r\n", "\n", "a", "é", "猫", "🦀"] {
            for b in ["", "\r", "\r\n", "\n", "é", "猫", "🦀"] {
                for c in ["", "\r", "\r\n", "\n", "x", "🦀"] {
                    let source = format!("{a}{b}{c}");
                    for cap in 0..=source.len() + 1 {
                        let expected = (0..=cap)
                            .filter_map(|n| source.get(..n))
                            .max_by_key(|p| {
                                let complete_line = p.ends_with('\n')
                                    || (p.ends_with('\r') && !source[p.len()..].starts_with('\n'));
                                (*p == source, complete_line, p.len())
                            })
                            .unwrap();
                        assert_eq!(
                            line_bounded_prefix(&source, cap),
                            expected,
                            "{source:?} {cap}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn truncation_preserves_the_expected_prefix_and_byte_counts() {
        let lines = "01234\n".repeat(15);
        for (input, cap, kept, suffix) in [
            ("hello".to_owned(), 100, 5, ""),
            (
                "x".repeat(200),
                100,
                100,
                "\n\n(truncated: showing 100 / 200 bytes)",
            ),
            (
                "あ".repeat(50),
                100,
                99,
                "\n\n(truncated: showing 99 / 150 bytes)",
            ),
            (
                "01234\n".repeat(20),
                100,
                96,
                "\n\n(truncated: showing 96 / 120 bytes)",
            ),
            (
                format!("{lines}-------\n"),
                93,
                90,
                "\n\n(truncated: showing 90 / 98 bytes)",
            ),
        ] {
            assert_eq!(
                truncate_with_note(&input, cap),
                format!("{}{suffix}", &input[..kept])
            );
        }
    }

    #[test]
    fn fence_width_and_opening_marker() {
        assert_eq!(fence_delimiter(["some ```` text"]), "`````");
        assert_eq!(fence_delimiter(["plain content, no backticks here"]), "```");
        assert_eq!(fence_marker("```"), Some(('`', 3)));
        assert_eq!(fence_marker("``"), None);
        assert_eq!(fence_marker("~~~"), Some(('~', 3)));
    }
}
