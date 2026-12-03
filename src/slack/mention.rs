use std::collections::HashMap;

struct Mention<'a> {
    prefix: &'a str,
    user_id: &'a str,
    label: Option<&'a str>,
}

fn mention(chunk: &str) -> Option<Mention<'_>> {
    let (prefix, inner) = chunk.strip_suffix('>')?.split_once("<@")?;
    let (user_id, label) = inner.split_once('|').unwrap_or((inner, ""));
    if user_id.is_empty() || user_id.chars().any(|c| c.is_whitespace() || c == '<') {
        return None;
    }
    Some(Mention {
        prefix,
        user_id,
        label: (!label.is_empty()).then_some(label),
    })
}

pub(in crate::slack) fn mention_ids(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('>')
        .filter_map(mention)
        .map(|m| m.user_id)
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

pub(in crate::slack) fn substitute_mentions(
    mut text: String,
    cache: &HashMap<String, String>,
) -> String {
    let start = text.find("<@").unwrap_or(text.len());
    for chunk in text.split_off(start).split_inclusive('>') {
        if let Some(m) = mention(chunk) {
            text.push_str(m.prefix);
            text.push('@');
            text.push_str(
                resolved_display_name(cache, m.user_id)
                    .or(m.label)
                    .unwrap_or(m.user_id),
            );
        } else {
            text.push_str(chunk);
        }
    }
    text
}

#[cfg(test)]
mod mention_tests;
