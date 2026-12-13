use std::borrow::Cow;
use std::fmt;
use std::iter::repeat_n;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

pub(crate) fn md_link(text: &str, url: &str) -> String {
    let scheme_ok = url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    let clean = !url
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control());
    let label = escape_md_inline(text);
    if scheme_ok && clean {
        format!("[{label}]({})", escape_md_link(url, false))
    } else {
        format!("{label} ({})", escape_md_inline(url))
    }
}

pub(crate) fn escape_md_inline(s: &str) -> String {
    escape_md_link(s, true)
}

pub(crate) fn starts_character_reference(after_amp: &str) -> bool {
    let name = after_amp.strip_prefix('#').unwrap_or(after_amp);
    let suffix = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    suffix.len() < name.len() && suffix.starts_with(';')
}

fn escape_md_link(s: &str, inline: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for (offset, c) in s.char_indices() {
        let reference = c == '&' && starts_character_reference(&s[offset + 1..]);
        if reference
            || matches!(c, '\\' | '[' | ']' | '(' | ')')
            || (inline && matches!(c, '|' | '<'))
        {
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

type LocatedFence = (usize, char, usize);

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
    closing_tabs: Vec<Range<usize>>,
    pub(crate) dangling: Option<LocatedFence>,
}

impl ReportFences {
    pub(crate) fn close_dangling(&self, out: &mut Cow<'_, str>) {
        if let Some((_, marker, width)) = self.dangling {
            let out = out.to_mut();
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.extend(repeat_n(marker, width));
        }
    }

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
                    fences.dangling = Some((start, marker, width));
                    break;
                };
                let close = parsed
                    .substr_range(line)
                    .expect("closing line belongs to parser input");
                let start = parsed[..range.start].rfind('\n').map_or(0, |p| p + 1);
                fences.closed.push(start..close.end);
                if let Some(first_tab) = body[close].find('\t') {
                    fences.closing_tabs.push(close.start + first_tab..close.end);
                }
            }
        }
        fences
    }

    pub(crate) fn protects(&self, offset: usize) -> bool {
        let after = self.closed.partition_point(|fence| fence.start <= offset);
        after > 0 && self.closed[after - 1].contains(&offset)
    }

    pub(crate) fn normalize_closing_tabs<'a>(&self, body: Cow<'a, str>) -> Cow<'a, str> {
        if self.closing_tabs.is_empty() {
            return body;
        }
        let mut bytes = body.into_owned().into_bytes();
        for close in &self.closing_tabs {
            bytes[close.clone()].fill(b' ');
        }
        Cow::Owned(String::from_utf8(bytes).expect("ASCII replacements preserve UTF-8"))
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

