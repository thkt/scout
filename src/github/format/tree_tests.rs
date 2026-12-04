use super::*;
use crate::github::{
    parse_repo,
    types::{EntryType, TreeEntry},
};

fn tree_markdown(repo: &str, entries: &[(&str, Option<u64>)], truncated: bool) -> String {
    TreeResponse {
        tree: entries
            .iter()
            .map(|&(path, size)| TreeEntry {
                path: path.into(),
                entry_type: EntryType::Blob,
                size,
            })
            .collect(),
        truncated,
    }
    .markdown(parse_repo(repo).unwrap(), "main")
}

#[test]
fn tree_lists_raw_paths_and_sizes_inside_one_fence() {
    let main = ("src/main.rs", Some(1024));
    let readme = ("README.md", Some(256));
    let draft = ("docs/[draft](old).md", None);
    let backticks = ("weird/```name.md", None);
    for (entries, expected) in [
        (
            [main, readme],
            "```\nsrc/main.rs (1.0 KB)\nREADME.md (256 B)\n```\n",
        ),
        (
            [backticks, draft],
            "````\nweird/```name.md\ndocs/[draft](old).md\n````\n",
        ),
    ] {
        assert_eq!(
            tree_markdown("owner/repo", &entries, false),
            format!("owner/repo (ref: main)\nfiles: 2\n\n{expected}")
        );
    }
}

#[test]
fn empty_truncated_tree_reports_the_truncation() {
    let output = tree_markdown("o/r", &[], true);
    assert!(output.contains("truncated"));
}

#[test]
fn path_runs_alone_select_the_same_fence_as_the_formatted_rows() {
    let paths = ["", "`", "```", "```猫`", "`\n`", "a\r\nb"];
    for left in paths {
        for right in paths {
            for (size, suffix) in [
                (None, ""),
                (Some(0), " (0 B)"),
                (Some(1024), " (1.0 KB)"),
                (Some(u64::MAX), " (17592186044416.0 MB)"),
            ] {
                let entries = [(left, size), (right, size)];
                let rows = format!("{left}{suffix}\n{right}{suffix}\n");
                let run = rows.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(run.max(2) + 1);
                assert_eq!(
                    tree_markdown("o/r", &entries, false),
                    format!("o/r (ref: main)\nfiles: 2\n\n{fence}\n{rows}{fence}\n")
                );
            }
        }
    }
}
