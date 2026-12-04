use super::*;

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
        ("Makefile", ""),
        ("file.xyz", ""),
    ];
    for &(path, expected) in cases {
        assert_eq!(lang_for_path(path), expected, "{path}");
    }
}

#[test]
fn file_output_frames_the_literal_body_and_displays_declared_encoding() {
    for (path, lines, body, encoding, note, fence, language) in [
        (
            "src/main.rs",
            3,
            "    1\tfn main() {}\n",
            None,
            "",
            "```",
            "rust",
        ),
        ("config", 1, "    1\tkey=val", None, "", "```", ""),
        (
            "doc.md",
            3,
            "    1\t```\n    2\tsome code\n    3\t```\n",
            None,
            "",
            "````",
            "markdown",
        ),
        (
            "file.txt",
            2,
            "    1\thello\n",
            Some("shift_jis"),
            " [encoding: shift_jis]",
            "```",
            "",
        ),
        ("file.txt", 1, "    1\thello\n", None, "", "```", ""),
    ] {
        assert_eq!(
            format_file_content(path, lines, body, encoding),
            format!("{path} ({lines} lines){note}\n\n{fence}{language}\n{body}\n{fence}")
        );
    }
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
