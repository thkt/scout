use std::collections::HashMap;

struct MentionSpan<'a> {
    user_id: &'a str,
    label: Option<&'a str>,
    start: usize,
    end: usize,
}

fn parse_mentions(text: &str) -> Vec<MentionSpan<'_>> {
    let mut spans = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find("<@") {
        let abs_start = search_from + rel;
        let after = abs_start + 2;
        let Some(rel_end) = text[after..].find('>') else {
            break;
        };
        let abs_end = after + rel_end + 1;
        let inner = &text[after..after + rel_end];
        let (user_id, label) = match inner.split_once('|') {
            Some((id, label)) => (id, Some(label).filter(|l| !l.is_empty())),
            None => (inner, None),
        };
        if user_id.is_empty() || user_id.chars().any(|c| c.is_whitespace() || c == '<') {
            search_from = abs_end;
            continue;
        }
        spans.push(MentionSpan {
            user_id,
            label,
            start: abs_start,
            end: abs_end,
        });
        search_from = abs_end;
    }
    spans
}

pub(in crate::slack) fn mention_ids(text: &str) -> impl Iterator<Item = &str> {
    parse_mentions(text).into_iter().map(|span| span.user_id)
}

pub(in crate::slack) fn resolved_display_name<'a>(
    users: &'a HashMap<String, String>,
    user_id: &str,
) -> Option<&'a str> {
    users
        .get(user_id)
        .map(String::as_str)
        .filter(|name| !name.is_empty())
}

pub(in crate::slack) fn substitute_mentions(text: &str, cache: &HashMap<String, String>) -> String {
    let spans = parse_mentions(text);
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for span in &spans {
        out.push_str(&text[pos..span.start]);
        out.push('@');
        out.push_str(
            resolved_display_name(cache, span.user_id)
                .or(span.label)
                .unwrap_or(span.user_id),
        );
        pos = span.end;
    }
    out.push_str(&text[pos..]);
    out
}

#[cfg(test)]
mod mention_tests;
