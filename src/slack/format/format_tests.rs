use super::*;
use crate::markdown::ReportFences;
use crate::slack::parse_slack_url;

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
fn reply_permalink_renders_the_reply_first_and_the_parent_as_context() {
    let slack_url = parse_slack_url(
        "https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1234567890.123456",
    )
    .expect("URL fixture should parse");
    let reply = message("reply-author", "reply body", "1111111111.222222");
    let parent = message("parent-author", "parent body", "1234567890.123456");
    let output = format_slack_output(&slack_url, "#general", &reply, &[parent]);
    let expected = "\
---
workspace: \"team\"
channel: \"#general\"
author: \"reply-author\"
ts: \"1111111111.222222\"
context_messages: 1
url: \"https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1234567890.123456\"
---

reply body

---

parent-author (1234567890.123456):
parent body
";
    assert_eq!(output, expected);
}

#[test]
fn body_cannot_inject_yaml_document_marker() {
    let slack_url = permalink();
    let first = message(
        "attacker",
        "---\ninjected: pwned\nreal body",
        "1111111111.222222",
    );
    let output = format_slack_output(&slack_url, "#general", &first, &[]);

    let body = output
        .split("---\n\n")
        .nth(1)
        .expect("body follows the frontmatter close delimiter");
    assert!(
        !body.lines().any(|l| l == "---" || l == "..."),
        "untrusted body must not introduce a bare YAML document marker, got:\n{output}"
    );
    assert!(
        body.contains("injected: pwned"),
        "body content is preserved (only the marker line is rewritten):\n{output}"
    );
}

#[test]
fn reply_author_cannot_inject_yaml_document_marker() {
    let slack_url = permalink();
    let first = message("alice", "hello", "1111111111.222222");
    let reply = message("evil\n---\ninjected: pwned", "reply", "1234567890.123456");
    let output = format_slack_output(&slack_url, "#general", &first, &[reply]);

    let bare_markers = output
        .lines()
        .filter(|l| *l == "---" || *l == "...")
        .count();
    assert_eq!(
        bare_markers, 3,
        "expected 2 frontmatter delimiters + 1 reply separator and no injected marker, got:\n{output}"
    );
}

#[test]
fn fenced_body_marker_is_rewritten_even_inside_closed_fence() {
    let slack_url = permalink();
    let first = message(
        "author",
        "before\n```\n---\n```\nafter",
        "1111111111.222222",
    );
    let output = format_slack_output(&slack_url, "#general", &first, &[]);

    let body = output
        .split("---\n\n")
        .nth(1)
        .expect("body follows the frontmatter close delimiter");
    assert_eq!(body, "before\n```\n***\n```\nafter\n");
}

