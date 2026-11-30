use std::assert_matches;

use super::*;

/// [T-GHH001] parse_repo accepts slug, HTTPS URL, subpath URL, and .git-suffixed variants
#[test]
fn parse_repo_valid_formats() {
    for (input, owner, repo) in [
        ("facebook/react", "facebook", "react"),
        ("https://github.com/facebook/react", "facebook", "react"),
        (
            "https://github.com/facebook/react/tree/main/src",
            "facebook",
            "react",
        ),
        ("https://github.com/facebook/react.git", "facebook", "react"),
        ("owner/repo.git", "owner", "repo"),
        ("user/user.github.io", "user", "user.github.io"),
    ] {
        let parsed = parse_repo(input).unwrap_or_else(|_| panic!("should parse: {input}"));
        assert_eq!(
            (parsed.owner(), parsed.name()),
            (owner, repo),
            "input: {input}"
        );
        assert_eq!(
            parsed.to_string(),
            format!("{owner}/{repo}"),
            "input: {input}"
        );
    }
}

/// [T-GHH002] parse_repo rejects empty, incomplete, and unsafe repository strings
#[test]
fn parse_repo_rejects_invalid() {
    for input in [
        "",
        "facebook",
        "owner?/repo",
        "../repo",
        "owner#/repo",
        "owner/repo?q=1",
        "owner/..",
    ] {
        assert!(parse_repo(input).is_err(), "should reject: {input}");
    }
}

/// [T-GHH003] GitRef::parse accepts a normal branch-like ref
#[test]
fn branch_like_ref_is_accepted() {
    assert_eq!(
        GitRef::parse("feature/my-branch").unwrap().as_str(),
        "feature/my-branch"
    );
}

/// [T-GHH004] GitRef::parse rejects refs violating git-check-ref-format rules
#[test]
fn ref_violating_check_ref_format_is_rejected() {
    for input in [
        "",
        "main\0",
        "refs/../../HEAD",
        "main..develop",
        "ref with space",
        "ref~1",
        "ref^2",
        "ref:path",
        "ref\\path",
        "ref*glob",
        "ref?wild",
        "ref[bracket",
        "branch.",
        "refs/heads/main.lock",
    ] {
        assert_matches!(
            GitRef::parse(input),
            Err(GitHubError::InvalidRef(ref r)) if r == input,
            "should reject ref: {input}"
        );
    }
}

/// [T-GHH005] RepoPath::parse accepts relative paths and embedded ".." inside filenames
#[test]
fn relative_repo_paths_are_accepted() {
    for input in [
        "src/lib.rs",
        ".github/workflows/ci.yml",
        "path/to/file..name",
    ] {
        assert_eq!(
            RepoPath::parse(input).map(|p| p.as_str().to_owned()).ok(),
            Some(input.to_owned()),
            "should accept path: {input}"
        );
    }
}

/// [T-GHH006] RepoPath::parse rejects absolute paths and ".." traversal segments
#[test]
fn absolute_and_traversal_repo_paths_are_rejected() {
    for input in [
        "",
        "/etc/passwd",
        "../etc/passwd",
        "src/../../secret",
        "a/..",
    ] {
        assert_matches!(
            RepoPath::parse(input),
            Err(GitHubError::InvalidPath(ref p)) if p == input,
            "should reject path: {input}"
        );
    }
}

/// [T-GHH007] encode_path percent-encodes reserved characters in path segments
#[test]
fn encode_path_encodes_special_chars() {
    assert_eq!(encode_path("main?recursive=0"), "main%3Frecursive%3D0");
    assert_eq!(encode_path("ref#frag"), "ref%23frag");
    assert_eq!(encode_path("a b"), "a%20b");
    assert_eq!(encode_path("a\\..\\b"), "a%5C..%5Cb");
    assert_eq!(encode_path("100%"), "100%25");
    assert_eq!(encode_path("a&b"), "a%26b");
    assert!(encode_path("ref+1").contains("%2B"));
    assert!(encode_path("a@b").contains("%40"));
    assert!(encode_path("a[0]").contains("%5B"));
    assert!(encode_path("a;b").contains("%3B"));
}

/// [T-GHH008]
#[test]
fn encode_path_preserves_slashes_and_encodes_non_ascii() {
    assert_eq!(encode_path("feature/my-branch"), "feature/my-branch");
    let encoded = encode_path("docs/日本語.md");
    assert!(encoded.starts_with("docs/"));
    assert!(!encoded.contains("日本語"));
}

/// [T-GHH009] parse_line_range accepts range, open-ended, and first-N forms
#[test]
fn parse_line_range_valid() {
    assert_eq!(parse_line_range("1-80").unwrap(), (1, Some(80)));
    assert_eq!(parse_line_range("50-").unwrap(), (50, None));
    assert_eq!(parse_line_range("100").unwrap(), (1, Some(100)));
}

/// [T-GHH010] parse_line_range rejects zero start, inverted bounds, and zero count
#[test]
fn parse_line_range_invalid() {
    for input in ["0", "80-1", "0-10"] {
        assert!(parse_line_range(input).is_err(), "should reject: {input}");
    }
}

