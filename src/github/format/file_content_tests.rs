use super::*;

#[test]
fn rust_file_content_is_wrapped_in_a_rust_fenced_block() {
    let output = format_file_content("src/main.rs", 3, "    1\tfn main() {}\n", None);
    assert!(
        output.starts_with("src/main.rs (3 lines)\n\n```rust\n"),
        "should start with path header and ```rust fence, got:\n{output}"
    );
    assert!(
        output.ends_with("\n```"),
        "should end with closing fence, got:\n{output}"
    );
}

#[test]
fn lang_for_path_returns_canonical_identifier_for_known_extensions() {
    let cases: &[(&str, &str)] = &[
        ("main.rs", "rust"),
        ("app.ts", "typescript"),
        ("app.tsx", "tsx"),
        ("app.js", "javascript"),
        ("app.jsx", "jsx"),
        ("app.py", "python"),
        ("app.rb", "ruby"),
        ("app.go", "go"),
        ("App.java", "java"),
        ("main.c", "c"),
        ("main.h", "c"),
        ("main.cpp", "cpp"),
        ("main.hpp", "cpp"),
        ("README.md", "markdown"),
        ("data.json", "json"),
        ("config.yaml", "yaml"),
        ("config.yml", "yaml"),
        ("config.toml", "toml"),
        ("run.sh", "bash"),
        ("run.bash", "bash"),
        ("query.sql", "sql"),
        ("index.html", "html"),
        ("style.css", "css"),
    ];
    for &(path, expected) in cases {
        assert_eq!(
            lang_for_path(path),
            expected,
            "lang_for_path({path:?}) should return {expected:?}"
        );
    }
}

#[test]
fn lang_for_path_returns_empty_for_no_extension_and_unknown() {
    assert_eq!(lang_for_path("Makefile"), "", "no dot in path");
    assert_eq!(lang_for_path("file.xyz"), "", "unknown extension");
}

#[test]
fn file_content_fence_is_longer_than_any_inner_backtick_run() {
    let inner = "    1\t```\n    2\tsome code\n    3\t```\n";
    let output = format_file_content("doc.md", 3, inner, None);

    let lines: Vec<&str> = output.lines().collect();
    let fence: String = lines[2].chars().take_while(|&c| c == '`').collect();
    assert!(
        fence.len() > 3,
        "opening fence must be longer than the inner 3-backtick run, got {fence:?}"
    );
    assert_eq!(
        lines.last().copied(),
        Some(fence.as_str()),
        "closing fence must repeat the opening fence"
    );
}

#[test]
fn extensionless_file_content_gets_a_bare_fence() {
    let output = format_file_content("config", 1, "    1\tkey=val", None);
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(
        lines[2], "```",
        "fence line should be exactly ``` with no language suffix"
    );
}

#[test]
fn file_content_header_shows_the_encoding_label_when_given() {
    let output = format_file_content("file.txt", 2, "    1\thello\n", Some("shift_jis"));
    assert!(
        output.starts_with("file.txt (2 lines) [encoding: shift_jis]\n\n"),
        "header should include encoding label, got:\n{output}"
    );
}

#[test]
fn file_content_header_has_no_encoding_label_when_none_is_given() {
    let output = format_file_content("file.txt", 1, "    1\thello\n", None);
    assert!(
        output.starts_with("file.txt (1 lines)\n\n"),
        "header should omit encoding when None, got:\n{output}"
    );
    assert!(
        !output.contains("[encoding"),
        "should not contain encoding label"
    );
}

#[test]
fn fenced_file_preserves_content_and_trailing_line_endings() {
    for (body, fence) in [("", "```"), ("猫\n", "```"), ("\r\n```\n", "````")] {
        for (encoding, note) in [(None, ""), (Some("utf-8"), " [encoding: utf-8]")] {
            assert_eq!(
                format_file_content("a.rs", 2, body, encoding),
                format!("a.rs (2 lines){note}\n\n{fence}rust\n{body}\n{fence}")
            );
        }
    }
}
