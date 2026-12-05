use super::*;
use crate::envelope::DegradedReason;
use crate::github::types::{LabelInfo, LicenseInfo, UserInfo};
use crate::test_support::{long_fenced_blocks, markdown_headings, repo_metadata, split_truncation};
use pulldown_cmark::HeadingLevel;
use serde::de::DeserializeOwned;
use serde_json::{from_value, json};

fn numbered<T: DeserializeOwned>(number: u64, title: &str, url: &str) -> T {
    from_value(json!({"number":number, "title":title, "html_url":url, "labels":[]})).unwrap()
}

fn overview() -> Overview {
    let repository = RepoInfo {
        description: Some("A test repo".into()),
        language: Some("Rust".into()),
        stargazers_count: 42,
        forks_count: 5,
        open_issues_count: 3,
        topics: vec!["rust".into(), "cli".into()],
        license: Some(LicenseInfo {
            spdx_id: Some("MIT".into()),
            name: "MIT License".into(),
        }),
        ..from_value(repo_metadata("owner/repo")).unwrap()
    };
    Overview {
        repository,
        readme: None,
        issues: Vec::new(),
        pulls: Vec::new(),
        releases: Vec::new(),
        degradation: Degradation::default(),
    }
}

impl Overview {
    fn render_readme(&mut self, readme: impl Into<String>) -> String {
        self.readme = Some(readme.into());
        self.markdown()
    }
}

#[test]
fn overview_omits_rows_and_sections_for_absent_metadata() {
    assert_eq!(
        Overview {
            repository: serde_json::from_value(repo_metadata("o/r")).unwrap(),
            ..overview()
        }
        .markdown(),
        concat!(
            "# o/r\n\n| Attribute | Value |\n|-----------|-------|\n",
            "| Stars | 0 |\n| Forks | 0 |\n| Open Issues | 0 |\n",
            "| Default Branch | main |\n| URL | https://github.com/o/r |\n\n"
        )
    );
    assert_eq!(
        overview().markdown(),
        concat!(
            "# owner/repo\n\nA test repo\n\n| Attribute | Value |\n|-----------|-------|\n",
            "| Language | Rust |\n| Stars | 42 |\n| Forks | 5 |\n| Open Issues | 3 |\n",
            "| License | MIT |\n| Default Branch | main |\n| Topics | rust, cli |\n",
            "| URL | https://github.com/owner/repo |\n\n"
        )
    );
}

#[test]
fn overview_list_rows_show_draft_author_labels_and_prerelease() {
    let mut report = overview();
    report.pulls.push(PullInfo {
        draft: Some(true),
        user: Some(UserInfo {
            login: "dev".into(),
        }),
        ..numbered(10, "WIP feature", "https://github.com/o/r/pull/10")
    });
    assert!(report.markdown().ends_with("\n\n## Recent Pull Requests\n\n- [#10](https://github.com/o/r/pull/10) WIP feature [draft] — @dev\n\n"));
    report.pulls.clear();
    report.releases.push(ReleaseInfo {
        tag_name: "v0.1.0-beta".into(),
        name: Some("Beta".into()),
        html_url: "https://github.com/o/r/releases/tag/v0.1.0-beta".into(),
        published_at: Some("2026-01-15T00:00:00Z".into()),
        prerelease: true,
    });
    assert!(report.markdown().ends_with("\n\n## Recent Releases\n\n- [Beta](https://github.com/o/r/releases/tag/v0.1.0-beta) — 2026-01-15 (pre-release)\n\n"));
    report.releases.clear();
    report.issues.push(IssueInfo {
        labels: ["bug", "urgent"]
            .map(|name| LabelInfo { name: name.into() })
            .into(),
        user: Some(UserInfo {
            login: "reporter".into(),
        }),
        ..numbered(5, "Bug", "https://github.com/o/r/issues/5")
    });
    assert!(report.markdown().ends_with("\n\n## Recent Issues\n\n- [#5](https://github.com/o/r/issues/5) Bug \\(bug, urgent\\) — @reporter\n\n"));
}

#[test]
fn issue_labels_match_escaping_the_joined_suffix() {
    for names in [
        vec![],
        vec![""],
        vec!["", ""],
        vec!["A|B", "&amp;", "猫\n()", "&#", "12;"],
    ] {
        let labels = names
            .iter()
            .map(|name| LabelInfo {
                name: (*name).into(),
            })
            .collect();
        let issue = IssueInfo {
            labels,
            ..numbered(1, "title", "https://github.com/o/r/issues/1")
        };
        let mut row = String::new();
        write_issue(&mut row, &issue);
        let suffix = if names.is_empty() {
            String::new()
        } else {
            escape_md_inline(&format!(" ({})", names.join(", ")))
        };
        assert_eq!(
            row,
            format!("[#1](https://github.com/o/r/issues/1) title{suffix}")
        );
    }
}

