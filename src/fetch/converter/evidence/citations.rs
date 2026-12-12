use crate::markdown::events_with_depth;
use pulldown_cmark::{Event, Options, Parser, Tag};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(super) struct Citation {
    kind: &'static str,
    pub(super) number: usize,
    sha256: String,
    start_byte: usize,
    end_byte: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<usize>,
}

pub(super) const MAX_LOCATIONS: usize = 4096;

pub(super) fn locations(body: &str, offset: usize, pdf: bool, html: bool) -> (Vec<Citation>, bool) {
    let mut citations = Vec::new();
    if html {
        let mut headings = 0;
        let mut paragraphs = 0;
        let mut blocks = 0;
        for (depth, event, range) in
            events_with_depth(Parser::new_ext(body, Options::ENABLE_TABLES))
        {
            if depth != 0 {
                continue;
            }
            let (kind, number, level) = match event {
                Event::Start(Tag::Heading { level, .. }) => {
                    headings += 1;
                    ("heading", headings, Some(level as usize))
                }
                Event::Start(Tag::Paragraph) => {
                    paragraphs += 1;
                    ("paragraph", paragraphs, None)
                }
                Event::Start(_) => {
                    blocks += 1;
                    ("block", blocks, None)
                }
                _ => continue,
            };
            if citations.len() == MAX_LOCATIONS {
                return (citations, true);
            }
            citations.push(Citation {
                sha256: super::sha256(&body.as_bytes()[range.clone()]),
                kind,
                number,
                level,
                start_byte: offset + range.start,
                end_byte: offset + range.end,
            });
        }
    } else {
        let sep = if pdf { '\u{c}' } else { '\n' };
        let mut start_byte = offset;
        for (index, text) in body.split_terminator(sep).enumerate() {
            if citations.len() == MAX_LOCATIONS {
                return (citations, true);
            }
            let end_byte = start_byte + text.len();
            citations.push(Citation {
                kind: if pdf { "page" } else { "line" },
                sha256: super::sha256(text.as_bytes()),
                number: index + 1,
                start_byte,
                end_byte,
                level: None,
            });
            start_byte = end_byte + 1;
        }
    }
    (citations, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_preserves_blank_pdf_pages_and_caps_indices_without_cutting_text() {
        let (pages, capped) = locations("猫\u{c}\u{c}dog\u{c}", 9, true, false);
        assert!(!capped);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[1].start_byte, pages[1].end_byte);
        assert_eq!(
            (pages[2].number, pages[2].start_byte, pages[2].end_byte),
            (3, 14, 17)
        );
        let (lines, capped) = locations(&"x\n".repeat(MAX_LOCATIONS + 1), 0, false, false);
        assert_eq!(lines.len(), MAX_LOCATIONS);
        assert!(capped);
    }

    #[test]
    fn html_citation_limit_counts_whole_blocks_without_splitting_code() {
        let block = "```rust\nlet x = 1;\n\nlet y = 2;\n```\n\n";
        let body = format!("{block}{}", "Paragraph.\n\n".repeat(MAX_LOCATIONS - 1));
        let (entries, capped) = locations(&body, 0, false, true);
        assert!(!capped);
        assert_eq!(entries.len(), MAX_LOCATIONS);
        assert_eq!(entries[0].kind, "block");
        assert_eq!(body[..entries[0].end_byte].trim_end(), block.trim_end());
        let (more, capped) = locations(&format!("{body}Another paragraph."), 0, false, true);
        assert!(capped);
        assert_eq!(more.len(), MAX_LOCATIONS);
        assert_eq!(
            more.last().unwrap().end_byte,
            entries.last().unwrap().end_byte
        );
    }
}
