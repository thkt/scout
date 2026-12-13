use super::super::{Extraction, blank};
use crate::markdown::events_with_depth;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use std::ops::Range;

#[derive(Debug, Serialize)]
pub(super) struct Citation {
    kind: &'static str,
    number: usize,
    sha256: String,
    start_byte: usize,
    end_byte: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<usize>,
}

pub(super) const MAX_LOCATIONS: usize = 4096;

pub(super) fn locations(
    body: &str,
    offset: usize,
    extraction: Extraction,
    first_page: usize,
) -> (Vec<Citation>, bool) {
    let (body, offset) = match extraction {
        Extraction::EmptyMain => return (Vec::new(), false),
        Extraction::GithubBlob
            if let Some((fence, rest)) = body.split_once('\n')
                && let Some((code, closing)) = rest.rsplit_once('\n')
                && fence == closing =>
        {
            (code, offset + fence.len() + 1)
        }
        _ => (body, offset),
    };
    let mut citations = Vec::new();
    let mut record = |kind, number, level, range: Range<usize>| {
        if citations.len() == MAX_LOCATIONS {
            return false;
        }
        citations.push(Citation {
            kind,
            number,
            level,
            start_byte: offset + range.start,
            end_byte: offset + range.end,
            sha256: super::sha256(&body.as_bytes()[range]),
        });
        true
    };
    if !matches!(
        extraction,
        Extraction::PlainText | Extraction::GithubBlob | Extraction::PdfText
    ) {
        let mut headings = 0;
        let mut paragraphs = 0;
        let mut blocks = 0;
        let mut events = events_with_depth(Parser::new_ext(body, Options::ENABLE_TABLES));
        while let Some((depth, event, range)) = events.next() {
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
                    let empty = events.by_ref().take_while(|(depth, _, _)| *depth != 0).all(
                        |(_, event, _)| match event {
                            Event::Start(Tag::Link { .. })
                            | Event::End(TagEnd::Link)
                            | Event::SoftBreak
                            | Event::HardBreak => true,
                            Event::Text(text) => blank(&text),
                            _ => false,
                        },
                    );
                    if empty {
                        continue;
                    }
                    ("paragraph", paragraphs, None)
                }
                Event::Start(_) => {
                    blocks += 1;
                    ("block", blocks, None)
                }
                _ => continue,
            };
            if !record(kind, number, level, range) {
                return (citations, true);
            }
        }
    } else {
        let (sep, kind, first) = if extraction == Extraction::PdfText {
            ('\u{c}', "page", first_page)
        } else {
            ('\n', "line", 1)
        };
        for (index, text) in body.split_terminator(sep).enumerate() {
            if extraction != Extraction::PdfText && blank(text) {
                continue;
            }
            let range = body.substr_range(text).expect("line or page in body");
            if !record(kind, index + first, None, range.into()) {
                return (citations, true);
            }
        }
    }
    (citations, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_joiners_alone_are_not_citations_but_emoji_stay_intact() {
        let body = "👩\u{200d}💻\n\n\u{200d}\n\n猫";
        for (extraction, number) in [(Extraction::PlainText, 5), (Extraction::Document, 3)] {
            let (entries, _) = locations(body, 0, extraction, 1);
            assert_eq!(entries.len(), 2);
            assert_eq!(body[..entries[0].end_byte].trim(), "👩\u{200d}💻");
            assert_eq!(entries[1].number, number);
        }
    }

    #[test]
    fn unlabelled_links_keep_their_paragraph_numbers_without_using_citation_slots() {
        let links = "\u{a0}\n\n[](one) [ ](two \"two\")\n\n";
        let body = format!(
            "{}猫 [](url)\n\n[doc](url)\n\n`[](code)`\n\n![](image)",
            links.repeat(MAX_LOCATIONS / 2)
        );
        let (entries, capped) = locations(&body, 0, Extraction::Document, 1);
        assert!(!capped);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].number, MAX_LOCATIONS + 1);
        assert_eq!(entries[0].start_byte, links.len() * (MAX_LOCATIONS / 2));
        assert_eq!(
            body[entries[0].start_byte..entries[0].end_byte].trim(),
            "猫 [](url)"
        );
    }

    #[test]
    fn blank_lines_keep_source_numbers_without_spending_citation_slots() {
        let body = format!("\n猫\n \t\n{}\n", "y\n".repeat(MAX_LOCATIONS - 1));
        let (lines, capped) = locations(&body, 9, Extraction::PlainText, 1);
        assert!(!capped);
        assert_eq!(lines.len(), MAX_LOCATIONS);
        assert_eq!(
            (lines[0].number, lines[0].start_byte, lines[0].end_byte),
            (2, 10, 13)
        );
        assert_eq!((lines[1].number, lines[1].start_byte), (4, 17));
        assert_eq!(lines.last().unwrap().number, MAX_LOCATIONS + 2);
    }

    #[test]
    fn evidence_preserves_blank_pdf_pages_and_caps_indices_without_cutting_text() {
        let (pages, capped) = locations("猫\u{c}\u{c}dog\u{c}", 9, Extraction::PdfText, 1);
        assert!(!capped);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[1].start_byte, pages[1].end_byte);
        assert_eq!(
            (pages[2].number, pages[2].start_byte, pages[2].end_byte),
            (3, 14, 17)
        );
        let (lines, capped) = locations(
            &"x\n".repeat(MAX_LOCATIONS + 1),
            0,
            Extraction::PlainText,
            1,
        );
        assert_eq!(lines.len(), MAX_LOCATIONS);
        assert!(capped);
    }

    #[test]
    fn html_citation_limit_counts_whole_blocks_without_splitting_code() {
        let block = "```rust\nlet x = 1;\n\nlet y = 2;\n```\n\n";
        let body = format!("{block}{}", "Paragraph.\n\n".repeat(MAX_LOCATIONS - 1));
        let (entries, capped) = locations(&body, 0, Extraction::Document, 1);
        assert!(!capped);
        assert_eq!(entries.len(), MAX_LOCATIONS);
        assert_eq!(entries[0].kind, "block");
        assert_eq!(body[..entries[0].end_byte].trim_end(), block.trim_end());
        let (more, capped) = locations(
            &format!("{body}Another paragraph."),
            0,
            Extraction::Document,
            1,
        );
        assert!(capped);
        assert_eq!(more.len(), MAX_LOCATIONS);
        assert_eq!(
            more.last().unwrap().end_byte,
            entries.last().unwrap().end_byte
        );
    }
}