#[test]
fn message_fences_never_absorb_reply_labels_or_later_bodies() {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    #[derive(Default)]
    struct FenceCase {
        text: &'static str,
        code_contains: &'static [&'static str],
        code_excludes: &'static [&'static str],
        prose_contains: &'static [&'static str],
        body_contains: &'static [&'static str],
        source_kept_verbatim: bool,
    }
    const TABBED_CODE_EXCLUDES: &[&str] = &["```\t", "~~~~~\t"];
    let cases = [
        FenceCase {
            text: "```rust\nlet x = 1;",
            ..FenceCase::default()
        },
        FenceCase {
            text: "~~~~\nlet x = 1;\n~~~",
            ..FenceCase::default()
        },
        FenceCase {
            text: "`````rust\nlet x = 1;\n```",
            source_kept_verbatim: true,
            ..FenceCase::default()
        },
        FenceCase {
            text: "```rust\nlet x = 1;\n```",
            source_kept_verbatim: true,
            ..FenceCase::default()
        },
        FenceCase {
            text: "~~~rust\nlet x = 1;\n~~~",
            source_kept_verbatim: true,
            ..FenceCase::default()
        },
        FenceCase {
            text: "```rust\nlet x = 1;\n\tdata\t\n```\t",
            code_contains: &["\tdata\t\n"],
            code_excludes: TABBED_CODE_EXCLUDES,
            ..FenceCase::default()
        },
        FenceCase {
            text: "```rust\nlet x = 1;\r```\t",
            ..FenceCase::default()
        },
        FenceCase {
            text: "~~~rust\rlet x = 1;\r---\r...\r~~~\t\rafter close",
            code_contains: &["***"],
            code_excludes: &["---"],
            prose_contains: &["after close"],
            ..FenceCase::default()
        },
        FenceCase {
            text: "```rust\r\nlet x = 1;\r\n```\t\r\nafter close",
            prose_contains: &["after close"],
            ..FenceCase::default()
        },
        FenceCase {
            text: "````rust\nlet x = 1;\n```\t\n````\t\nafter close\t",
            code_contains: &["```\t\n"],
            prose_contains: &["after close"],
            body_contains: &["after close\t"],
            ..FenceCase::default()
        },
        FenceCase {
            text: "~~~~rust\nlet x = 1;\n\tdata\t\n ~~~~~\t \t\nafter close",
            code_contains: &["\tdata\t\n"],
            code_excludes: TABBED_CODE_EXCLUDES,
            prose_contains: &["after close"],
            ..FenceCase::default()
        },
    ];
    let authors = [
        ("reply-author", "reply-author"),
        ("```", "```"),
        ("~~~", "~~~"),
        ("evil\n```\n---", "evil ``` ***"),
    ];

    let url = permalink();
    for case in &cases {
        let text = case.text;
        for (author, visible_author) in authors {
            let first = message("parent", text, "1111111111.222222");
            let replies = [
                message(author, "reply body\n~~~\nreply code", "2.000001"),
                message("last-author", "last body", "3.000001"),
            ];
            let output = format_slack_output(&url, "#general", &first, &replies);
            let body = output.split_once("---\n\n").unwrap().1;
            let mut in_code = false;
            let mut prose = String::new();
            let mut code = String::new();
            for event in Parser::new(body) {
                match event {
                    Event::Start(Tag::CodeBlock(_)) => in_code = true,
                    Event::End(TagEnd::CodeBlock) => in_code = false,
                    Event::Text(text) if in_code => code.push_str(&text),
                    Event::Text(text) => prose.push_str(&text),
                    _ => {}
                }
            }

            assert!(
                prose.contains("reply body"),
                "reply body must be outside code: {text:?} {author:?}"
            );
            assert!(
                prose.contains("last-author (3.000001):") && prose.contains("last body"),
                "last reply label and body must be outside code: {text:?} {author:?}"
            );
            assert!(
                prose.contains("(2.000001):"),
                "timestamp must remain outside code: {text:?} {author:?}"
            );
            assert!(
                prose.contains(visible_author),
                "display name {visible_author:?} must remain visible: {text:?} {author:?}"
            );
            assert!(
                code.contains("let x = 1;"),
                "message code must stay inside code: {text:?} {author:?}"
            );
            assert!(
                !body.lines().any(|line| line == "..."),
                "normalization must not expose YAML end markers: {text:?} {author:?}"
            );
            assert!(
                !code.contains("reply body") && !code.contains("last-author"),
                "replies must not be absorbed into code: {text:?} {author:?}"
            );

            for fragment in case.code_contains {
                assert!(
                    code.contains(fragment),
                    "code must contain {fragment:?}: {text:?} {author:?}"
                );
            }
            for fragment in case.code_excludes {
                assert!(
                    !code.contains(fragment),
                    "code must not contain {fragment:?}: {text:?} {author:?}"
                );
            }
            for fragment in case.prose_contains {
                assert!(
                    prose.contains(fragment),
                    "prose must contain {fragment:?}: {text:?} {author:?}"
                );
            }
            for fragment in case.body_contains {
                assert!(
                    body.contains(fragment),
                    "body must contain {fragment:?}: {text:?} {author:?}"
                );
            }
            if case.source_kept_verbatim {
                assert!(
                    body.starts_with(text),
                    "closed source must be preserved: {text:?} {author:?}"
                );
            }
        }
    }
}

#[test]
fn truncation_closes_open_code_before_the_note_within_the_byte_cap() {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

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
            let (retained, note) = output.split_once("\n\n(truncated: showing").unwrap();
            assert!(
                retained.len() <= 100_000,
                "closure must fit in the original byte cap"
            );
            assert!(note.contains(&format!(" / {} bytes)", source.len())));
            let mut in_code = false;
            let mut note_in_prose = false;
            let mut code = String::new();
            for event in Parser::new(&output) {
                match event {
                    Event::Start(Tag::CodeBlock(_)) => in_code = true,
                    Event::End(TagEnd::CodeBlock) => in_code = false,
                    Event::Text(text) if text.contains("(truncated:") => {
                        assert!(!in_code, "truncation note must not become code");
                        note_in_prose = true;
                    }
                    Event::Text(text) if in_code => code.push_str(&text),
                    _ => {}
                }
            }
            assert!(note_in_prose);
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
            let (body, note) = output.rsplit_once("\n\n(truncated: showing ").unwrap();
            let (shown, total) = note.trim_end_matches(" bytes)").split_once(" / ").unwrap();
            let shown = shown.parse::<usize>().unwrap();
            assert!(source.is_char_boundary(shown));
            assert!(shown <= body.len() && body.len() <= budget);
            assert_eq!(total.parse::<usize>().unwrap(), source.len());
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
