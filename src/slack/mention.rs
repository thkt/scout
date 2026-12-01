use std::collections::HashMap;
use std::iter::from_fn;

struct MentionSpan<'a> {
    user_id: &'a str,
    label: Option<&'a str>,
    start: usize,
    end: usize,
}

fn parse_mentions(text: &str) -> impl Iterator<Item = MentionSpan<'_>> {
    let mut cursor = 0;
    from_fn(move || {
        let start = cursor + text[cursor..].find("<@")?;
        let inner_start = start + 2;
        let close = inner_start + text[inner_start..].find('>')?;
        cursor = close + 1;
        let inner = &text[inner_start..close];
        let (user_id, label) = inner.split_once('|').unwrap_or((inner, ""));
        Some(MentionSpan {
            user_id,
            label: (!label.is_empty()).then_some(label),
            start,
            end: cursor,
        })
    })
    .filter(|span| {
        !span.user_id.is_empty() && !span.user_id.chars().any(|c| c.is_whitespace() || c == '<')
    })
}

pub(in crate::slack) fn mention_ids(text: &str) -> impl Iterator<Item = &str> {
    parse_mentions(text).map(|span| span.user_id)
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
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for span in parse_mentions(text) {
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