pub(crate) fn shift_headings(markdown: &str, levels: usize) -> Cow<'_, str> {
    if levels == 0 {
        return Cow::Borrowed(markdown);
    }
    let parsed = report_parser_input(markdown);
    let mut lines = parsed.split_inclusive('\n');
    let marker = |line: &str| line.trim_end_matches(['\r', '\n']) == "---";
    let body_start = if lines.next().is_some_and(marker)
        && let Some(close) = lines.find(|line| marker(line))
    {
        parsed
            .substr_range(close)
            .expect("line belongs to parser input")
            .end
    } else {
        0
    };
    let mut edited = None;
    let mut copied = 0;
    let mut hard_break = false;
    let mut code_spans = Vec::new();
    let parser = Parser::new_ext(&parsed[body_start..], Options::ENABLE_TABLES);
    for (depth, event, range) in events_with_depth(parser) {
        let range = body_start + range.start..body_start + range.end;
        match event {
            Event::Start(_) if depth == 0 => {
                hard_break = false;
                code_spans.clear();
            }
            Event::Code(_) if parsed[range.clone()].contains('\n') => code_spans.push(range),
            Event::HardBreak => hard_break = true,
            Event::End(TagEnd::Heading(level)) if depth == 0 && !hard_break => {
                let start = range.start;
                let heading = parsed[range].trim_end_matches(['\r', '\n']);
                let rank = level as usize;
                let hashes = &"######"[..rank.saturating_add(levels).min(6)];
                let out = edited.get_or_insert_with(|| String::with_capacity(markdown.len()));
                out.push_str(&markdown[copied..start]);
                out.push_str(hashes);
                if let Some(line_end) = heading.rfind('\n') {
                    let mut title = Cow::Borrowed(&heading[..=line_end]);
                    for span in code_spans.drain(..) {
                        let within_title = span.start - start..span.end - start;
                        title.to_mut().replace_range(
                            within_title,
                            &markdown[span].replace(['\r', '\n'], " "),
                        );
                    }
                    for line in title.lines() {
                        out.push(' ');
                        out.push_str(line.trim_matches([' ', '\t']));
                    }
                    let content = out.trim_end_matches('#');
                    if content.len() < out.len() && content.ends_with([' ', '\t']) {
                        out.insert(content.len(), '\\');
                    }
                    copied = start + heading.len();
                } else {
                    copied = start + rank;
                }
            }
            _ => {}
        }
    }
    let Some(mut out) = edited else {
        return Cow::Borrowed(markdown);
    };
    out.push_str(&markdown[copied..]);
    Cow::Owned(out)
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
    use crate::yaml::{ReportBody, finish_report_body};

    #[test]
    fn lone_cr_edits_keep_source_offsets_and_only_copy_when_needed() {
        assert_matches!(normalize_lone_cr("猫\r\n犬"), Cow::Borrowed(_));
        assert_eq!(normalize_lone_cr("猫\r\r\n犬\r"), "猫\n\r\n犬\n");
    }

    #[test]
    fn closing_fence_padding_is_the_only_range_filled() {
        for newline in ["\n", "\r\n", "\r"] {
            for indent in ["", " ", "   "] {
                for marker in ["```", "~~~~"] {
                    for mask in 0..32 {
                        let pad: String = (0..5)
                            .map(|bit| if mask & (1 << bit) == 0 { ' ' } else { '\t' })
                            .collect();
                        let before =
                            format!("猫\t{newline}{marker}{newline}犬\t{newline}{indent}{marker}");
                        let after = format!("{newline}終\t");
                        let body = format!("{before}{pad}{after}");
                        let actual = ReportFences::observe(&body)
                            .normalize_closing_tabs(Cow::Borrowed(&body));
                        assert_eq!(actual, format!("{before}     {after}"));
                        assert_eq!(matches!(actual, Cow::Borrowed(_)), mask == 0);
                    }
                }
            }
        }
    }

    #[test]
    fn fetched_body_repairs_dangling_fences_and_normalizes_closing_tabs() {
        for (body, expected) in [
            ("plain", "plain"),
            ("```", "```\n```"),
            ("```\n", "```\n```"),
            ("~~~", "~~~\n~~~"),
            ("~~~\n", "~~~\n~~~"),
            ("```rust\ncode", "```rust\ncode\n```"),
            ("~~~rust\ncode\n", "~~~rust\ncode\n~~~"),
            ("````\n```\ncode", "````\n```\ncode\n````"),
            ("~~~\n```\ncode", "~~~\n```\ncode\n~~~"),
            ("```\n```rust", "```\n```rust\n```"),
            ("```\n    ```", "```\n    ```\n```"),
            ("    ```\ncode", "    ```\ncode"),
            ("\t~~~\ncode", "\t~~~\ncode"),
            ("\u{a0}```\ncode", "\u{a0}```\ncode"),
            ("```bad`info\ncode", "```bad`info\ncode"),
            ("   ~~~~\ncode\n ~~~~~\t", "   ~~~~\ncode\n ~~~~~ "),
            ("```\r\ncode\r\n```\r\n", "```\r\ncode\r\n```\r\n"),
            ("```\rcode\r```", "```\rcode\r```"),
            ("```\ncode\n```\t\nprose", "```\ncode\n``` \nprose"),
        ] {
            assert_eq!(
                finish_report_body(body, ReportBody::Fetched),
                expected,
                "body: {body:?}"
            );
        }
    }

    #[test]
    fn escapes_link_delimiters_in_text_and_destinations() {
        for (source, expected) in [
            ("plain & ordinary ?x=1&y=2", "plain & ordinary ?x=1&y=2"),
            ("a[b]c(d)e", r"a\[b\]c\(d\)e"),
            ("a\n## h", "a ## h"),
            ("line1\nline2", "line1 line2"),
            ("a\r\nb", "a  b"),
            ("[click](http://evil)", r"\[click\]\(http://evil\)"),
        ] {
            assert_eq!(escape_md_inline(source), expected);
            assert_eq!(escape_md_link(source, false), expected);
        }
        assert_eq!(escape_md_inline("col1 | col2"), r"col1 \| col2");
        assert_eq!(md_link("x|y", "http://e/a|b"), r"[x\|y](http://e/a|b)");
    }

    #[test]
    fn report_fence_offsets_follow_heading_edits_and_the_final_cut() {
        let source = "# 猫\n\n```\n---\n```\nend";
        assert!(ReportFences::observe(source).dangling.is_none());
        let shifted = shift_headings(source, 2);
        let cut = &shifted[..shifted.rfind("```").unwrap()];
        let expected_start = source.find("```").unwrap() + 2;
        assert_eq!(
            ReportFences::observe(cut).dangling,
            Some((expected_start, '`', 3))
        );
        assert!(ReportFences::observe(&shifted).dangling.is_none());
    }

    #[test]
    fn shift_headings_preserves_markdown_structure() {
        for (input, levels, expected) in [
            (
                "# H1\n## H2\nParagraph\n### H3",
                3,
                "#### H1\n##### H2\nParagraph\n###### H3",
            ),
            (
                "# Real heading\n```\n# comment in code\n```\n## Another heading",
                2,
                "### Real heading\n```\n# comment in code\n```\n#### Another heading",
            ),
            (
                "#include <stdio.h>\n# Real heading\n#123 issue ref\n## Also real",
                2,
                "#include <stdio.h>\n### Real heading\n#123 issue ref\n#### Also real",
            ),
            (
                "Title\n=====\n\nBody\n\nSection\n-------\n\nmore",
                2,
                "### Title\n\nBody\n\n#### Section\n\nmore",
            ),
            (
                "```\nTitle\n=====\n```\n# Real",
                2,
                "```\nTitle\n=====\n```\n### Real",
            ),
            (
                "~~~\r\n    ~~~\r\n# literal\r\n~~~\r\n# H\r\n",
                2,
                "~~~\r\n    ~~~\r\n# literal\r\n~~~\r\n### H\r\n",
            ),
            ("    # code\n\n# H", 2, "    # code\n\n### H"),
            ("a\nb ##\n---", 2, "#### a b \\##"),
            ("Deep\n----", 5, "###### Deep"),
            (
                "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n# Heading",
                2,
                "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n### Heading",
            ),
            ("---\n\n# Heading", 2, "---\n\n### Heading"),
            ("---\r\n# 猫\r\n---", 2, "---\r\n# 猫\r\n---"),
            ("---\r# 猫\r---\r# H", 1, "---\r# 猫\r---\r## H"),
            (
                "> # inner\n\na  \nb\n---\n\n# root",
                1,
                "> # inner\n\na  \nb\n---\n\n## root",
            ),
            (
                "##### H5\n###### H6\n# H1",
                2,
                "###### H5\n###### H6\n### H1",
            ),
            (
                "````\n```\ncontent\n````\n## After",
                2,
                "````\n```\ncontent\n````\n#### After",
            ),
            (
                "    ```\n# not a heading\n    ```\n# heading\n",
                1,
                "    ```\n## not a heading\n    ```\n## heading\n",
            ),
            ("# Already ATX\n---", 2, "### Already ATX\n---"),
        ] {
            assert_eq!(shift_headings(input, levels), expected, "{input:?}");
        }

        for (input, levels) in [
            ("# Title\nBody", 0),
            ("a  \nb\n---", 2),
            ("No headings here\nJust text", 3),
            ("Para\n\n---\n\nNext", 2),
            ("````\n```\n## Not a heading\n````", 2),
            ("- item\n---", 2),
            ("> quote\n---", 2),
            ("| a | b |\n|---|---|", 2),
        ] {
            let shifted = shift_headings(input, levels);
            assert_matches!(shifted, Cow::Borrowed(_));
            assert_eq!(shifted, input, "{input:?}");
        }
    }

    #[test]
    fn links_render_http_destinations_and_neutralize_other_schemes() {
        for (text, url, expected) in [
            ("A", "https://a.com", "[A](https://a.com)"),
            ("A", "http://a.com", "[A](http://a.com)"),
            (
                "click",
                "javascript:alert(1)",
                r"click (javascript:alert\(1\))",
            ),
            (
                "x",
                "data:text/html,<script>",
                r"x (data:text/html,\<script>)",
            ),
            ("x", "JaVaScRiPt:alert(1)", r"x (JaVaScRiPt:alert\(1\))"),
            ("x", " javascript:1", "x ( javascript:1)"),
            ("a]b", "https://a.com", r"[a\]b](https://a.com)"),
        ] {
            assert_eq!(md_link(text, url), expected, "{url:?}");
        }
    }

    #[test]
    fn md_link_escapes_text() {
        for suffix in [
            "?symbol=&copy;",
            "?literal=&#38;",
            r"a\[b]",
            r"a\]",
            r"a\\]",
            r"a\(b)",
            r"猫\",
        ] {
            let url = format!("https://example.org/{suffix}");
            let output = md_link(suffix, &url);
            let mut targets = Vec::new();
            let mut text = String::new();
            for event in Parser::new(&output) {
                match event {
                    Event::Start(Tag::Link { dest_url, .. }) => targets.push(dest_url.to_string()),
                    Event::Text(part) => text.push_str(&part),
                    _ => {}
                }
            }
            assert_eq!(targets, [url], "{output}");
            assert_eq!(text, suffix, "{output}");
        }
    }

    #[test]
    fn md_link_newline_in_url_cannot_break_out() {
        let out = md_link("x", "https://a.com\n## Injected");
        assert!(!out.contains("](https://"), "must not stay a link: {out}");
        assert!(!out.contains('\n'), "newline must be collapsed: {out}");
        assert_eq!(out, "x (https://a.com ## Injected)");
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
