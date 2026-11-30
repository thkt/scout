use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};

/// Allow only http/https links without ASCII whitespace or controls;
/// render other URLs as escaped, inert text.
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

/// Prevent table column/row breaks and link injection in untrusted inline text.
pub(crate) fn escape_md_inline(s: &str) -> String {
    escape_md_link(s, true)
}

/// Both contexts escape link delimiters and fold CR/LF. Visible text also escapes table pipes.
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

/// Fold CR/LF to spaces; borrow input that needs no change.
pub(crate) fn sanitize_heading(s: &str) -> Cow<'_, str> {
    if !s.contains(['\n', '\r']) {
        return Cow::Borrowed(s);
    }
    s.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

/// Shared byte-count note for callers that transform text after the cut.
pub(crate) fn truncation_note(shown: usize, total: usize) -> String {
    format!("\n\n(truncated: showing {shown} / {total} bytes)")
}

/// Prefer a complete line so cutting `-------` cannot manufacture `---`.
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

/// Count leading `---`-delimited frontmatter lines; return 0 if unclosed.
/// Skipping this block prevents a closing `---` from becoming the setext
/// underline of a metadata field (DR-0014).
fn frontmatter_len(markdown: &str) -> usize {
    let mut lines = markdown.lines();
    if lines.next() == Some("---") {
        lines.position(|line| line == "---").map_or(0, |i| i + 2)
    } else {
        0
    }
}

/// Recognize setext h1/h2 underlines after paragraph-like text (CommonMark §4.3).
/// A blank predecessor makes dashes a thematic break instead.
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

/// Return the heading level (1–6) if `trimmed` is a valid ATX heading
/// (CommonMark §4.2), or `None` otherwise.
fn atx_heading_level(trimmed: &str) -> Option<usize> {
    let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')).then_some(hashes)
}

/// Lengths used by both inline code spans and fenced code blocks.
pub(crate) fn backtick_runs(content: &str) -> impl Iterator<Item = usize> {
    content
        .as_bytes()
        .split(|&b| b != b'`')
        .filter(|run| !run.is_empty())
        .map(<[u8]>::len)
}

/// A block fence is at least three backticks and longer than every content run.
pub(crate) fn fence_delimiter(content: &str) -> String {
    let longest = backtick_runs(content).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

/// Track same-character fence runs; shorter runs cannot close a wider opener.
/// Return true for protected content and delimiter lines. This conservative
/// tracker also accepts fence-looking inline code; YAML defense relies on it.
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

/// Find a dangling top-level fence at a report composition boundary.
/// Parse block context before examining delimiters: fence-looking lines in
/// HTML, lists, blockquotes or indented code must not manufacture a new block.
/// YAML defense continues to use the separate conservative `track_fence`.
pub(crate) fn dangling_report_fence(body: &str) -> Option<(usize, char, usize)> {
    observe_report_fences(body, |_| {})
}

/// Visit actual top-level closing lines and return the first dangling opener.
/// Ranges index the original input because parser normalization preserves byte offsets.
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

/// pulldown-cmark 0.13.4 scans block lines by LF and closing whitespace by
/// spaces. Normalize lone CR and trailing tabs only for parsing. Replacing
/// these ASCII bytes preserves source offsets and leaves emitted text intact.
fn report_parser_input(body: &str) -> Cow<'_, str> {
    if !body.contains(['\r', '\t']) {
        return Cow::Borrowed(body);
    }
    let mut bytes = body.as_bytes().to_vec();
    for i in 0..bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
            bytes[i] = b'\n';
        }
    }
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

/// Return the character and width of a leading 3+ backtick or tilde run.
/// This lexical check does not validate indentation or info strings.
fn fence_marker(trimmed: &str) -> Option<(char, usize)> {
    let c = trimmed.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|&x| x == c).count();
    (run >= 3).then_some((c, run))
}

