use std::borrow::Cow;

use pulldown_cmark::{Event, Options, Parser, Tag};

use super::MAX_PAGE_BYTES;
use crate::markdown::{
    events_with_depth, line_bounded_prefix, truncate_with_note, truncation_note,
};

pub(super) fn excerpt<'a>(body: &'a str, query: &str) -> Cow<'a, str> {
    if body.len() <= MAX_PAGE_BYTES {
        return Cow::Borrowed(body);
    }
    let mut terms = Vec::new();
    for word in query.split_whitespace().take(16) {
        let word = word
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        if (3..=128).contains(&word.len()) && !terms.contains(&word) {
            terms.push(word);
        }
    }
    let prefix = line_bounded_prefix(body, MAX_PAGE_BYTES);
    let head = prefix.to_lowercase();
    terms.retain(|word| !head.contains(word));
    if terms.is_empty() {
        return truncate_with_note(body, MAX_PAGE_BYTES);
    }
    // why-not: splitting on blank lines can lift part of a list or fenced code block out of context
    let mut best = None;
    let mut score = 0;
    for (depth, event, range) in events_with_depth(Parser::new_ext(body, Options::ENABLE_TABLES)) {
        if depth != 0
            || !matches!(event, Event::Start(Tag::Paragraph))
            || range.start < prefix.len()
            || range.len() > MAX_PAGE_BYTES / 2
        {
            continue;
        }
        let paragraph = body[range].trim_end();
        let lower = paragraph.to_lowercase();
        let hits = terms
            .iter()
            .filter(|term| lower.contains(term.as_str()))
            .count();
        if hits > score {
            best = Some(paragraph);
            score = hits;
            if score == terms.len() {
                break;
            }
        }
    }
    let Some(paragraph) = best else {
        return truncate_with_note(body, MAX_PAGE_BYTES);
    };
    let budget = MAX_PAGE_BYTES - paragraph.len();
    let start = line_bounded_prefix(body, budget);
    let Some((intro, _)) = start.rsplit_once("\n\n") else {
        return truncate_with_note(body, MAX_PAGE_BYTES);
    };
    if intro.contains("```") || intro.contains("~~~") {
        return truncate_with_note(body, MAX_PAGE_BYTES);
    }
    let note = truncation_note(intro.len() + paragraph.len(), body.len());
    Cow::Owned(format!("{intro}\n\n[…]\n\n{paragraph}\n\n{note}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_matches_are_selected_only_from_complete_paragraphs() {
        let page = format!(
            "Intro\n\n{}\n\n```\n秘密 Rust 評価\n```\n\nRust only\n\nRust 評価 evidence\n\nOther",
            "文".repeat(1700)
        );
        let result = excerpt(&page, "Rust 評価");
        assert!(result.contains("Intro\n\n[…]\n\nRust 評価 evidence"));
        assert!(!result.contains("秘密"));
        for query in ["Intro", "absent", "秘密"] {
            assert_eq!(
                excerpt(&page, query),
                truncate_with_note(&page, MAX_PAGE_BYTES)
            );
        }
    }
}
