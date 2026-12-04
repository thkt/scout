mod common;

use std::sync::atomic::Ordering;

#[test]
fn non_html_source_survives_normal_raw_markdown_and_json() {
    for (content_type, body) in [
        (
            "text/plain; charset=utf-8",
            "pub fn id<T>(x: T) -> T { x }\nLiteral: <secret>preserve me</secret> &amp; &\nTitle\n=====\n# comment\n\n",
        ),
        (
            " TEXT/PLAIN ; charset=UTF-8",
            "pub fn id<T>(x: T) -> T { x }\nLiteral: <secret>preserve me</secret> &amp; &\n<script>literal</script>\nTitle\n=====\n# comment\n\n",
        ),
        (
            "application/xml; charset=utf-8",
            "<catalog>\n<item id=\"42\">Primary <symbol>X</symbol> &amp; &#65;</item>\n</catalog>\n\n",
        ),
        (
            "text/markdown; charset=utf-8",
            "# Heading\n\nLiteral: <widget key=\"value\"> &amp; &#65;\n```rust\nlet x = \"<value>\";\n```\n\n",
        ),
        (
            "text/xml",
            "<p id=\"source\">Visible &amp; readable</p>\n<script>literal</script>\n",
        ),
        (
            "APPLICATION/RSS+XML; charset=UTF-8",
            "<rss><channel><title>Source</title><item id=\"42\" /></channel></rss>\n",
        ),
    ] {
        for raw in [false, true] {
            for json in [false, true] {
                let Some((markdown, stderr)) =
                    fetch(Some(content_type.as_bytes()), body, raw, json)
                else {
                    return;
                };
                assert_eq!(markdown, format!("---\n---\n\n{body}"));
                assert!(!stderr.contains("trying JS rendering"), "{stderr}");
                assert!(
                    !stderr.contains("extraction yielded too little content"),
                    "{stderr}"
                );
                assert!(
                    !stderr.contains("Readability extraction failed"),
                    "{stderr}"
                );
            }
        }
    }
}

#[test]
fn html_xhtml_and_untyped_responses_are_converted_as_html() {
    for content_type in [
        Some(b"text/html".as_slice()),
        Some(b"application/xhtml+xml"),
        Some(b""),
        None,
        Some(b"\xff"),
    ] {
        let body = format!(
            "<p>Visible &amp; readable {}</p><script>hidden</script>",
            "ordinary article content ".repeat(8)
        );
        let Some((markdown, _)) = fetch(content_type, &body, true, false) else {
            return;
        };
        assert!(markdown.contains("Visible & readable"), "{markdown}");
        assert!(!markdown.contains("<p>"), "{markdown}");
        assert!(!markdown.contains("hidden"), "{markdown}");
    }
}

#[test]
fn non_html_source_keeps_yaml_output_defense() {
    for content_type in ["text/plain", "text/markdown", "application/xml"] {
        for json in [false, true] {
            let Some((markdown, _)) = fetch(
                Some(content_type.as_bytes()),
                "before\n---\n...\nafter\n",
                false,
                json,
            ) else {
                return;
            };
            assert_eq!(markdown, "---\n---\n\nbefore\n***\n***\nafter\n");
        }
    }
}

fn fetch(
    content_type: Option<&[u8]>,
    body: impl AsRef<[u8]>,
    raw: bool,
    json: bool,
) -> Option<(String, String)> {
    let (proxy, connections, handle) = common::spawn_content_proxy(content_type, body.as_ref())?;
    let mut command = common::scout_with_clean_env();
    command
        .env("HTTP_PROXY", &proxy)
        .args(["fetch", "http://scout-audit.example/plain"]);
    if raw {
        command.arg("--raw");
    }
    if json {
        command.arg("--json");
    }
    let output = command.output().expect("scout should launch");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    handle.join().expect("proxy should finish");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostics");
    let markdown = if json {
        let envelope: serde_json::Value = serde_json::from_str(&stdout).expect("JSON envelope");
        assert_eq!(envelope["data"]["url"], "http://scout-audit.example/plain");
        assert_eq!(envelope["notes"], serde_json::json!([]));
        assert!(envelope.get("degraded_reasons").is_none(), "{envelope}");
        envelope["data"]["markdown"]
            .as_str()
            .expect("markdown body")
            .to_owned()
    } else {
        stdout
    };
    Some((markdown, stderr))
}