#[test]
fn release_without_a_visible_name_uses_its_tag_only_in_markdown() {
    let mut report = overview_with_lists();
    for (name, label) in [
        (None, "v1"),
        (Some(""), "v1"),
        (Some(" \t"), "v1"),
        (Some(" Version One "), " Version One "),
    ] {
        report.releases[0].name = name.map(str::to_owned);
        assert!(
            report
                .markdown()
                .contains(&format!("- [{label}](https://example.com/release)")),
            "release name {name:?}"
        );
        let data = serde_json::to_value(&report).unwrap();
        assert_eq!(data["releases"][0]["name"], serde_json::json!(name));
        assert_eq!(data["releases"][0]["tag_name"], "v1");
    }
}

#[test]
fn overview_escapes_pipes_in_free_text_and_table_rows() {
    let mut report = overview();
    let repo = &mut report.repository;
    repo.description = Some("col1 | col2".into());
    repo.language = Some("Rust | Go".into());
    repo.default_branch = "feat|injection".into();
    repo.topics = vec!["left|right".into(), "next".into()];
    repo.html_url = "https://example.org/a|b".into();
    repo.license = Some(LicenseInfo {
        spdx_id: None,
        name: "license|name".into(),
    });
    let output = report.markdown();
    for (raw, expected) in [
        ("col1 | col2", r"col1 \| col2"),
        ("Rust | Go", r"| Language | Rust \| Go |"),
        ("feat|injection", r"| Default Branch | feat\|injection |"),
        ("left|right", r"| Topics | left\|right, next |"),
        ("a|b", r"| URL | https://example.org/a\|b |"),
        ("license|name", r"| License | license\|name |"),
    ] {
        assert!(output.lines().any(|row| row == expected), "{output}");
        assert!(!output.contains(raw), "{output}");
    }
}

#[test]
fn link_syntax_in_issue_and_pull_titles_stays_text() {
    let mut report = overview();
    report.issues.push(numbered(
        1,
        "bug [click](http://evil)",
        "https://github.com/o/r/issues/1",
    ));
    let issues = report.markdown();
    assert!(issues.ends_with("\n\n## Recent Issues\n\n- [#1](https://github.com/o/r/issues/1) bug \\[click\\]\\(http://evil\\)\n\n"));
    report.issues.clear();
    report.pulls.push(numbered(
        1,
        "feat | [link](http://evil)",
        "https://github.com/o/r/pull/1",
    ));
    let pulls = report.markdown();
    assert!(pulls.ends_with("\n\n## Recent Pull Requests\n\n- [#1](https://github.com/o/r/pull/1) feat \\| \\[link\\]\\(http://evil\\)\n\n"));
    assert!(!issues.contains("[click](http://evil)") && !pulls.contains("[link](http://evil)"));
}

fn make_readme_bytes(n: usize) -> String {
    let mut buf = "x\n".repeat(n);
    buf.truncate(n);
    buf
}

#[track_caller]
fn assert_readme_window(output: &str, source: &str, shown: Option<usize>) {
    let (_, section) = output.split_once("## README\n\n").unwrap();
    assert_eq!(
        output.matches("(truncated: showing").count(),
        usize::from(shown.is_some())
    );
    let body = section.strip_suffix("\n\n").unwrap();
    if let Some(shown) = shown {
        let (prefix, count) = split_truncation(body, source.len());
        assert_eq!(count, shown);
        let kept = &source[..shown];
        assert_eq!(prefix, kept.strip_suffix('\n').unwrap_or(kept));
    } else {
        assert_eq!(body, source);
        assert!(!output.contains("truncated"));
    }
}

#[test]
fn readme_limit_counts_original_bytes_and_prefers_a_complete_line() {
    let cap = MAX_README_BYTES;
    let prefix = "short\n".repeat((cap - 200) / 6);
    let no_newline = format!("{prefix}{}", "X".repeat(cap + 500 - prefix.len()));
    let cjk_line = "世界こ\n";
    for (readme, shown) in [
        (make_readme_bytes(cap - 100), None),
        (make_readme_bytes(cap), None),
        (make_readme_bytes(cap + 1_000), Some(cap)),
        (no_newline.replace('\n', "\r"), Some(prefix.len())),
        (no_newline, Some(prefix.len())),
        (format!("a\r\n{}", "x".repeat(cap)), Some(3)),
        (format!("a\n\n{}", "x".repeat(cap)), Some(3)),
        ("A".repeat(cap + 500), Some(cap)),
        ("世".repeat(cap / 3 + 100), Some(cap / 3 * 3)),
        (
            cjk_line.repeat(cap / cjk_line.len() + 50),
            Some(cap / cjk_line.len() * cjk_line.len()),
        ),
    ] {
        assert_readme_window(&overview().render_readme(readme.as_str()), &readme, shown);
    }
}

