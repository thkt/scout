use std::borrow::Cow;
use std::mem;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};

use super::MAX_PAGE_BYTES;
use crate::markdown::{
    ReportFences, events_with_depth, line_bounded_prefix, truncate_with_note, truncation_note,
};

fn search_text(markdown: &str) -> String {
    if !markdown.contains('[') {
        return markdown.to_lowercase();
    }
    let mut visible = String::new();
    for event in Parser::new(markdown) {
        if let Event::Text(text) | Event::Code(text) = event {
            visible.push_str(&text);
            visible.push(' ');
        }
    }
    visible.to_lowercase()
}

fn passages(
    body: &str,
    query: &str,
    phrase_size: usize,
    prefix: &str,
    ends: &mut Vec<usize>,
) -> Option<(Range<usize>, Option<Range<usize>>)> {
    ends.clear();
    let words = query.split_whitespace().take(16).collect::<Vec<_>>();
    let mut terms = Vec::new();
    for size in 1..=phrase_size {
        for phrase in words.windows(size) {
            let term = phrase
                .join(" ")
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if (3..=128).contains(&term.len()) && !terms.contains(&term) {
                terms.push(term);
            }
        }
    }
    let mut previous = None;
    let mut section = 0;
    let mut heading = None;
    let mut best = None;
    let mut second = None;
    let mut score = (0, 0, 0);
    let mut selected_section = 0;
    let mut unseen = None;
    let mut blocks = events_with_depth(Parser::new_ext(body, Options::ENABLE_TABLES))
        .filter(|(depth, event, _)| *depth == 0 && !matches!(event, Event::End(_)))
        .peekable();
    while let Some((_, event, range)) = blocks.next() {
        let prior = previous.take();
        if matches!(event, Event::Start(Tag::CodeBlock(_))) {
            section = range.start;
        }
        if matches!(event, Event::Start(Tag::Heading { .. })) {
            section = range.start;
            heading = Some(range.start);
            continue;
        }
        if range.end <= prefix.len() {
            ends.push(range.end);
        }
        if !matches!(event, Event::Start(Tag::Paragraph)) {
            heading = None;
            continue;
        }
        let paragraph = body[range.clone()].trim_end();
        let mut end = range.end;
        if let Some((_, Event::Start(next), block)) = blocks.peek()
            && block.end - range.start <= MAX_PAGE_BYTES / 2
        {
            let follows = match next {
                Tag::CodeBlock(CodeBlockKind::Fenced(_)) => {
                    ReportFences::observe(&body[block.clone()])
                        .dangling
                        .is_none()
                }
                Tag::BlockQuote(_) => paragraph.ends_with([':', '：']),
                Tag::Paragraph => {
                    paragraph.starts_with("`-")
                        && paragraph.ends_with('`')
                        && !body[block.clone()].starts_with("`-")
                }
                _ => false,
            };
            if follows {
                end = block.end;
            }
        }
        previous = Some(range.start);
        if end <= prefix.len() || end - range.start > MAX_PAGE_BYTES / 2 {
            continue;
        }
        let mut subject = range.start;
        let mut direct = search_text(&body[subject..end]);
        if let Some(p) = prior
            && end == range.end
            && end - p <= MAX_PAGE_BYTES / 2
            && !paragraph.starts_with("`-")
        {
            let left = search_text(&body[p..range.start]);
            if terms
                .iter()
                .any(|t| left.contains(t) && !direct.contains(t))
                && terms
                    .iter()
                    .any(|t| direct.contains(t) && !left.contains(t))
            {
                subject = p;
                direct = search_text(&body[subject..end]);
            }
        }
        let start = heading
            .filter(|&h| end - h <= MAX_PAGE_BYTES / 2)
            .unwrap_or(subject);
        let missing = unseen.get_or_insert_with(|| {
            let head = search_text(&body[..start.min(prefix.len())]);
            terms
                .iter()
                .filter(|word| !head.contains(word.as_str()))
                .collect::<Vec<_>>()
        });
        if missing.is_empty() {
            break;
        }
        let context = search_text(&body[start..subject]);
        let present = |term: &str| direct.contains(term) || context.contains(term);
        let fresh = missing.iter().filter(|term| present(term)).count();
        if fresh == 0 {
            continue;
        }
        let hits = missing
            .iter()
            .filter(|t| direct.contains(t.as_str()))
            .count();
        let rank = (fresh, hits, terms.iter().filter(|t| present(t)).count());
        if rank > score {
            score = rank;
            selected_section = section;
            best = Some(start..end);
            second = None;
        } else if rank == score
            && hits > 0
            && section == selected_section
            && let Some(first) = &best
            && second.is_none()
            && subject >= first.end
            && first.len() + end - subject <= MAX_PAGE_BYTES / 2
        {
            second = Some(subject..end);
        }
    }
    Some((best?, second))
}

