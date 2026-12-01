use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};

pub(crate) fn md_link(text: &str, url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let scheme_ok = lower.starts_with("http://") || lower.starts_with("https://");
    let clean = !url
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control());
    if scheme_ok && clean {
        format!(
            "[{}]({})",
            escape_md_inline(text),
            escape_md_link(url, false)
        )
    } else {
        format!("{} ({})", escape_md_inline(text), escape_md_inline(url))
    }
}

pub(crate) fn escape_md_inline(s: &str) -> String {
    escape_md_link(s, true)
}

fn escape_md_link(s: &str, escape_pipe: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '[' | ']' | '(' | ')') || (escape_pipe && c == '|') {
            out.push('\\');
        }
        out.push(if matches!(c, '\n' | '\r') { ' ' } else { c });
    }
    out
}

pub(crate) fn sanitize_heading(s: &str) -> Cow<'_, str> {
    if !s.contains(['\n', '\r']) {
        return Cow::Borrowed(s);
    }
    s.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

pub(crate) fn truncation_note(shown: usize, total: usize) -> String {
    format!("\n\n(truncated: showing {shown} / {total} bytes)")
}

pub(crate) fn line_bounded_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let prefix = &s[..s.floor_char_boundary(max_bytes)];
    prefix.rfind('\n').map_or(prefix, |i| &prefix[..=i])
}

pub(crate) fn truncate_with_note(s: &str, max_bytes: usize) -> Cow<'_, str> {
    let shown = line_bounded_prefix(s, max_bytes);
    if shown.len() == s.len() {
        return Cow::Borrowed(s);
    }
    Cow::Owned(format!("{shown}{}", truncation_note(shown.len(), s.len())))
}

fn frontmatter_len(markdown: &str) -> usize {
    let mut lines = markdown.lines();
    if lines.next() == Some("---") {
        lines.position(|line| line == "---").map_or(0, |i| i + 2)
    } else {
        0
    }
}

// source: https://spec.commonmark.org/0.31.2/#setext-headings
fn setext_heading_level(text: &str, underline: &str) -> Option<usize> {
    let text = text.trim();
    if text.is_empty() || text.starts_with(['#', '-', '*', '+', '>', '|', '=']) {
        return None;
    }
    if text.starts_with("```") || text.starts_with("~~~") {
        return None;
    }
    let underline = underline.trim_end();
    let mut chars = underline.chars();
    let first = chars.next()?;
    if !matches!(first, '=' | '-') || !chars.all(|c| c == first) {
        return None;
    }
    Some(if first == '=' { 1 } else { 2 })
}

// source: https://spec.commonmark.org/0.31.2/#atx-headings
fn atx_heading_level(trimmed: &str) -> Option<usize> {
    let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')).then_some(hashes)
}

pub(crate) fn backtick_runs(content: &str) -> impl Iterator<Item = usize> {
    content
        .as_bytes()
        .split(|&b| b != b'`')
        .filter(|run| !run.is_empty())
        .map(<[u8]>::len)
}

pub(crate) fn fence_delimiter(content: &str) -> String {
    let longest = backtick_runs(content).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

pub(crate) fn track_fence(fence: &mut Option<(char, usize)>, line: &str) -> bool {
    let marker = fence_marker(line.trim_start());
    match (*fence, marker) {
        (None, Some((c, len))) => *fence = Some((c, len)),
        (Some((open_c, open_len)), Some((c, len))) if c == open_c && len >= open_len => {
            *fence = None;
        }
        _ => {}
    }
    fence.is_some() || marker.is_some()
}

pub(crate) fn dangling_report_fence(body: &str) -> Option<(usize, char, usize)> {
    observe_report_fences(body, |_| {})
}

pub(crate) fn observe_report_fences(
    body: &str,
    mut on_close: impl FnMut(Range<usize>),
) -> Option<(usize, char, usize)> {
    let parsed = report_parser_input(body);
    let mut depth = 0;
    for (event, range) in Parser::new(&parsed).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 && matches!(tag, Tag::CodeBlock(CodeBlockKind::Fenced(_))) {
                    let block = &parsed[range.clone()];
                    let (marker, width) = fence_marker(block)?;
                    let closing_line = block
                        .split_once('\n')
                        .and_then(|(_, rest)| rest.lines().last())
                        .filter(|line| {
                            let indent = line.bytes().take_while(|&b| b == b' ').count();
                            let trimmed = &line[indent..];
                            indent <= 3
                                && fence_marker(trimmed).is_some_and(|(c, len)| {
                                    c == marker
                                        && len >= width
                                        && trimmed[len..].trim_matches([' ', '\t', '\r']).is_empty()
                                })
                        });
                    if let Some(line) = closing_line {
                        let end = range.end
                            - usize::from(block.ends_with('\n'))
                            - usize::from(block.ends_with("\r\n"));
                        on_close(end - line.len()..end);
                    } else {
                        let line_start = parsed[..range.start].rfind('\n').map_or(0, |p| p + 1);
                        return Some((line_start, marker, width));
                    }
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    None
}

pub(crate) fn normalize_lone_cr(text: &str) -> Cow<'_, str> {
    let has_lone_cr = text
        .bytes()
        .enumerate()
        .any(|(i, b)| b == b'\r' && text.as_bytes().get(i + 1) != Some(&b'\n'));
    if !has_lone_cr {
        return Cow::Borrowed(text);
    }
    let mut bytes = text.as_bytes().to_vec();
    for i in 0..bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
            bytes[i] = b'\n';
        }
    }
    Cow::Owned(String::from_utf8(bytes).expect("ASCII replacements preserve UTF-8"))
}

