use std::collections::HashMap;
use std::fmt::Write;
use std::iter::repeat_n;

use serde::Deserialize;
use tracing::{debug, warn};

use super::{SlackUrl, resolved_display_name, substitute_mentions};
use crate::markdown::{ReportFences, line_bounded_prefix, normalize_lone_cr, truncation_note};
use crate::yaml::{neutralize_yaml_markers, write_yaml_str};

#[derive(Deserialize)]
pub(in crate::slack) struct Message {
    pub(in crate::slack) user: Option<String>,
    #[serde(default)]
    pub(in crate::slack) text: String,
    pub(in crate::slack) ts: Option<String>,
    pub(in crate::slack) reply_count: Option<u32>,
}

pub(in crate::slack) struct ResolvedMessage {
    pub(in crate::slack) author: String,
    pub(in crate::slack) text: String,
    pub(in crate::slack) ts: String,
}

pub(in crate::slack) fn resolve_messages(
    messages: &[Message],
    users: &HashMap<String, String>,
) -> Vec<ResolvedMessage> {
    let mut resolved = Vec::with_capacity(messages.len());
    for msg in messages {
        let author = match &msg.user {
            Some(uid) => resolved_display_name(users, uid)
                .map(str::to_owned)
                .unwrap_or_else(|| uid.clone()),
            None => {
                debug!("msg.user is None, falling back to \"(no author)\"");
                "(no author)".into()
            }
        };
        let text = substitute_mentions(&msg.text, users);
        let ts = match &msg.ts {
            Some(t) => t.clone(),
            None => {
                warn!("msg.ts is None, falling back to empty string");
                String::new()
            }
        };
        resolved.push(ResolvedMessage { author, text, ts });
    }
    resolved
}

pub(in crate::slack) fn format_slack_output(
    slack_url: &SlackUrl,
    channel_name: &str,
    first: &ResolvedMessage,
    replies: &[ResolvedMessage],
) -> String {
    let mut out = String::from("---\n");
    write_yaml_str(&mut out, "workspace", &slack_url.workspace);
    write_yaml_str(&mut out, "channel", channel_name);
    write_yaml_str(&mut out, "author", &first.author);
    write_yaml_str(&mut out, "ts", &slack_url.ts);
    if !replies.is_empty() {
        let _ = writeln!(out, "context_messages: {}", replies.len());
    }
    write_yaml_str(&mut out, "url", &slack_url.raw_url);
    out.push_str("---\n\n");

    out.push_str(&finish_message(&first.text));

    for msg in replies {
        let ts_suffix = if msg.ts.is_empty() {
            String::new()
        } else {
            format!(" ({})", reply_label(&msg.ts))
        };
        out.push_str(&format!(
            "\n\n---\n\n{}{}:\n{}",
            reply_label(&msg.author),
            ts_suffix,
            finish_message(&msg.text)
        ));
    }

    if !out.ends_with('\n') {
        out.push('\n');
    }

    out
}

fn finish_message(text: &str) -> String {
    let text = normalize_lone_cr(text);
    let mut out = neutralize_yaml_markers(&text);
    let fences = ReportFences::observe(&out);
    out = fences.normalize_closing_tabs(out.into()).into_owned();
    if let Some((_, marker, width)) = fences.dangling {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.extend(repeat_n(marker, width));
    }
    out
}

fn reply_label(text: &str) -> String {
    let mut out = String::new();
    for c in neutralize_yaml_markers(text).chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            '\\' | '`' | '~' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn truncate_slack_output(source: &str, max_bytes: usize) -> Option<String> {
    if source.len() <= max_bytes {
        return None;
    }
    let mut end = line_bounded_prefix(source, max_bytes).len();
    let fences = loop {
        let fences = ReportFences::observe(&source[..end]);
        let Some((start, _, width)) = fences.dangling else {
            break fences;
        };
        let overhead = width.saturating_add(2);
        if overhead <= max_bytes.saturating_sub(end) {
            break fences;
        }
        let reduced = line_bounded_prefix(source, max_bytes.saturating_sub(overhead)).len();
        end = start.max(reduced);
    };
    let mut out = fences
        .normalize_closing_tabs(normalize_lone_cr(&source[..end]))
        .into_owned();
    if let Some((_, marker, width)) = fences.dangling {
        out.push('\n');
        out.extend(repeat_n(marker, width));
        out.push('\n');
    }
    out.push_str(&truncation_note(end, source.len()));
    Some(out)
}

#[cfg(test)]
mod format_tests;
#[cfg(test)]
mod resolve_messages_tests;
#[cfg(test)]
mod frontmatter_tests {
    use super::{ResolvedMessage, format_slack_output};
    use crate::slack::parse_slack_url;

    #[test]
    fn a_message_without_replies_omits_context_messages_so_its_absence_marks_a_non_thread() {
        let slack_url = parse_slack_url("https://team.slack.com/archives/C123/p1111111111222222")
            .expect("URL fixture should parse");
        let only = ResolvedMessage {
            author: "author".into(),
            text: "body".into(),
            ts: "1111111111.222222".into(),
        };

        let output = format_slack_output(&slack_url, "#general", &only, &[]);

        let expected = "\
---
workspace: \"team\"
channel: \"#general\"
author: \"author\"
ts: \"1111111111.222222\"
url: \"https://team.slack.com/archives/C123/p1111111111222222\"
---

body
";
        assert_eq!(output, expected);
    }
}
