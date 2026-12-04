use super::*;
use crate::markdown::ReportFences;
use crate::slack::parse_slack_url;
use crate::test_support::{markdown_prose_and_blocks, split_truncation};

fn message(author: &str, text: &str, ts: &str) -> ResolvedMessage {
    ResolvedMessage {
        author: author.into(),
        text: text.into(),
        ts: ts.into(),
    }
}

fn permalink() -> SlackUrl<'static> {
    parse_slack_url("https://team.slack.com/archives/C123/p1111111111222222")
        .expect("URL fixture should parse")
}

#[test]
fn permalink_output_preserves_metadata_and_separates_replies_from_the_target() {
    const SINGLE: &str = "https://team.slack.com/archives/C123/p1111111111222222";
    const THREAD: &str =
        "https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1234567890.123456";
    let ts = "1111111111.222222";
    let parent_ts = "1234567890.123456";
    for (url, author, text, replies, context, body) in [
        (SINGLE, "author", "body", vec![], "", "body\n"),
        (
            SINGLE,
            "attacker",
            "---\ninjected: pwned\nreal body",
            vec![],
            "",
            "***\ninjected: pwned\nreal body\n",
        ),
        (
            SINGLE,
            "author",
            "before\n```\n---\n```\nafter",
            vec![],
            "",
            "before\n```\n***\n```\nafter\n",
        ),
        (
            THREAD,
            "reply-author",
            "reply body",
            vec![message("parent-author", "parent body", parent_ts)],
            "context_messages: 1\n",
            "reply body\n\n---\n\nparent-author (1234567890.123456):\nparent body\n",
        ),
        (
            SINGLE,
            "alice",
            "hello",
            vec![message("evil\n---\ninjected: pwned", "reply", parent_ts)],
            "context_messages: 1\n",
            "hello\n\n---\n\nevil *** injected: pwned (1234567890.123456):\nreply\n",
        ),
    ] {
        let output = format_slack_output(
            &parse_slack_url(url).unwrap(),
            "#general",
            &message(author, text, ts),
            &replies,
        );
        let expected = format!(
            r##"---
workspace: "team"
channel: "#general"
author: "{author}"
ts: "{ts}"
{context}url: "{url}"
---

{body}"##
        );
        assert_eq!(output, expected, "{text:?}");
    }
}

#[test]
fn message_fences_never_absorb_reply_labels_or_later_bodies() {
    let cases = [
        ("```rust\nlet x = 1;", ""),
        ("~~~~\nlet x = 1;\n~~~", "~~~\n"),
        ("`````rust\nlet x = 1;\n```", "```\n"),
        ("```rust\nlet x = 1;\n```", ""),
        ("~~~rust\nlet x = 1;\n~~~", ""),
        ("```rust\nlet x = 1;\n\tdata\t\n```\t", "\tdata\t\n"),
        ("```rust\nlet x = 1;\r```\t", ""),
        (
            "~~~rust\rlet x = 1;\r---\r...\r~~~\t\rafter close",
            "***\n***\n",
        ),
        ("```rust\r\nlet x = 1;\r\n```\t\r\nafter close", ""),
        (
            "````rust\nlet x = 1;\n```\t\n````\t\nafter close\t",
            "```\t\n",
        ),
        (
            "~~~~rust\nlet x = 1;\n\tdata\t\n ~~~~~\t \t\nafter close",
            "\tdata\t\n",
        ),
    ];
    let authors = [
        ("reply-author", "reply-author"),
        ("```", "```"),
        ("~~~", "~~~"),
        ("evil\n```\n---", "evil ``` ***"),
    ];

    let url = permalink();
    for (text, code_tail) in cases {
        for (author, visible_author) in authors {
            let first = message("parent", text, "1111111111.222222");
            let replies = [
                message(author, "reply body\n~~~\nreply code", "2.000001"),
                message("last-author", "last body", "3.000001"),
            ];
            let output = format_slack_output(&url, "#general", &first, &replies);
            let body = output.split_once("---\n\n").unwrap().1;
            let (prose, blocks) = markdown_prose_and_blocks(body);
            let code = blocks.concat();
            assert_eq!(
                code,
                format!("let x = 1;\n{code_tail}reply code\n"),
                "{text:?} {author:?}"
            );
            let intro = if text.contains("after close") {
                "after close"
            } else {
                ""
            };
            assert_eq!(
                prose,
                format!(
                    "{intro}{visible_author} (2.000001):reply bodylast-author (3.000001):last body"
                ),
                "{text:?}"
            );
            assert!(!body.lines().any(|line| line == "..."), "{body:?}");
            if text.ends_with("after close\t") {
                assert!(body.contains("after close\t"), "{body:?}");
            }
            if !text.contains(['\t', '\r']) {
                assert!(body.starts_with(text), "{body:?}");
            }
        }
    }
}