#[test]
fn nesting_a_setext_heading_preserves_text_and_inline_code() {
    use pulldown_cmark::{Event, Parser, TextMergeStream};

    fn inline_content(heading: &str) -> Vec<Event<'_>> {
        TextMergeStream::new(Parser::new(heading))
            .filter(|e| matches!(e, Event::Code(_) | Event::Text(_)))
            .collect()
    }

    for newline in ["\n", "\r\n", "\r"] {
        for title in [
            "Release",
            "Release #",
            "Release ###",
            "Release###",
            r"Release \###",
            "猫 ###",
            "title `a\n  b`",
            "` 猫  \n犬 ` and ``x\n `y``",
            "`a\t\n  b`",
            "title `a\n b` ###",
        ] {
            let source = format!("{title}\n---\n").replace('\n', newline);
            let expected = inline_content(&source);
            assert!(!expected.is_empty());
            assert_eq!(
                expected.iter().any(|e| matches!(e, Event::Code(_))),
                title.contains('`')
            );
            for tail in ["", "Next"] {
                let output = overview().render_readme(format!("{source}{tail}"));
                let headings = markdown_headings(&output, HeadingLevel::H4);
                let [nested] = headings.as_slice() else {
                    panic!("{output:?}")
                };
                assert_eq!(inline_content(nested), expected, "{source:?} => {output:?}");
                let through_title = output
                    .strip_suffix(&format!("{newline}{tail}\n\n"))
                    .unwrap();
                assert!(!through_title.ends_with(['\r', '\n']), "{output:?}");
            }
        }
    }
}

#[test]
fn only_readme_headings_shift_and_the_truncation_note_is_no_heading() {
    let body = "# Getting Started\n## Install\nRun `cargo install`\n### Config";
    assert!(
        overview()
            .render_readme(body)
            .contains("### Getting Started\n#### Install\nRun `cargo install`\n##### Config")
    );
    let heading = "# Title\n";
    for padding in [
        make_readme_bytes(MAX_README_BYTES + 500 - heading.len()),
        "x\n".repeat(MAX_README_BYTES),
    ] {
        let output = overview().render_readme(format!("{heading}{padding}"));
        assert!(output.contains("## README\n\n### Title\n"));
        assert!(output.contains("\n\n(truncated: showing"));
        assert!(!output.contains("## (truncated"));
    }
}

#[test]
fn readme_code_and_following_heading_survive_decoy_fences() {
    for (marker, other_marker) in [("~~~", "```"), ("````", "~~~")] {
        for decoy in [
            format!("{marker}text"),
            format!("    {marker}"),
            marker[1..].to_owned(),
            other_marker.to_owned(),
        ] {
            for newline in ["\n", "\r\n"] {
                let block = [marker, &decoy, "# sample", "---", marker].join(newline);
                let output = overview().render_readme(format!("{block}{newline}# Outside"));
                assert!(
                    output.contains(&format!("{block}{newline}### Outside")),
                    "{output}"
                );
            }
        }
    }
}

#[test]
fn readme_yaml_markers_are_neutralized_except_inside_a_closed_fence() {
    let padding = make_readme_bytes(MAX_README_BYTES + 1_000);
    for (body, kept, truncated) in [
        (
            "Line one.\n\n---\n\nLine two.\n".to_owned(),
            "\n***\n",
            false,
        ),
        (format!("---\n\n{padding}"), "\n***\n", true),
        ("```\nfence opens here\n---\n".into(), "\n***\n", false),
        ("```\n---\n```\n".into(), "```\n---\n```", false),
        ("\n\n    ```\n---".into(), "    ```\n***\n\n", false),
        (
            "    ```\n````rs\n---\n```".into(),
            "    ```\n````rs\n***\n```\n````\n\n",
            false,
        ),
    ] {
        let output = overview().render_readme(body.as_str());
        assert!(output.contains(kept), "{body}");
        assert_eq!(output.contains("\n---\n"), kept.contains("---"));
        assert_eq!(output.contains("(truncated: showing"), truncated);
    }
    for newline in ["\n", "\r", "\r\n"] {
        let source = ["before", "", "---", "```", "...", "```", "... tail"].join(newline);
        let expected = ["before", "", "***", "```", "...", "```", "*** tail"].join(newline);
        assert!(
            overview()
                .render_readme(source.as_str())
                .ends_with(&format!("{expected}\n\n")),
            "{source:?}"
        );
    }
}

