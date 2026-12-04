use super::*;
use crate::github::{
    parse_repo,
    types::{EntryType, TreeEntry},
};

#[test]
fn tree_lists_raw_paths_and_sizes_inside_one_fence() {
    let repo = parse_repo("owner/repo").unwrap();
    let entry = |path: &str, size| TreeEntry {
        path: path.into(),
        entry_type: EntryType::Blob,
        size,
    };
    let main = entry("src/main.rs", Some(1024));
    let readme = entry("README.md", Some(256));
    let draft = entry("docs/[draft](old).md", None);
    let backticks = entry("weird/```name.md", None);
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
            TreeResponse {
                tree: Vec::from(entries),
                truncated: false
            }
            .markdown(repo, "main"),
            format!("owner/repo (ref: main)\nfiles: 2\n\n{expected}")
        );
    }
}

#[test]
fn empty_truncated_tree_reports_the_truncation() {
    let output = TreeResponse {
        tree: Vec::new(),
        truncated: true,
    }
    .markdown(parse_repo("o/r").unwrap(), "main");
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
                let tree = TreeResponse {
                    tree: [left, right]
                        .map(|path| TreeEntry {
                            path: path.to_owned(),
                            entry_type: EntryType::Blob,
                            size,
                        })
                        .into(),
                    truncated: false,
                };
                let mut rows = String::new();
                for entry in &tree.tree {
                    rows.push_str(&entry.path);
                    rows.push_str(suffix);
                    rows.push('\n');
                }
                let run = rows.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(run.max(2) + 1);
                assert_eq!(
                    tree.markdown(parse_repo("o/r").unwrap(), "main"),
                    format!("o/r (ref: main)\nfiles: 2\n\n{fence}\n{rows}{fence}\n")
                );
            }
        }
    }
}