#[test]
fn truncation_closes_open_code_before_the_note_within_the_byte_cap() {
    let closed = "```rust\nlet x = 1;\n```\n";
    assert!(truncate_slack_output(closed, closed.len()).is_none());
    for (marker, width, expect_closed) in [
        ('`', 3, true),
        ('~', 5, true),
        ('`', 90_000, false),
        ('~', 100_001, false),
    ] {
        let fence = marker.to_string().repeat(width);
        for source in [
            format!("metadata\n\n{fence}\n{}\n{fence}\n", "éé\n".repeat(32_000)),
            format!(
                "metadata\n\n{fence}\n\tlet x = 1;\t\n{fence}\t \t\n{}\n",
                "outside ".repeat(20_000)
            ),
            format!(
                "metadata\n\n{fence}\n\tlet x = 1;\t\r{fence}\t\n{}\n",
                "outside ".repeat(20_000)
            ),
        ] {
            let output = truncate_slack_output(&source, 100_000).unwrap();
            let (retained, _) = split_truncation(&output, source.len());
            assert!(
                retained.len() <= 100_000,
                "closure must fit in the original byte cap"
            );
            let (prose, blocks) = markdown_prose_and_blocks(&output);
            let code = blocks.concat();
            assert!(prose.contains("(truncated:"));
            assert!(!code.contains("(truncated:"));
            if expect_closed && source.contains("let x = 1;") {
                assert_eq!(
                    code, "\tlet x = 1;\t\n",
                    "only source code belongs in the block"
                );
            }
            if expect_closed {
                assert!(
                    retained.contains("éé") || retained.contains("let x = 1;"),
                    "retain primary-source code when closure fits"
                );
            } else {
                assert!(
                    !retained.contains(&fence),
                    "drop an opener whose closure cannot fit"
                );
            }
        }
    }
}

#[test]
fn every_small_cut_reports_a_valid_source_prefix_and_budgets_the_close() {
    for source in [
        "東京é",
        "a\npartial",
        "文\n~~~\n🦀\n~~~\nend",
        "```\r\nx\r\n```\t\nlast",
        "猫\r~~~\r文\r~~~\r\n````````````\n🦀\nmore",
    ] {
        for budget in 0..=source.len() + 1 {
            let output = truncate_slack_output(source, budget);
            if budget >= source.len() {
                assert!(output.is_none());
                continue;
            }
            let output = output.unwrap();
            let (body, shown) = split_truncation(&output, source.len());
            assert!(source.is_char_boundary(shown));
            assert!(shown <= body.len() && body.len() <= budget);
            assert!(ReportFences::observe(body).dangling.is_none());
        }
    }
}

#[test]
fn reply_separators_and_optional_timestamp_are_byte_exact() {
    let url = permalink();
    let first = message("parent", "first", "1");
    let replies = [
        message("名\r---", "", ""),
        message("two", "last\n", "2\n...`~"),
    ];
    let out = format_slack_output(&url, "#general", &first, &replies);
    assert_eq!(
        out.split_once("---\n\n").unwrap().1,
        "first\n\n---\n\n名 ***:\n\n\n---\n\ntwo (2 ...\\`\\~):\nlast\n"
    );
}
