use std::assert_matches;

use super::*;

#[test]
fn repo_slug_uses_the_first_two_fields_after_stripping_url_and_git_suffix() {
    let check = |input: &str, owner, name| {
        let parsed = parse_repo(input).unwrap();
        assert_eq!(parsed.parts(), (owner, name), "{input}");
        assert_eq!(parsed.to_string(), format!("{owner}/{name}"), "{input}");
    };
    for (owner, name) in [
        ("facebook", "react"),
        ("owner", "repo"),
        ("o", "r"),
        ("user", "user.github.io"),
        ("...", "repo"),
        ("..a", "repo"),
        ("a..", "repo"),
        ("owner", "a.b.c"),
    ] {
        for prefix in ["", "http://github.com/", "https://github.com/"] {
            for suffix in ["", ".git", ".git///", "/tree/main/src"] {
                check(&format!("{prefix}{owner}/{name}{suffix}"), owner, name);
            }
        }
    }
    for input in ["o/r.git/tree/main", "o/r.git.git"] {
        check(input, "o", "r.git");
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
        "./repo",
        "owner/.",
        "owner#/repo",
        "owner/repo?q=1",
        "owner/..",
    ] {
        assert_matches!(parse_repo(input), Err(GitHubError::InvalidRepo(original)) if original == input);
    }
}

#[test]
fn refs_and_paths_have_distinct_input_languages() {
    for (input, valid_ref, valid_path) in [
        ("feature/my-branch", true, true),
        ("src/lib.rs", true, true),
        (".github/workflows/ci.yml", true, true),
        ("path/to/file..name", false, true),
        ("", false, false),
        ("main\0", false, false),
        ("main\r", false, false),
        ("main\n", false, false),
        ("refs/../../HEAD", false, false),
        ("../etc/passwd", false, false),
        ("src/../../secret", false, false),
        ("a/..", false, false),
        ("/etc/passwd", true, false),
        ("main..develop", false, true),
        ("ref with space", false, true),
        ("ref~1", false, true),
        ("ref^2", false, true),
        ("ref:path", false, true),
        ("ref\\path", false, true),
        ("ref*glob", false, true),
        ("ref?wild", false, true),
        ("ref[bracket", false, true),
        ("branch.", false, true),
        ("refs/heads/main.lock", false, true),
    ] {
        let owned = input.to_owned();
        let storage = owned.as_ptr();
        let parsed = GitRef::parse(owned);
        let (accepted, value) = match &parsed {
            Ok(r) => (true, r.as_str()),
            Err(GitHubError::InvalidRef(r)) => (false, r.as_str()),
            Err(e) => panic!("{input:?}: {e}"),
        };
        assert_eq!(accepted, valid_ref, "{input:?}");
        assert_eq!(value, input);
        assert_eq!(value.as_ptr(), storage);
        match RepoPath::parse(input) {
            Ok(path) => assert_eq!((true, path.as_str()), (valid_path, input)),
            Err(GitHubError::InvalidPath(path)) => {
                assert_eq!((false, path.as_str()), (valid_path, input))
            }
            Err(e) => panic!("{input:?}: {e}"),
        }
    }
}

#[test]
fn path_encoding_preserves_separators_and_escapes_reserved_and_utf8_bytes() {
    for (raw, expected) in [
        ("main?recursive=0", "main%3Frecursive%3D0"),
        ("ref#frag", "ref%23frag"),
        ("a b", "a%20b"),
        ("a\\..\\b", "a%5C..%5Cb"),
        ("100%", "100%25"),
        ("a&b", "a%26b"),
        ("ref+1", "ref%2B1"),
        ("a@b", "a%40b"),
        ("a[0]", "a%5B0%5D"),
        ("a;b", "a%3Bb"),
        ("feature/my-branch", "feature/my-branch"),
        ("refs/heads/a:b", "refs/heads/a:b"),
        ("docs/日本語.md", "docs/%E6%97%A5%E6%9C%AC%E8%AA%9E.md"),
    ] {
        assert_eq!(encode_path(raw).to_string(), expected, "{raw}");
    }
}

#[test]
fn line_range_accepts_range_open_ended_and_first_n_forms() {
    assert_eq!(parse_line_range("1-80").unwrap(), 1..=80);
    assert_eq!(parse_line_range("50-").unwrap(), 50..=usize::MAX);
    assert_eq!(parse_line_range("100").unwrap(), 1..=100);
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
    for invalid in [
        "0",
        "80-1",
        "0-10",
        "",
        " -2 ",
        "1-2-3",
        "０",
        &format!("{max}0-"),
    ] {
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
        ("src/main.rs", "blob"),
    ];
    for prefix in [
        None,
        Some("src/"),
        Some("src"),
        Some("README.md"),
        Some("missing"),
    ] {
        for glob in [None, Some("*.rs"), Some("src/*.rs")] {
            let mut response = TreeResponse {
                tree: entries
                    .map(|(path, kind)| {
                        serde_json::from_value(serde_json::json!({"path": path, "type": kind}))
                            .unwrap()
                    })
                    .into(),
                truncated: true,
            };
            let path = prefix.map(|p| RepoPath::parse(p).unwrap());
            let matcher = glob.map(|p| parse_pattern(p).unwrap());
            response.retain_files(path, matcher.as_ref());
            assert!(response.truncated);
            let paths: Vec<_> = response.tree.iter().map(|e| e.path.as_str()).collect();
            let expected: Vec<_> = entries
                .into_iter()
                .filter(|(path, kind)| {
                    *kind == "blob"
                        && prefix.is_none_or(|p| {
                            p.trim_end_matches('/') == path.split('/').next().unwrap()
                        })
                        && glob.is_none_or(|g| {
                            path.ends_with(".rs") && (g == "*.rs" || path.starts_with("src/"))
                        })
                })
                .map(|(path, _)| path)
                .collect();
            assert_eq!(paths, expected, "{prefix:?} {glob:?}");
        }
    }
}

#[test]
fn github_name_components_allow_only_ascii_slug_characters_and_exclude_dot_segments() {
    for (name, expected) in [
        ("facebook", true),
        ("my-repo.js", true),
        ("repo_name", true),
        ("", false),
        (".", false),
        ("..", false),
        ("repo?q", false),
        ("repo#frag", false),
        ("a/b", false),
        ("文", false),
        ("Facebook", true),
        ("repo2", true),
        ("my repo", false),
        ("repo\n", false),
    ] {
        assert_eq!(is_valid_github_name(name), expected, "{name:?}");
    }
    for byte in 0..=127u8 {
        let name = format!("a{}b", char::from(byte));
        let expected = matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-');
        assert_eq!(is_valid_github_name(&name), expected, "{name:?}");
    }
}