#[cfg(feature = "js-rendering")]
#[test]
fn missing_lightpanda_guidance_depends_on_whether_rendering_is_needed() {
    let empty_path = tempfile::tempdir().unwrap();
    let shell = "<body><div id=\"root\">Loading shell</div><script src=\"app.js\"></script></body>";
    let article = format!(
        "<html><body><article><p>{}</p></article></body></html>",
        "Complete article content. ".repeat(40)
    );
    for (body, flags, exit, hint) in [
        (article.as_str(), vec!["--js", "--json"], 64, true),
        (article.as_str(), vec![], 0, false),
        (shell, vec![], 0, true),
    ] {
        let Some((proxy, _, server)) =
            common::spawn_content_proxy(Some(b"text/html"), body.as_bytes())
        else {
            return;
        };
        let output = common::scout_with_clean_env()
            .env("PATH", empty_path.path())
            .env("HTTP_PROXY", proxy)
            .args(["fetch", "http://article.example/page"])
            .args(flags)
            .output()
            .unwrap();
        server.join().unwrap();
        let stderr = String::from_utf8(output.stderr.clone()).unwrap();
        assert_eq!(output.status.code(), Some(exit), "{stderr}");
        for text in [
            "https://github.com/lightpanda-io/browser/releases/tag/1.0.6",
            "PATH",
            "SCOUT_LIGHTPANDA",
        ] {
            assert_eq!(stderr.contains(text), hint, "{stderr}");
        }
        if exit == 64 {
            assert!(output.stdout.is_empty());
            assert_eq!(
                common::parse_envelope(&output, "forced JS")["error"]["code"],
                "USAGE_ERROR"
            );
        } else {
            let expected = if hint {
                "Loading shell"
            } else {
                "Complete article content."
            };
            assert!(String::from_utf8(output.stdout).unwrap().contains(expected));
            assert_eq!(stderr.contains("using original HTML"), hint);
        }
    }
}

#[cfg(feature = "js-rendering")]
#[test]
fn forced_js_reports_the_missing_selected_lightpanda_executable() {
    let Some((proxy, _, handle)) = common::spawn_mock_proxy_raw_response(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 0\r\n\r\n",
    ) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let output = common::scout_with_clean_env()
        .env("HTTP_PROXY", proxy)
        .env("SCOUT_LIGHTPANDA", dir.path().join("missing"))
        .args(["fetch", "--js", "http://scout-audit.example/article"])
        .output()
        .unwrap();
    handle.join().unwrap();
    assert_eq!(output.status.code(), Some(64));
    assert!(String::from_utf8_lossy(&output.stderr).contains("SCOUT_LIGHTPANDA"));
}

#[cfg(feature = "js-rendering")]
#[test]
fn forced_js_reports_an_unusable_profile_directory_as_an_io_error() {
    let Some((proxy, _, handle)) = common::spawn_content_proxy(Some(b"text/html"), b"") else {
        return;
    };
    let file = tempfile::NamedTempFile::new().unwrap();
    let output = common::scout_with_clean_env()
        .env("HTTP_PROXY", proxy)
        .env("SCOUT_LIGHTPANDA", "/bin/sh")
        .env("TMPDIR", file.path())
        .args(["fetch", "--js", "http://scout-audit.example/article"])
        .output()
        .unwrap();
    handle.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(74), "{stderr}");
    assert!(stderr.contains("create browser profile dir"), "{stderr}");
}

#[test]
fn pdf_text_is_extracted_through_the_cli() {
    if let Some((markdown, _)) = fetch(
        Some(b"application/pdf"),
        include_bytes!("fixtures/japanese.pdf"),
        false,
        true,
    ) {
        assert_eq!(markdown.trim_end(), "---\n---\n\nAI評価");
    }
}

#[test]
fn x_login_wall_is_a_fetch_error_with_no_article_output() {
    let body = "<title>Post / X</title><h2>Log in or sign up for X</h2>";
    let Some((proxy, _, handle)) = common::spawn_content_proxy(Some(b"text/html"), body.as_bytes())
    else {
        return;
    };
    let output = common::scout_with_clean_env()
        .env("HTTP_PROXY", proxy)
        .args([
            "fetch",
            "http://x.com/awilkinson/status/2127434438682542350",
            "--json",
        ])
        .output()
        .unwrap();
    handle.join().unwrap();
    assert_eq!(output.status.code(), Some(64));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("X requires login"));
}