fn overview_with_lists() -> Overview {
    Overview {
        issues: vec![numbered(1, "Issue", "https://example.com/issue")],
        pulls: vec![PullInfo {
            draft: Some(false),
            ..numbered(2, "Pull", "https://example.com/pull")
        }],
        releases: vec![ReleaseInfo {
            tag_name: "v1".into(),
            name: None,
            html_url: "https://example.com/release".into(),
            published_at: None,
            prerelease: false,
        }],
        ..overview()
    }
}

const CONTAINER_FENCE_PREFIXES: [&str; 6] = [
    "<!--\n```\n-->\n",
    "- ```rust\n  let x = 1;\n  ```\n",
    "<pre>\n```\n</pre>\n",
    "<![CDATA[\n```\n]]>\n",
    "```\rcode\r```\n",
    "```\ncode\n```\t\nprose\n",
];

fn assert_overview_lists(output: &str, prefix: &str) {
    let sections = concat!(
        "\n\n## Recent Issues\n\n- [#1](https://example.com/issue) Issue\n",
        "\n## Recent Pull Requests\n\n- [#2](https://example.com/pull) Pull\n",
        "\n## Recent Releases\n\n- [v1](https://example.com/release) — —\n\n",
    );
    let headings: Vec<_> = sections
        .lines()
        .filter(|row| row.starts_with("## "))
        .chain(["## README"])
        .collect();
    assert_eq!(
        markdown_headings(output, HeadingLevel::H2),
        headings,
        "{prefix:?}"
    );
    assert!(
        output.contains(sections),
        "incorrect overview lists before README: {prefix:?}\n{output}"
    );
}

#[test]
fn truncated_html_comment_leaves_list_headings_visible() {
    let mut report = overview_with_lists();
    let output = report.render_readme(format!("<!--\n{}\n-->\n", "x".repeat(MAX_README_BYTES)));
    assert!(output.contains("(truncated: showing"));
    assert_overview_lists(&output, "truncated HTML comment");
}

#[test]
fn partial_overview_puts_the_note_before_the_readme() {
    let mut report = overview_with_lists();
    report.issues.clear();
    report
        .degradation
        .push("Could not fetch issues", DegradedReason::IssuesFetchFailed);
    let output = report.render_readme("<!-- open comment");
    let (before_readme, body) = output.split_once("## README\n\n").unwrap();
    assert!(before_readme.contains("> Note: Could not fetch issues."));
    assert_eq!(body.trim_end(), "<!-- open comment");
}

#[test]
fn container_fences_keep_the_readme_separate_from_lists() {
    let line = "ordinary text\n";
    let mut report = overview_with_lists();
    for prefix in CONTAINER_FENCE_PREFIXES {
        let head = format!("{prefix}\n");
        for readme in [head.clone(), format!("{head}{}", line.repeat(2500))] {
            let shown = (readme.len() > MAX_README_BYTES)
                .then(|| head.len() + (MAX_README_BYTES - head.len()) / line.len() * line.len());
            let output = report.render_readme(readme);
            assert_readme_window(&output, report.readme.as_deref().unwrap(), shown);
            assert_overview_lists(&output, prefix);
        }
    }
}

#[test]
fn truncated_fences_keep_overview_sections_independent() {
    let mut report = overview_with_lists();
    let invalid_fence_syntax_still_gets_the_whole_body_yaml_defense =
        "```\n---\n```\n\n```` ``` ```` before marker\n... tail";
    let output = report.render_readme(invalid_fence_syntax_still_gets_the_whole_body_yaml_defense);
    assert!(output.contains("```\n***\n```"));
    assert!(output.ends_with("*** tail\n\n"));
    for (opening, readme, closing) in long_fenced_blocks(2500) {
        let total = readme.len();
        let output = report.render_readme(readme);
        let section = output
            .strip_suffix(&format!("\n{closing}\n\n"))
            .unwrap_or_else(|| panic!("README must close its fence: {opening:?}"));
        let (_, shown) = split_truncation(section, total);
        assert!(shown > 0 && shown <= MAX_README_BYTES);
        assert!(!output.lines().any(|line| matches!(line, "---" | "...")));
        assert_overview_lists(&output, opening);
    }
}