pub(super) fn excerpt<'a, 'q>(
    body: &'a str,
    queries: impl IntoIterator<Item = &'q str>,
) -> Cow<'a, str> {
    if body.len() <= MAX_PAGE_BYTES {
        return Cow::Borrowed(body);
    }
    let prefix = line_bounded_prefix(body, MAX_PAGE_BYTES);
    let mut ends = Vec::new();
    let mut matches = queries
        .into_iter()
        .enumerate()
        .filter_map(|(i, q)| passages(body, q, if i == 0 { 1 } else { 3 }, prefix, &mut ends));
    let Some((mut first, mut second)) = matches.next() else {
        return truncate_with_note(body, MAX_PAGE_BYTES);
    };
    for (other, _) in matches {
        if (first.end <= other.start || other.end <= first.start)
            && first.len() + other.len() <= MAX_PAGE_BYTES / 2
        {
            second = Some(other);
            break;
        }
    }
    if let Some(next) = &mut second
        && next.start < first.start
    {
        mem::swap(&mut first, next);
    }
    let start = first.start;
    let mut passage = Cow::Borrowed(body[first.clone()].trim_end());
    let mut shown = passage.len();
    if let Some(next) = second {
        if body[first.end..next.start].trim().is_empty() {
            passage = Cow::Borrowed(body[start..next.end].trim_end());
            shown = passage.len();
        } else {
            let tail = body[next].trim_end();
            shown += tail.len();
            passage = Cow::Owned(format!("{passage}\n\n[…]\n\n{tail}"));
        }
    }
    let budget = start.min(MAX_PAGE_BYTES - shown);
    let Some(end) = ends.into_iter().rev().find(|&end| end <= budget) else {
        return truncate_with_note(body, MAX_PAGE_BYTES);
    };
    let intro = body[..end].trim_end();
    let note = truncation_note(intro.len() + shown, body.len());
    Cow::Owned(format!("{intro}\n\n[…]\n\n{passage}\n\n{note}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operation_description_beats_an_incidental_command_in_an_example() {
        let rule = "###### `sync` [path]\n\nCopy files.\n\nOn conflict, tool keeps both files.";
        let page = format!(
            "tool sync\n\n{}\n\n{rule}\n\n###### reset\n\nClear state.\n\n## Examples\n\nOn a rename conflict, run:\n\n```\ntool rename\ntool sync\n```",
            "x".repeat(4600)
        );
        let result = excerpt(&page, ["tool sync conflict"]);
        assert!(result.contains(rule));
        assert!(!result.contains("rename"));
    }

    #[test]
    fn keeps_the_condition_in_the_next_paragraph_with_its_subject() {
        let rule =
            "The upload probe checks the response.\n\nOnly accepted responses count as success.";
        let page = format!(
            "Probe success\n\n{}\n\n{rule}\n\n## Other\n\nThe download probe resembles the upload probe.",
            "x".repeat(4600)
        );
        let result = excerpt(&page, ["upload probe success"]);
        assert!(result.contains(rule));
        assert!(!result.contains("download"));
    }

    #[test]
    fn a_followup_phrase_can_be_new_even_when_its_words_are_in_the_intro() {
        let page = format!(
            "Studio. Change the view. Find out more about preview mode.\n\n{}\n\n## Saving\n\nSaving keeps preview mode enabled.\n\n## Editing\n\nStudio supports this mode.\n\nChange out of preview mode with:\n\n> `edit`",
            "x".repeat(4600)
        );
        let result = excerpt(
            &page,
            ["saving preview", "studio change out of preview mode"],
        );
        assert!(result.contains("Saving keeps"));
        assert!(result.contains("> `edit`"));
    }

    #[test]
    fn later_matches_are_selected_only_from_complete_paragraphs() {
        let page = format!(
            "Intro\n\n{}\n\n```\n秘密 Rust 評価\n```\n\nRust only\n\nRust 評価 evidence\n\nOther",
            "文".repeat(1700)
        );
        let result = excerpt(&page, ["Rust 評価"]);
        assert!(result.contains("Intro\n\n[…]\n\nRust 評価 evidence"));
        assert!(!result.contains("秘密"));
        for query in ["", "Intro", "absent", "秘密"] {
            assert_eq!(
                excerpt(&page, [query]),
                truncate_with_note(&page, MAX_PAGE_BYTES)
            );
        }
    }

    #[test]
    fn keeps_the_explanation_and_complete_example_after_earlier_fences() {
        let intro = "Intro\n\n~~~js\nfirst()\n\n~~~";
        let example = "Choose a framework.\n\n```jsx\n<Widget mode=\"react\" />\n\n```";
        let page = format!("{intro}\n\n{}\n\n{example}\n\nUnrelated", "x".repeat(4600));
        let result = excerpt(&page, ["Widget react"]);
        assert!(result.contains(&format!("{intro}\n\n[…]\n\n{example}")));
        assert!(!result.contains("Unrelated"));
        for suffix in ["```\nWidget react", "> Widget react", "- Widget react"] {
            let page = format!("Intro\n\n{}\n\nExplanation.\n\n{suffix}", "x".repeat(4600));
            assert_eq!(
                excerpt(&page, ["Widget react"]),
                truncate_with_note(&page, MAX_PAGE_BYTES)
            );
        }
    }

    #[test]
    fn a_matching_heading_at_the_cutoff_keeps_its_first_paragraph() {
        let section = "## Cancellation safety\n\nDropping a future must be a no-op.";
        let page = format!("Intro\n\n{}\n\n{section}\n\nUnrelated", "x".repeat(4460));
        let result = excerpt(&page, ["cancellation safety"]);
        assert!(result.contains(section));
        assert!(!result.contains("Unrelated"));
    }

    #[test]
    fn prefers_instructions_over_a_matching_heading_with_only_a_label() {
        let page = format!(
            "Intro\n\n{}\n\n## 画像の幅\n\n拡張機能\n\n画像の幅は `=250x` で指定します。",
            "x".repeat(4600)
        );
        assert!(excerpt(&page, ["画像 幅"]).contains("=250x"));
    }

    #[test]
    fn keeps_the_section_label_and_example_even_if_only_the_prose_matches() {
        let section = "## Images\n\nEditor extension\n\nSet the width after the URL.\n\n~~~md\n![](pic.png =80x)\n~~~";
        let page = format!(
            "Intro\n\n{}\n\n{section}\n\n## Other\n\nIgnored",
            "x".repeat(4600)
        );
        let result = excerpt(&page, ["Images width"]);
        assert!(result.contains(section));
        assert!(!result.contains("Ignored"));
    }

    #[test]
    fn keeps_two_matching_passages_in_order_without_lifting_a_list_or_crossing_sections() {
        let page = format!(
            "Intro\n\n{}\n\n## Rules\n\nSafe restart depends on the operation.\n\n- {}\n\nSafe restart requires no state change.\n\n## Other\n\nSafe restart elsewhere.",
            "x".repeat(4600),
            "y".repeat(3000)
        );
        let result = excerpt(&page, ["safe restart"]);
        assert!(result.contains(
            "depends on the operation.\n\n[…]\n\nSafe restart requires no state change."
        ));
        assert!(!result.contains("elsewhere"));
        assert!(!result.contains("yyy"));
    }

    #[test]
    fn link_destinations_do_not_outscore_visible_instructions() {
        let page = format!(
            "Intro\n\n{}\n\n[](https://example.org/alpha/beta)\n\nAlpha is required.",
            "x".repeat(4600)
        );
        let result = excerpt(&page, ["alpha beta"]);
        assert!(result.contains("Alpha is required."));
        assert!(!result.contains("example.org"));
    }

    #[test]
    fn a_complete_example_does_not_pull_in_another_operation() {
        let page = format!(
            "Intro\n\n{}\n\nShared option.\n\n~~~\nfirst()\n~~~\n\nAnother shared option.\n\n~~~\nsecond()\n~~~",
            "x".repeat(4600)
        );
        let result = excerpt(&page, ["shared option"]);
        assert!(result.contains("first()"));
        assert!(!result.contains("second()"));
    }

    #[test]
    fn a_term_seen_in_the_intro_still_disambiguates_later_matches() {
        let page = format!(
            "Empty strings\n\n{}\n\nTrailing spaces.\n\n## Delimiters\n\nTrailing empty fields are omitted.",
            "x".repeat(4600)
        );
        assert!(excerpt(&page, ["trailing empty"]).contains("fields are omitted"));
    }

    #[test]
    fn an_option_and_its_condition_stay_together() {
        let section = "`--verify-output`\n\nThe target must be offline.";
        let page = format!(
            "Intro\n\n{}\n\n{section}\n\n`--unrelated`\n\nOther.",
            "x".repeat(4600)
        );
        let result = excerpt(&page, ["verify-output"]);
        assert!(result.contains(section));
        assert!(!result.contains("--unrelated"));
    }

    #[test]
    fn keeps_a_quoted_command_with_its_introduction() {
        let section = "Change the journal with this command:\n\n> ```\n> MODE=OFF;\n> ```";
        let page = format!("Intro\n\n{}\n\n{section}\n\nOther", "x".repeat(4600));
        assert!(excerpt(&page, ["change journal"]).contains(section));
    }
}