/// [T-GHH011][T-GHH012][T-GHH013][T-GHH027][T-GHH028][T-GHH030]
#[test]
fn numbered_range_and_total() {
    let content = "a\nb\nc\nd\ne";
    for (start, end, expected) in [
        (2, Some(4), "    2\tb\n    3\tc\n    4\td"),
        (3, None, "    3\tc\n    4\td\n    5\te"),
        (2, Some(2), "    2\tb"),
        (5, Some(99), "    5\te"),
        (4, Some(1), ""),
        (8, None, "(file has 5 lines, requested start at 8)"),
    ] {
        let (total, text) = apply_line_range(content, start, end);
        assert_eq!((total, text.as_str()), (5, expected), "{start} {end:?}");
    }
}

/// [T-GHH029] All rows use the width of the file's largest line number.
#[test]
fn numbered_range_crosses_six_figures() {
    let (total, text) = apply_line_range(&"x\n".repeat(100_001), 99_999, Some(100_001));
    assert_eq!(total, 100_001);
    assert_eq!(text, " 99999\tx\n100000\tx\n100001\tx");
}

/// [T-GHH014][T-GE012][T-GE013] GitHub content accepts plain and wrapped base64.
#[test]
fn decode_content_handles_base64() {
    for encoded in ["aGVsbG8gd29ybGQ=", "aGVs\nbG8g\nd29y\nbGQ=\n"] {
        assert_eq!(decode_content(encoded, None).unwrap().text, "hello world");
    }
}

/// [T-GHH017][T-GHH018][T-GHH019][T-GHH020][T-GHH021][T-GHH022][T-GHH023]
#[test]
fn filter_tree_paths_and_types() {
    let entries = [
        ("src", "tree"),
        ("src/main.rs", "blob"),
        ("src/lib.ts", "blob"),
        ("src/lib.rs", "blob"),
        ("src2/other.rs", "blob"),
        ("src-old/legacy.rs", "blob"),
        ("README.md", "blob"),
        ("README.md.bak", "blob"),
        ("submodule", "commit"),
    ]
    .map(|(path, kind)| {
        serde_json::from_value(serde_json::json!({"path": path, "type": kind})).unwrap()
    });
    let src = ["src/main.rs", "src/lib.ts", "src/lib.rs"];
    let cases: &[(Option<&str>, Option<&str>, &[&str])] = &[
        (
            None,
            None,
            &[
                "src/main.rs",
                "src/lib.ts",
                "src/lib.rs",
                "src2/other.rs",
                "src-old/legacy.rs",
                "README.md",
                "README.md.bak",
            ],
        ),
        (Some("src/"), None, &src),
        (Some("src"), None, &src),
        (Some("README.md"), None, &["README.md"]),
        (
            None,
            Some("*.rs"),
            &[
                "src/main.rs",
                "src/lib.rs",
                "src2/other.rs",
                "src-old/legacy.rs",
            ],
        ),
        (None, Some("src/*.rs"), &["src/main.rs", "src/lib.rs"]),
        (Some("src"), Some("*.rs"), &["src/main.rs", "src/lib.rs"]),
        (Some("missing"), None, &[]),
    ];
    for &(path, glob, expected) in cases {
        let path = path.map(|p| RepoPath::parse(p).unwrap());
        let filtered = filter_tree_entries(&entries, path.as_ref(), glob).unwrap();
        let paths: Vec<_> = filtered.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, expected, "{path:?} {glob:?}");
    }
    assert_matches!(
        filter_tree_entries(&entries, None, Some("[")),
        Err(GitHubError::InvalidPattern(_))
    );
}

/// [T-GHH024] is_valid_github_name accepts alphanumerics, hyphens, underscores, and dots
#[test]
fn is_valid_github_name_accepts_normal() {
    for name in ["facebook", "my-repo.js", "repo_name"] {
        assert!(is_valid_github_name(name), "should accept: {name}");
    }
}

/// [T-GHH025] is_valid_github_name rejects empty, "..", and names with special characters
#[test]
fn is_valid_github_name_rejects_special() {
    for name in ["", "..", "repo?q", "repo#frag", "a/b"] {
        assert!(!is_valid_github_name(name), "should reject: {name}");
    }
}

/// [T-GHH031] `..` and `.` are refused as whole owner or repo segments
///
/// These two are the only names a URL normalizer acts on, and `owner`/`repo`
/// reach the request path without `encode_path`. Names that merely contain dots
/// are GitHub's to reject.
#[test]
fn parse_repo_refuses_dot_segments_but_not_dotted_names() {
    for bad in ["../repo", "./repo", "owner/..", "owner/."] {
        assert!(parse_repo(bad).is_err(), "must be refused: {bad}");
    }
    for ok in [".../repo", "..a/repo", "a../repo", "owner/a.b.c"] {
        assert!(
            parse_repo(ok).is_ok(),
            "carries no normalizer meaning, leave it to GitHub: {ok}"
        );
    }
}
