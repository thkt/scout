use std::assert_matches;

use super::*;

#[test]
fn repo_parses_from_slug_https_url_subpath_url_and_git_suffix() {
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
        ("http://github.com/o/r.git///", "o", "r"),
        ("o/r.git/tree/main", "o", "r.git"),
        ("o/r.git.git", "o", "r.git"),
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

#[test]
fn repo_is_rejected_when_empty_incomplete_or_unsafe() {
    for input in [
        "",
        "facebook",
        "owner//subpath",
        "owner/.git/",
        "/repo",
        "owner?/repo",
        "../repo",
        "owner#/repo",
        "owner/repo?q=1",
        "owner/..",
    ] {
        assert!(parse_repo(input).is_err(), "should reject: {input}");
    }
}

#[test]
fn branch_like_ref_is_accepted() {
    let input = String::from("feature/my-branch");
    let storage = input.as_ptr();
    let parsed = GitRef::parse(input).unwrap();
    assert_eq!(parsed.as_str(), "feature/my-branch");
    assert_eq!(parsed.as_str().as_ptr(), storage);
}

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
        let owned = input.to_owned();
        let storage = owned.as_ptr();
        assert_matches!(
            GitRef::parse(owned),
            Err(GitHubError::InvalidRef(ref r)) if r == input && r.as_ptr() == storage,
            "should reject ref: {input}"
        );
    }
}

#[test]
fn relative_repo_paths_are_accepted() {
    for input in [
        "src/lib.rs",
        ".github/workflows/ci.yml",
        "path/to/file..name",
    ] {
        assert_eq!(
            RepoPath::parse(input).map(RepoPath::as_str).ok(),
            Some(input),
            "should accept path: {input}"
        );
    }
}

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

#[test]
fn path_encoding_percent_encodes_reserved_characters() {
    assert_eq!(
        encode_path("main?recursive=0").to_string(),
        "main%3Frecursive%3D0"
    );
    assert_eq!(encode_path("ref#frag").to_string(), "ref%23frag");
    assert_eq!(encode_path("a b").to_string(), "a%20b");
    assert_eq!(encode_path("a\\..\\b").to_string(), "a%5C..%5Cb");
    assert_eq!(encode_path("100%").to_string(), "100%25");
    assert_eq!(encode_path("a&b").to_string(), "a%26b");
    assert!(encode_path("ref+1").to_string().contains("%2B"));
    assert!(encode_path("a@b").to_string().contains("%40"));
    assert!(encode_path("a[0]").to_string().contains("%5B"));
    assert!(encode_path("a;b").to_string().contains("%3B"));
}

#[test]
fn encode_path_preserves_slashes_and_encodes_non_ascii() {
    assert_eq!(
        encode_path("feature/my-branch").to_string(),
        "feature/my-branch"
    );
    let encoded = encode_path("docs/日本語.md").to_string();
    assert!(encoded.starts_with("docs/"));
    assert!(!encoded.contains("日本語"));
}

#[test]
fn line_range_accepts_range_open_ended_and_first_n_forms() {
    assert_eq!(parse_line_range("1-80").unwrap(), 1..=80);
    assert_eq!(parse_line_range("50-").unwrap(), 50..=usize::MAX);
    assert_eq!(parse_line_range("100").unwrap(), 1..=100);
}

#[test]
fn line_range_rejects_zero_start_inverted_bounds_and_zero_count() {
    for input in ["0", "80-1", "0-10"] {
        assert!(parse_line_range(input).is_err(), "should reject: {input}");
    }
}

#[test]
fn open_and_maximum_line_endpoints_select_the_same_bytes() {
    let max = usize::MAX.to_string();
    let content = "猫\r\n\r\nlast line";
    for (open, explicit, expected) in [
        (
            "2-",
            format!("2-{max}"),
            "    2\t\n    3\tlast line".to_owned(),
        ),
        (
            "\u{3000}+1 -  ",
            max.clone(),
            "    1\t猫\n    2\t\n    3\tlast line".into(),
        ),
        (
            &format!("{max}-"),
            format!("{max}-{max}"),
            format!("(file has 3 lines, requested start at {max})"),
        ),
    ] {
        for input in [open, explicit.as_str()] {
            let (total, numbered) = apply_line_range(content, parse_line_range(input).unwrap());
            assert_eq!(total, 3);
            assert_eq!(numbered, expected, "{input}");
        }
    }
    for invalid in ["", " -2 ", "1-2-3", "０", &format!("{max}0-")] {
        assert_matches!(
            parse_line_range(invalid),
            Err(GitHubError::InvalidLineRange(value)) if value == invalid.trim()
        );
    }
}