fn report_parser_input(body: &str) -> Cow<'_, str> {
    if !body.contains(['\r', '\t']) {
        return Cow::Borrowed(body);
    }
    let mut bytes = normalize_lone_cr(body).into_owned().into_bytes();
    let mut trailing = true;
    for byte in bytes.iter_mut().rev() {
        match *byte {
            b'\n' | b'\r' => trailing = true,
            b'\t' if trailing => *byte = b' ',
            b' ' => {}
            _ => trailing = false,
        }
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

pub(crate) fn shift_headings(markdown: &str, levels: usize) -> String {
    if levels == 0 {
        return markdown.to_owned();
    }
    let body_start = frontmatter_len(markdown);
    let mut lines = markdown.lines().enumerate().peekable();
    let mut fence = None;
    let mut out = String::with_capacity(markdown.len() + levels * 40);
    while let Some((i, line)) = lines.next() {
        if i > 0 {
            out.push('\n');
        }
        if i < body_start || track_fence(&mut fence, line) {
            out.push_str(line);
            continue;
        }

        let trimmed = line.trim_start();
        if let Some(level) = lines
            .peek()
            .and_then(|(_, next)| setext_heading_level(line, next))
        {
            let _setext_underline = lines.next();
            out.push_str(&"######"[..(level + levels).min(6)]);
            out.push(' ');
            out.push_str(line.trim());
        } else if let Some(orig_hashes) = atx_heading_level(trimmed) {
            let indent = &line[..line.len() - trimmed.len()];
            let new_level = (orig_hashes + levels).min(6);
            let heading_text = &trimmed[orig_hashes..];
            out.push_str(indent);
            out.push_str(&"######"[..new_level]);
            out.push_str(heading_text);
        } else {
            out.push_str(line);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;
    use crate::yaml::{ReportBody, finish_report_body};

    #[test]
    fn report_body_preserves_body_and_adds_only_a_valid_close() {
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
            ("   ~~~~\ncode\n ~~~~~\t", "   ~~~~\ncode\n ~~~~~\t"),
            ("```\r\ncode\r\n```\r\n", "```\r\ncode\r\n```\r\n"),
            ("```\rcode\r```", "```\rcode\r```"),
            ("```\ncode\n```\t\nprose", "```\ncode\n```\t\nprose"),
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
            ("normal text", "normal text"),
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
    fn sanitize_heading_replaces_newlines() {
        assert_eq!(sanitize_heading("line1\nline2\rline3"), "line1 line2 line3");
        assert_eq!(sanitize_heading("no newlines"), "no newlines");
    }

    #[test]
    fn sanitize_heading_borrows_when_no_newline() {
        assert_matches!(sanitize_heading("plain heading"), Cow::Borrowed(_));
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
            ("Deep\n----", 5, "###### Deep"),
            (
                "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n# Heading",
                2,
                "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n### Heading",
            ),
            ("---\n\n# Heading", 2, "---\n\n### Heading"),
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
                "    ```\n# not a heading\n    ```\n## heading",
            ),
            ("# Already ATX\n---", 2, "### Already ATX\n---"),
        ] {
            assert_eq!(shift_headings(input, levels), expected, "{input:?}");
        }

        for (input, levels) in [
            ("# Title\nBody", 0),
            ("No headings here\nJust text", 3),
            ("Para\n\n---\n\nNext", 2),
            ("````\n```\n## Not a heading\n````", 2),
            ("- item\n---", 2),
            ("> quote\n---", 2),
            ("| a | b |\n|---|---|", 2),
        ] {
            assert_eq!(shift_headings(input, levels), input, "{input:?}");
        }
    }

    #[test]
    fn md_link_renders_safe_scheme() {
        assert_eq!(md_link("A", "https://a.com"), "[A](https://a.com)");
        assert_eq!(md_link("A", "http://a.com"), "[A](http://a.com)");
    }

    #[test]
    fn md_link_neutralizes_unsafe_scheme() {
        assert_eq!(
            md_link("click", "javascript:alert(1)"),
            r"click (javascript:alert\(1\))"
        );
        assert_eq!(
            md_link("x", "data:text/html,<script>"),
            "x (data:text/html,<script>)"
        );
    }

    #[test]
    fn md_link_unsafe_scheme_obfuscation_fails_closed() {
        assert_eq!(
            md_link("x", "JaVaScRiPt:alert(1)"),
            r"x (JaVaScRiPt:alert\(1\))"
        );
        assert_eq!(md_link("x", " javascript:1"), "x ( javascript:1)");
    }

    #[test]
    fn md_link_escapes_text() {
        assert_eq!(md_link("a]b", "https://a.com"), r"[a\]b](https://a.com)");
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
        // Rank all legal prefixes: the entire input first, then complete lines,
        // then partial lines. Among equal ranks keep the longest prefix.
        for a in ["", "\n", "a", "é", "猫", "🦀"] {
            for b in ["", "\n", "é", "猫", "🦀"] {
                for c in ["", "\n", "x", "🦀"] {
                    let source = format!("{a}{b}{c}");
                    for cap in 0..=source.len() + 1 {
                        let expected = (0..=cap)
                            .filter_map(|n| source.get(..n))
                            .max_by_key(|p| (*p == source, p.ends_with('\n'), p.len()))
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
        assert_eq!(fence_delimiter("some ```` text"), "`````");
        assert_eq!(fence_delimiter("plain content, no backticks here"), "```");
        assert_eq!(fence_marker("```"), Some(('`', 3)));
        assert_eq!(fence_marker("``"), None);
        assert_eq!(fence_marker("~~~"), Some(('~', 3)));
    }
}
