use super::*;
use crate::slack::parse_slack_url;

/// [T-SK008]
#[test]
fn format_output_uses_reply_as_primary_when_targeted() {
    let slack_url = parse_slack_url(
        "https://team.slack.com/archives/C123/p1111111111222222?thread_ts=1234567890.123456",
    )
    .expect("URL fixture should parse");
    let reply = ResolvedMessage {
        author: "reply-author".into(),
        text: "reply body".into(),
        ts: "1111111111.222222".into(),
    };
    let parent = ResolvedMessage {
        author: "parent-author".into(),
        text: "parent body".into(),
        ts: "1234567890.123456".into(),
    };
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

/// [T-SK070] an untrusted message body starting with `---` cannot inject a YAML
/// document boundary into scout's frontmatter output (a naive multi-document YAML
/// reader splits on bare `---`/`...` lines; the body must contribute none).
#[test]
fn body_cannot_inject_yaml_document_marker() {
    let slack_url = parse_slack_url("https://team.slack.com/archives/C123/p1111111111222222")
        .expect("URL fixture should parse");
    let first = ResolvedMessage {
        author: "attacker".into(),
        text: "---\ninjected: pwned\nreal body".into(),
        ts: "1111111111.222222".into(),
    };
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

/// [T-SK071] a reply author's untrusted display name (user-settable) cannot inject
/// a YAML document marker into the body either
#[test]
fn reply_author_cannot_inject_yaml_document_marker() {
    let slack_url = parse_slack_url("https://team.slack.com/archives/C123/p1111111111222222")
        .expect("URL fixture should parse");
    let first = ResolvedMessage {
        author: "alice".into(),
        text: "hello".into(),
        ts: "1111111111.222222".into(),
    };
    let reply = ResolvedMessage {
        author: "evil\n---\ninjected: pwned".into(),
        text: "reply".into(),
        ts: "1234567890.123456".into(),
    };
    let output = format_slack_output(&slack_url, "#general", &first, &[reply]);

    // The only bare `---` lines scout emits are structural: the frontmatter open and
    // close, plus one separator per reply. Untrusted content must add none.
    let bare_markers = output
        .lines()
        .filter(|l| *l == "---" || *l == "...")
        .count();
    assert_eq!(
        bare_markers, 3,
        "expected 2 frontmatter delimiters + 1 reply separator and no injected marker, got:\n{output}"
    );
}

/// [T-SK088] Fenced body marker is rewritten to `***` even inside a closed fence
///
/// `format_slack_output` neutralizes the body through
/// [`crate::yaml::neutralize_yaml_markers`], not the fence-aware
/// `neutralize_yaml_markers_outside_fences` (see that function's doc comment):
/// a `---` line stays a rewrite target even when it sits inside a closed
/// ```` ``` ```` fence in the message text.
#[test]
fn fenced_body_marker_is_rewritten_even_inside_closed_fence() {
    let slack_url = parse_slack_url("https://team.slack.com/archives/C123/p1111111111222222")
        .expect("URL fixture should parse");
    let first = ResolvedMessage {
        author: "author".into(),
        text: "before\n```\n---\n```\nafter".into(),
        ts: "1111111111.222222".into(),
    };
    let output = format_slack_output(&slack_url, "#general", &first, &[]);

    let body = output
        .split("---\n\n")
        .nth(1)
        .expect("body follows the frontmatter close delimiter");
    assert_eq!(body, "before\n```\n***\n```\nafter\n");
}

/// [T-SK091] Message fences cannot absorb reply labels or subsequent bodies.
#[test]
fn message_fences_preserve_reply_boundaries() {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    struct FenceCase {
        text: &'static str,
        code_contains: &'static [&'static str],
        code_excludes: &'static [&'static str],
        prose_contains: &'static [&'static str],
        body_contains: &'static [&'static str],
        source_kept_verbatim: bool,
    }
    const NONE: &[&str] = &[];
    const TABBED_CODE_EXCLUDES: &[&str] = &["```\t", "~~~~~\t"];
    let cases = [
        FenceCase {
            text: "```rust\nlet x = 1;",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "~~~~\nlet x = 1;\n~~~",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "`````rust\nlet x = 1;\n```",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: true,
        },
        FenceCase {
            text: "```rust\nlet x = 1;\n```",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: true,
        },
        FenceCase {
            text: "~~~rust\nlet x = 1;\n~~~",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: true,
        },
        FenceCase {
            text: "```rust\nlet x = 1;\n\tdata\t\n```\t",
            code_contains: &["\tdata\t\n"],
            code_excludes: TABBED_CODE_EXCLUDES,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "```rust\nlet x = 1;\r```\t",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: NONE,
            body_contains: NONE,
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "~~~rust\rlet x = 1;\r---\r...\r~~~\t\rafter close",
            code_contains: &["***"],
            code_excludes: &["---"],
            prose_contains: &["after close"],
            body_contains: NONE,
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "```rust\r\nlet x = 1;\r\n```\t\r\nafter close",
            code_contains: NONE,
            code_excludes: NONE,
            prose_contains: &["after close"],
            body_contains: NONE,
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "````rust\nlet x = 1;\n```\t\n````\t\nafter close\t",
            code_contains: &["```\t\n"],
            code_excludes: NONE,
            prose_contains: &["after close"],
            body_contains: &["after close\t"],
            source_kept_verbatim: false,
        },
        FenceCase {
            text: "~~~~rust\nlet x = 1;\n\tdata\t\n ~~~~~\t \t\nafter close",
            code_contains: &["\tdata\t\n"],
            code_excludes: TABBED_CODE_EXCLUDES,
            prose_contains: &["after close"],
            body_contains: NONE,
            source_kept_verbatim: false,
        },
    ];
    let authors = [
        ("reply-author", "reply-author"),
        ("```", "```"),
        ("~~~", "~~~"),
        ("evil\n```\n---", "evil ``` ***"),
    ];

    let url = parse_slack_url("https://team.slack.com/archives/C123/p1111111111222222")
        .expect("URL fixture should parse");
    for case in &cases {
        let text = case.text;
        for (author, visible_author) in authors {
            let first = ResolvedMessage {
                author: "parent".into(),
                text: text.into(),
                ts: "1111111111.222222".into(),
            };
            let replies = [
                ResolvedMessage {
                    author: author.into(),
                    text: "reply body\n~~~\nreply code".into(),
                    ts: "2.000001".into(),
                },
                ResolvedMessage {
                    author: "last-author".into(),
                    text: "last body".into(),
                    ts: "3.000001".into(),
                },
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

/// [T-SK090] Truncation closes code before the note within the source byte cap.
#[test]
fn truncated_slack_fences_keep_note_outside_code_and_bound_closure() {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    let closed = "```rust\nlet x = 1;\n```\n";
    assert!(matches!(
        truncate_slack_output(closed, closed.len()),
        Cow::Borrowed(_)
    ));
    assert_eq!(truncate_slack_output(closed, closed.len()), closed);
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
            let output = truncate_slack_output(&source, 100_000);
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