#[test]
fn numbered_range_and_total() {
    let content = "a\nb\nc\nd\ne";
    for (start, end, expected) in [
        (2, Some(4), "    2\tb\n    3\tc\n    4\td"),
        (0, Some(1), "    1\ta"),
        (3, None, "    3\tc\n    4\td\n    5\te"),
        (2, Some(2), "    2\tb"),
        (5, Some(99), "    5\te"),
        (4, Some(1), ""),
        (8, None, "(file has 5 lines, requested start at 8)"),
    ] {
        let (total, text) = apply_line_range(content, start..=end.unwrap_or(usize::MAX));
        assert_eq!((total, text.as_str()), (5, expected), "{start} {end:?}");
    }
}

#[test]
fn numbered_rows_share_the_width_of_the_largest_line_number() {
    let (total, text) = apply_line_range(&"x\n".repeat(100_001), 99_999..=100_001);
    assert_eq!(total, 100_001);
    assert_eq!(text, " 99999\tx\n100000\tx\n100001\tx");
}

#[test]
fn filter_tree_paths_and_types() {
    let entries = || {
        [
            ("src", "tree"),
            ("src/main.rs", "blob"),
            ("src/lib.ts", "blob"),
            ("src/lib.rs", "blob"),
            ("src2/other.rs", "blob"),
            ("src-old/legacy.rs", "blob"),
            ("README.md", "blob"),
            ("README.md.bak", "blob"),
            ("submodule", "commit"),
            ("src/main.rs", "blob"),
        ]
        .map(|(path, kind)| {
            serde_json::from_value(serde_json::json!({"path": path, "type": kind})).unwrap()
        })
    };
    let src = ["src/main.rs", "src/lib.ts", "src/lib.rs", "src/main.rs"];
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
                "src/main.rs",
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
                "src/main.rs",
            ],
        ),
        (
            None,
            Some("src/*.rs"),
            &["src/main.rs", "src/lib.rs", "src/main.rs"],
        ),
        (
            Some("src"),
            Some("*.rs"),
            &["src/main.rs", "src/lib.rs", "src/main.rs"],
        ),
        (Some("missing"), None, &[]),
    ];
    for &(path, glob, expected) in cases {
        let path = path.map(|p| RepoPath::parse(p).unwrap());
        let matcher = glob.map(|p| parse_pattern(p).unwrap());
        let mut response = TreeResponse {
            tree: Vec::from(entries()),
            truncated: true,
        };
        response.retain_files(path, matcher.as_ref());
        assert!(response.truncated);
        let paths: Vec<_> = response.tree.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, expected, "{path:?} {glob:?}");
    }
}

#[test]
fn github_name_accepts_alphanumerics_hyphens_underscores_and_dots() {
    for name in ["facebook", "my-repo.js", "repo_name"] {
        assert!(is_valid_github_name(name), "should accept: {name}");
    }
}

#[test]
fn github_name_rejects_empty_dot_dot_and_special_characters() {
    for name in ["", "..", "repo?q", "repo#frag", "a/b"] {
        assert!(!is_valid_github_name(name), "should reject: {name}");
    }
}

#[test]
fn parse_repo_refuses_dot_segments_but_not_dotted_names() {
    for bad in ["../repo", "./repo", "owner/..", "owner/."] {
        assert!(
            parse_repo(bad).is_err(),
            "a whole dot segment would be normalized in the unencoded request path: {bad}"
        );
    }
    for ok in [".../repo", "..a/repo", "a../repo", "owner/a.b.c"] {
        assert!(
            parse_repo(ok).is_ok(),
            "carries no normalizer meaning, leave it to GitHub: {ok}"
        );
    }
}
