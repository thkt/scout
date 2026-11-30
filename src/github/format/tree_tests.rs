use super::*;
use crate::github::{parse_repo, types::EntryType};

/// [T-GF004] [T-GF042] [T-GF043] Sizes are optional and paths are verbatim. A longer
/// backtick run in any path lengthens the fence around the whole list.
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
            [&main, &readme],
            "```\nsrc/main.rs (1.0 KB)\nREADME.md (256 B)\n```\n",
        ),
        (
            [&backticks, &draft],
            "````\nweird/```name.md\ndocs/[draft](old).md\n````\n",
        ),
    ] {
        assert_eq!(
            format_tree(repo, "main", &entries, false),
            format!("owner/repo (ref: main)\nfiles: 2\n\n{expected}")
        );
    }
}

/// [T-GF005] An empty, truncated tree still reports GitHub's limit.
#[test]
fn format_tree_truncated() {
    let output = format_tree(parse_repo("o/r").unwrap(), "main", &[], true);
    assert!(output.contains("truncated"));
}