/// Deepen ATX and setext headings, clamping at h6.
/// Convert setext to ATX; preserve frontmatter and conservative fence content.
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
            lines.next(); // the underline belongs to this heading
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
    use super::*;
    use crate::yaml::{ReportBody, finish_report_body};

    /// [T-MD038] Literal completion controls: widths, decoy closes, indentation,
    /// invalid info, CR/CRLF and trailing tabs.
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

    /// [T-MD001] [T-MD002] [T-MD003] [T-MD004] Visible text and destinations differ on pipes.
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

    /// [T-MD005] sanitize_heading replaces newlines with spaces
    #[test]
    fn sanitize_heading_replaces_newlines() {
        assert_eq!(sanitize_heading("line1\nline2\rline3"), "line1 line2 line3");
        assert_eq!(sanitize_heading("no newlines"), "no newlines");
    }

    /// [T-MD011] sanitize_heading borrows input without newlines (no allocation)
    #[test]
    fn sanitize_heading_borrows_when_no_newline() {
        assert!(matches!(
            sanitize_heading("plain heading"),
            Cow::Borrowed(_)
        ));
    }

    /// ATX and setext headings share the h6 limit; frontmatter and code keep their text.
    #[test]
    fn shift_headings_preserves_markdown_structure() {
        for (input, levels, expected) in [
            // [T-MD006]
            (
                "# H1\n## H2\nParagraph\n### H3",
                3,
                "#### H1\n##### H2\nParagraph\n###### H3",
            ),
            // [T-MD008]
            (
                "# Real heading\n```\n# comment in code\n```\n## Another heading",
                2,
                "### Real heading\n```\n# comment in code\n```\n#### Another heading",
            ),
            // [T-MD013]
            (
                "#include <stdio.h>\n# Real heading\n#123 issue ref\n## Also real",
                2,
                "#include <stdio.h>\n### Real heading\n#123 issue ref\n#### Also real",
            ),
            // [T-MD021]
            (
                "Title\n=====\n\nBody\n\nSection\n-------\n\nmore",
                2,
                "### Title\n\nBody\n\n#### Section\n\nmore",
            ),
            // [T-MD024]
            (
                "```\nTitle\n=====\n```\n# Real",
                2,
                "```\nTitle\n=====\n```\n### Real",
            ),
            // [T-MD025]
            ("Deep\n----", 5, "###### Deep"),
            // [T-MD026]
            (
                "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n# Heading",
                2,
                "---\ntitle: \"T\"\nauthor: \"Jane\"\n---\n\nBody\n\n### Heading",
            ),
            // [T-MD027]
            ("---\n\n# Heading", 2, "---\n\n### Heading"),
            // [T-MD010]
            (
                "##### H5\n###### H6\n# H1",
                2,
                "###### H5\n###### H6\n### H1",
            ),
            // [T-MD030]
            (
                "````\n```\ncontent\n````\n## After",
                2,
                "````\n```\ncontent\n````\n#### After",
            ),
            // [T-MD035] An indented fence protects the heading inside it.
            (
                "    ```\n# not a heading\n    ```\n# heading\n",
                1,
                "    ```\n# not a heading\n    ```\n## heading",
            ),
            // [T-MD023] An ATX heading above dashes cannot become setext.
            ("# Already ATX\n---", 2, "### Already ATX\n---"),
        ] {
            assert_eq!(shift_headings(input, levels), expected, "{input:?}");
        }

        for (input, levels) in [
            // [T-MD007]
            ("# Title\nBody", 0),
            // [T-MD009]
            ("No headings here\nJust text", 3),
            // [T-MD022]
            ("Para\n\n---\n\nNext", 2),
            // [T-MD031]
            ("````\n```\n## Not a heading\n````", 2),
            ("- item\n---", 2),
            ("> quote\n---", 2),
            ("| a | b |\n|---|---|", 2),
        ] {
            assert_eq!(shift_headings(input, levels), input, "{input:?}");
        }
    }

    /// [T-MD014] md_link renders a clickable link for http/https targets
    #[test]
    fn md_link_renders_safe_scheme() {
        assert_eq!(md_link("A", "https://a.com"), "[A](https://a.com)");
        assert_eq!(md_link("A", "http://a.com"), "[A](http://a.com)");
    }

    /// [T-MD015] md_link neutralizes javascript:/data: targets to inert text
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

    /// [T-MD016] md_link fails closed on scheme obfuscation (case, leading space)
    #[test]
    fn md_link_unsafe_scheme_obfuscation_fails_closed() {
        assert_eq!(
            md_link("x", "JaVaScRiPt:alert(1)"),
            r"x (JaVaScRiPt:alert\(1\))"
        );
        assert_eq!(md_link("x", " javascript:1"), "x ( javascript:1)");
    }

    /// [T-MD017] md_link escapes link syntax in the visible text
    #[test]
    fn md_link_escapes_text() {
        assert_eq!(md_link("a]b", "https://a.com"), r"[a\]b](https://a.com)");
    }

    /// [T-MD018] md_link routes a newline-bearing URL to the inert branch so it
    /// cannot break out of `[](…)` and inject Markdown
    #[test]
    fn md_link_newline_in_url_cannot_break_out() {
        let out = md_link("x", "https://a.com\n## Injected");
        assert!(!out.contains("](https://"), "must not stay a link: {out}");
        assert!(!out.contains('\n'), "newline must be collapsed: {out}");
        assert_eq!(out, "x (https://a.com ## Injected)");
    }

    /// [T-MD012] [T-MD019] [T-MD020] [T-MD036] [T-MD037] Cut at a full line when possible
    /// and at a UTF-8 character boundary otherwise. The note counts the bytes actually shown.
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

    /// [T-MD028] [T-MD029] [T-MD032] [T-MD033] [T-MD034]
    #[test]
    fn fence_width_and_opening_marker() {
        assert_eq!(fence_delimiter("some ```` text"), "`````");
        assert_eq!(fence_delimiter("plain content, no backticks here"), "```");
        assert_eq!(fence_marker("```"), Some(('`', 3)));
        assert_eq!(fence_marker("``"), None);
        assert_eq!(fence_marker("~~~"), Some(('~', 3)));
    }
}
