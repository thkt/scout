mod common;

#[path = "common/tests.rs"]
mod common_tests;

use common::assert_cli_failure;
use std::process::{Command, Output};
use std::time::Duration;

fn fetch_command() -> Command {
    let mut cmd = common::scout_with_clean_env();
    cmd.args(["--json", "fetch", "http://example.com/"]);
    cmd
}

#[test]
fn complete_and_partial_results_keep_the_body_on_stdout_in_both_formats() {
    let mislabeled = b"Primary source: It\x92s a fine day, isn\x92t it? \x93Quoted\x94 text.";
    let url = "http://example.com/";
    for (body, reason) in [
        (b"Primary source: clean text".as_slice(), None),
        (mislabeled.as_slice(), Some("DECODE_UNCERTAIN")),
    ] {
        for json in [false, true] {
            let mut cmd = common::fetch(url);
            cmd.env("RUST_LOG", "off").args(json.then_some("--json"));
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(b"text/plain; charset=utf-8"),
                body
            ));
            let (markdown, stderr) = common::fetch_markdown(output, json, url, reason);
            assert!(stderr.is_empty(), "{stderr}");
            if !json {
                assert_eq!(
                    markdown.contains("> Note: Character encoding"),
                    reason.is_some()
                );
            }
            assert!(markdown.contains("Primary source:"));
        }
    }
}

#[test]
fn access_wall_pages_keep_their_body_with_a_note_and_exit_1() {
    let page = |head: &str, body: &str| {
        format!(
            "<html><head><title>{head}</title></head><body><main><h1>{head}</h1><p>{body}</p></main>\
            <script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate/chl_page/v1?ray=cf-chl\"></script></body></html>"
        )
    };
    let detail = "Primary source: this text stays in the output so the caller can judge it. \
        It is long enough for readability extraction without any JavaScript rendering.";
    let late = format!(
        "{} sign in to continue",
        "Ordinary article sentence. ".repeat(200)
    );
    let long = format!(
        "Sign in to continue. {}",
        "Ordinary article sentence. ".repeat(500)
    );
    let url = "http://example.com/";
    for (content_type, body, reason) in [
        (
            "text/html",
            page("Just a moment...", detail),
            Some("ACCESS_WALL"),
        ),
        (
            "text/html",
            page("Sign in to continue", detail),
            Some("ACCESS_WALL"),
        ),
        (
            "text/html",
            page("Making sure you’re not a bot", detail),
            Some("ACCESS_WALL"),
        ),
        (
            "text/html",
            page("您访问的页面不存在", detail),
            Some("ACCESS_WALL"),
        ),
        ("text/html", page("Gardening notes", &late), None),
        ("text/html", page("Gardening notes", &long), None),
        ("text/html", page("Gardening notes", detail), None),
        (
            "text/plain; charset=utf-8",
            format!("Just a moment... {detail}"),
            None,
        ),
        (
            "application/pdf",
            include_str!("fixtures/access_wall.pdf").to_owned(),
            None,
        ),
    ] {
        for json in [false, true] {
            let mut cmd = common::fetch(url);
            cmd.env("RUST_LOG", "off").args(json.then_some("--json"));
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(content_type.as_bytes()),
                body.as_bytes()
            ));
            let (markdown, stderr) = common::fetch_markdown(output, json, url, reason);
            assert!(stderr.is_empty(), "{stderr}");
            assert!(markdown.contains("Primary source:") || markdown.contains("Ordinary article"));
            if !json {
                assert_eq!(
                    markdown.contains("> Note: This page looks like a login, access-denied, bot-check or not-found page, not the requested content."),
                    reason.is_some(),
                    "{markdown}"
                );
            }
        }
    }
}

#[test]
fn short_pages_with_content_images_keep_their_body_with_a_note_and_exit_1() {
    let page = |text: &str, image: &str| {
        format!(
            "<html><head><title>Notice</title></head><body><main><article><p>{text}</p>{image}</article></main></body></html>"
        )
    };
    let short = format!("Primary source: {}", "お知らせ".repeat(71));
    let long = format!("Primary source: {}", "お知らせ".repeat(250));
    let flagged = Some("TEXT_IN_IMAGES");
    let url = "http://example.com/";
    let html = |text: &str, image: &str| ("text/html", page(text, image).into_bytes());
    for (raw, (content_type, body), reason) in [
        (
            false,
            html(&short, r#"<img src="/notice.png" width="800">"#),
            flagged,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="3">"#),
            flagged,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="32">"#),
            flagged,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" class="catalogo">"#),
            flagged,
        ),
        (
            false,
            html(
                &short,
                r#"<picture><source srcset="/notice.webp"></picture>"#,
            ),
            flagged,
        ),
        (
            false,
            html(&short, "<canvas width=\"800\" height=\"600\"></canvas>"),
            flagged,
        ),
        (
            true,
            html(
                &short,
                r#"<object type="image/png" data="/notice.png"></object>"#,
            ),
            flagged,
        ),
        (
            false,
            html(
                &short,
                r#"<object type="image/png" data="/notice.png"></object>"#,
            ),
            None,
        ),
        (
            true,
            html(
                &short,
                r#"<picture><source srcset="/notice.webp"></picture>"#,
            ),
            flagged,
        ),
        (
            true,
            html(&short, "<canvas width=\"800\" height=\"600\"></canvas>"),
            flagged,
        ),
        (
            true,
            html(&short, r#"<img src="/notice.png" width="800">"#),
            flagged,
        ),
        (
            false,
            html(&long, r#"<img src="/notice.png" width="800">"#),
            None,
        ),
        (false, html(&short, ""), None),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="2">"#),
            None,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" width="32" height="32">"#),
            None,
        ),
        (
            false,
            html(&short, r#"<img src="/notice.png" class="site-logo">"#),
            None,
        ),
        (
            false,
            html(&short, r#"<img src="/img/icon_32.png?v=1">"#),
            None,
        ),
        (
            false,
            (
                "text/plain; charset=utf-8",
                format!("{short} <img src=\"/notice.png\" width=\"800\">").into_bytes(),
            ),
            None,
        ),
        (
            false,
            (
                "application/pdf",
                include_bytes!("fixtures/japanese.pdf").to_vec(),
            ),
            None,
        ),
    ] {
        for json in [false, true] {
            let mut cmd = common::fetch(url);
            cmd.env("RUST_LOG", "off")
                .args(json.then_some("--json"))
                .args(raw.then_some("--raw"));
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(content_type.as_bytes()),
                &body
            ));
            let (markdown, stderr) = common::fetch_markdown(output, json, url, reason);
            assert!(stderr.is_empty(), "{stderr}");
            if content_type != "application/pdf" {
                assert!(markdown.contains("Primary source:"), "{markdown}");
            }
            if !json {
                assert_eq!(
                    markdown.contains("> Note: The extracted body is short and the page contains images; the content may be inside the images. Save an image with scout fetch <image URL> --output <path> to read it."),
                    reason.is_some(),
                    "{markdown}"
                );
            }
        }
    }
}

#[test]
fn missing_pdf_extractor_exits_74_with_an_io_error_on_stderr() {
    let pdf = include_bytes!("fixtures/japanese.pdf");
    let empty_path = tempfile::tempdir().unwrap();
    let mut cmd = common::scout_with_clean_env();
    cmd.env("PATH", empty_path.path())
        .args(["--json", "fetch", "http://example.com/guide.pdf"]);
    let output = crate::loopback_or_return!(common::with_http_response(
        &mut cmd,
        Some(b"application/pdf"),
        pdf
    ));
    let error = assert_cli_failure(&output, 74, "IO_ERROR", "missing pdftotext");
    assert!(error["message"].as_str().unwrap().contains("pdftotext"));
}

#[test]
fn fetch_rejects_oversized_declared_pdf_and_html_before_reading_the_body() {
    for (mime, size, message) in [
        (
            "application/pdf",
            64_000_001,
            "PDF input too large (>64000000 bytes)",
        ),
        (
            "text/html",
            10_000_001,
            "response too large (>10000000 bytes)",
        ),
    ] {
        let raw =
            format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {size}\r\n\r\n");
        let output = crate::loopback_or_return!(common::with_raw_response(
            &mut fetch_command(),
            raw.as_bytes()
        ));
        let error = assert_cli_failure(&output, 65, "DATA_ERROR", mime);
        assert_eq!(error["message"], message);
    }
}

#[cfg(unix)]
#[test]
fn streamed_pdf_input_allows_exactly_64_mb_without_a_declared_length() {
    let mut raw =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nConnection: close\r\n\r\n".to_vec();
    raw.reserve_exact(64_000_001);
    raw.resize(raw.len() + 64_000_000, b'x');
    let script = "/bin/cat >/dev/null\nprintf 'Full report'";
    let output = crate::loopback_or_return!(with_fake_pdftotext(script, true, |cmd| {
        common::with_raw_response(cmd, &raw)
    }));
    assert!(output.status.success(), "{output:?}");
    let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        envelope["data"]["markdown"]
            .as_str()
            .unwrap()
            .contains("Full report")
    );
    raw.push(b'x');
    let output = crate::loopback_or_return!(common::with_raw_response(&mut fetch_command(), &raw));
    let error = assert_cli_failure(&output, 65, "DATA_ERROR", "streamed PDF");
    assert_eq!(error["message"], "PDF input too large (>64000000 bytes)");
}

#[cfg(unix)]
#[test]
fn extracted_pdf_text_has_its_own_byte_limit_even_inside_utf8() {
    for (bytes, suffix, exit) in [
        (10_000_000, "", 0),
        (10_000_001, "", 65),
        (10_000_000, "日", 65),
    ] {
        let script = format!("/bin/cat >/dev/null\nprintf '%0{bytes}d%s' 1 '{suffix}'");
        let output = crate::loopback_or_return!(fetch_pdf_with_fake_pdftotext(&script, true));
        if exit == 0 {
            assert!(output.status.success(), "{:?}", output.stderr);
            assert!(output.stdout.len() >= bytes);
        } else {
            let error = assert_cli_failure(&output, exit, "DATA_ERROR", "PDF text");
            assert_eq!(
                error["message"],
                "extracted PDF text too large (>10000000 bytes)"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn invalid_utf8_within_the_pdf_text_limit_is_still_a_tool_error() {
    let output = crate::loopback_or_return!(fetch_pdf_with_fake_pdftotext(r"printf '\377'", true));
    assert_cli_failure(&output, 74, "IO_ERROR", "invalid PDF text");
}

#[cfg(unix)]
fn fetch_pdf_with_fake_pdftotext(script: &str, json: bool) -> Option<Output> {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    pdf.resize(1 << 20, b'0');
    with_fake_pdftotext(script, json, |cmd| {
        common::with_http_response(cmd, Some(b"application/pdf"), &pdf)
    })
}

#[cfg(unix)]
fn with_fake_pdftotext(
    script: &str,
    json: bool,
    run: impl FnOnce(&mut Command) -> Option<Output>,
) -> Option<Output> {
    use std::fs::{Permissions, set_permissions, write};
    use std::os::unix::fs::PermissionsExt;

    let bin = tempfile::tempdir().unwrap();
    let tool = bin.path().join("pdftotext");
    write(&tool, format!("#!/bin/sh\n{script}\n")).unwrap();
    set_permissions(&tool, Permissions::from_mode(0o755)).unwrap();
    let mut cmd = common::fetch("http://example.com/report.pdf");
    cmd.env("PATH", bin.path())
        .env("RUST_LOG", "off")
        .args(json.then_some("--json"));
    run(&mut cmd)
}

#[cfg(unix)]
#[test]
fn readable_header_does_not_hide_a_garbled_pdf_body() {
    // source: https://github.com/thkt/scout/issues/750
    let mut text = format!(
        "土木学会第71回年次学術講演会\n⥲ྜホ౯ⴠᮐ᪉ᘧ\n{}{}{}",
        "ྜホ ".repeat(100),
        "ᅜᅵ ".repeat(60),
        "\u{3}".repeat(171),
    );
    let counted = text.chars().filter(|c| !c.is_whitespace()).count();
    text.push_str(&"⥲".repeat(3_636 - counted));
    let script = format!("/bin/cat >/dev/null\nprintf '%s' '{text}'");
    let output = crate::loopback_or_return!(fetch_pdf_with_fake_pdftotext(&script, true));
    let (markdown, stderr) = common::fetch_markdown(
        output,
        true,
        "http://example.com/report.pdf",
        Some("PDF_TEXT_GARBLED"),
    );
    assert!(stderr.is_empty(), "{stderr}");
    assert!(markdown.contains(&text));
}

#[cfg(unix)]
#[test]
fn garbled_pdf_text_keeps_its_body_with_a_note_and_exit_1() {
    let garbled = "\u{E000}\u{FFFD}".repeat(60);
    let script = format!("/bin/cat >/dev/null\nprintf '%s\\n' 'Primary source: {garbled}'");
    for json in [false, true] {
        let output = crate::loopback_or_return!(fetch_pdf_with_fake_pdftotext(&script, json));
        if json {
            let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                envelope["notes"],
                serde_json::json!([
                    "The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source."
                ])
            );
        }
        let (markdown, stderr) = common::fetch_markdown(
            output,
            json,
            "http://example.com/report.pdf",
            Some("PDF_TEXT_GARBLED"),
        );
        assert!(stderr.is_empty(), "{stderr}");
        assert!(markdown.contains(&format!("Primary source: {garbled}")));
        assert_eq!(
            markdown.starts_with("> Note: The text extracted from this PDF looks garbled. Do not trust it as a faithful primary source.\n\n"),
            !json,
            "{markdown}"
        );
    }
}

#[test]
fn raw_pdf_keeps_fares_on_their_ticket_rows() {
    let url = "http://example.com/fares.pdf";
    for raw in [false, true] {
        let mut cmd = common::fetch(url);
        cmd.arg("--json").args(raw.then_some("--raw"));
        let output = crate::loopback_or_return!(common::with_http_response(
            &mut cmd,
            Some(b"application/pdf"),
            include_bytes!("fixtures/fares.pdf"),
        ));
        let (markdown, _) = common::fetch_markdown(output, true, url, None);
        let rows: Vec<_> = markdown
            .lines()
            .filter(|line| line.contains("yen"))
            .collect();
        assert_eq!(rows.len(), 2, "{markdown}");
        assert_eq!(rows[0].starts_with("Letter"), raw, "{markdown}");
        assert_eq!(rows[1].starts_with("Postcard"), raw, "{markdown}");
        assert!(rows[0].ends_with("110 yen") && rows[1].ends_with("85 yen"));
    }
}

#[test]
fn ordinary_pdf_text_from_poppler_exits_0_without_degraded_reasons() {
    let url = "http://example.com/report.pdf";
    for json in [false, true] {
        let mut cmd = common::fetch(url);
        cmd.env("RUST_LOG", "off").args(json.then_some("--json"));
        let output = crate::loopback_or_return!(common::with_http_response(
            &mut cmd,
            Some(b"application/pdf"),
            include_bytes!("fixtures/library_report.pdf"),
        ));
        let (markdown, stderr) = common::fetch_markdown(output, json, url, None);
        assert!(stderr.is_empty(), "{stderr}");
        assert!(
            markdown.contains("renovated so that more people can study there in the evening."),
            "{markdown}"
        );
        assert!(!markdown.contains("> Note:"), "{markdown}");
    }
}

#[cfg(unix)]
#[test]
fn a_failing_pdftotext_exits_74_unless_its_version_names_poppler() {
    let not_poppler =
        "PDF extraction requires Poppler pdftotext; the pdftotext on PATH is not Poppler";
    let unreadable = "PDF has no extractable text or could not be decoded";
    let version = |banner: &str, stream: &str| {
        format!("if [ \"$1\" = -v ]; then printf '%s\\n' '{banner}' {stream}; exit 0; fi")
    };
    let xpdf = version(
        "pdftotext version 4.05\nCopyright 1996-2024 Glyph & Cog, LLC",
        ">&2",
    );
    for (script, exit, code, message) in [
        (format!("{xpdf}\nexit 1"), 74, "IO_ERROR", not_poppler),
        (
            format!("{xpdf}\n/bin/cat >/dev/null\nexit 0"),
            74,
            "IO_ERROR",
            not_poppler,
        ),
        (
            format!(
                "{}\nexit 1",
                version("Copyright 2005-2022 The Poppler Developers", ">&2")
            ),
            65,
            "DATA_ERROR",
            unreadable,
        ),
        (
            format!(
                "{}\nexit 1",
                version("pdftotext version 22.02.0 (POPPLER)", "")
            ),
            65,
            "DATA_ERROR",
            unreadable,
        ),
        (
            format!("{xpdf}\n/bin/rm \"$0\"\nexit 1"),
            65,
            "DATA_ERROR",
            unreadable,
        ),
    ] {
        let output = crate::loopback_or_return!(fetch_pdf_with_fake_pdftotext(&script, true));
        let error = assert_cli_failure(&output, exit, code, &script);
        assert_eq!(error["message"], message, "{script}");
    }
}

#[test]
fn proxied_status_selects_exit_and_json_code() {
    let statuses = [
        (404, 66, "NOT_FOUND"),
        (403, 64, "USAGE_ERROR"),
        (400, 65, "DATA_ERROR"),
        (503, 75, "TEMP_FAILURE"),
    ];
    for (key, timeout, cases) in [
        ("HTTP_PROXY", None, statuses.as_slice()),
        ("ALL_PROXY", Some("5"), &[(404, 66, "NOT_FOUND")]),
    ] {
        for &(status, exit, code) in cases {
            let mut cmd = fetch_command();
            if let Some(timeout) = timeout {
                cmd.env("SCOUT_FETCH_TIMEOUT_SECS", timeout);
            }
            let server =
                common::spawn_http_proxy(status, Duration::ZERO, None, b"upstream response body");
            let output = crate::loopback_or_return!(common::with_proxy(&mut cmd, key, server));
            assert_cli_failure(&output, exit, code, &format!("{key} status {status}"));
        }
    }
}

#[test]
fn proxy_response_slower_than_fetch_timeout_exits_124_timeout() {
    let server = common::spawn_http_proxy(200, Duration::from_secs(2), None, b"too slow to matter");
    let output = crate::loopback_or_return!(common::with_proxy(
        fetch_command().env("SCOUT_FETCH_TIMEOUT_SECS", "1"),
        "HTTP_PROXY",
        server,
    ));
    let error = assert_cli_failure(&output, 124, "TIMEOUT", "slow proxy response");
    let message = error["message"]
        .as_str()
        .unwrap_or_else(|| panic!("error.message should be a string, got: {error}"));
    assert_eq!(
        message.matches("timed out").count(),
        1,
        "error.message should state the timeout once, got: {message}"
    );
}

#[test]
fn non_http_proxy_response_exits_104_unknown() {
    let output = crate::loopback_or_return!(common::with_raw_response(
        &mut fetch_command(),
        b"not an http response at all, just garbage bytes\r\n\r\n",
    ));
    assert_cli_failure(&output, 104, "UNKNOWN", "a non-HTTP proxy response");
}

#[test]
fn unparsable_http_proxy_value_exits_74_io_error() {
    let output = fetch_command()
        .env("HTTP_PROXY", "not a url with spaces")
        .output()
        .unwrap();

    assert_cli_failure(
        &output,
        74,
        "IO_ERROR",
        "an HTTP_PROXY value reqwest::Proxy::all cannot parse",
    );
}

#[cfg(all(unix, feature = "js-rendering"))]
#[path = "exit_code_contract/browser_cleanup.rs"]
mod browser_cleanup;

#[cfg(unix)]
#[test]
fn pdf_page_selection_keeps_source_numbers_and_detects_local_corruption() {
    use ring::digest::{SHA256, digest};
    let broken = "�".repeat(120);
    let script = format!(
        r#"[ "$*" = "-f 120 -l 123 -enc UTF-8 - -" ] || exit 2
/bin/cat >/dev/null
printf '{}\f\f見出し\f{}\f'"#,
        "Readable content ".repeat(1000),
        broken
    );
    let output = crate::loopback_or_return!(with_fake_pdftotext(&script, true, |cmd| {
        common::with_http_response(
            cmd.args(["--pages", "120-123", "--evidence"]),
            Some(b"application/pdf"),
            b"%PDF-1.4",
        )
    }));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        body["degraded_reasons"],
        serde_json::json!(["PDF_TEXT_GARBLED"])
    );
    let e = &body["data"]["evidence"];
    assert_eq!(e["quality"]["garbled_pages"], serde_json::json!([123]));
    assert_eq!(e["citations"][0]["number"], 120);
    let page = &e["citations"][3];
    assert_eq!(page["number"], 123);
    let hash = format!("{:?}", digest(&SHA256, broken.as_bytes()));
    assert_eq!(page["sha256"], hash.strip_prefix("SHA256:").unwrap());
}

#[test]
fn invalid_ranges_and_non_pdf_inputs_are_rejected() {
    for value in ["0", "-1", "3-1", "1-", "1-2-3", "2147483648", "+1"] {
        let output = fetch_command().args(["--pages", value]).output().unwrap();
        assert_cli_failure(&output, 64, "USAGE_ERROR", value);
    }
    let output = crate::loopback_or_return!(common::with_http_response(
        fetch_command().args(["--pages", "2"]),
        Some(b"text/plain"),
        b"text"
    ));
    let err = assert_cli_failure(&output, 65, "DATA_ERROR", "non PDF");
    assert_eq!(err["message"], "--pages requires a PDF response");
}

#[test]
fn doctor_reports_presence_without_printing_credentials() {
    for json in [false, true] {
        let output = common::scout_without_env()
            .env("PATH", "/nonexistent")
            .env("GH_TOKEN", "sensitive-value")
            .args(["doctor"])
            .args(json.then_some("--json"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("sensitive-value"));
        if json {
            let envelope: serde_json::Value = serde_json::from_str(&text).unwrap();
            let data = &envelope["data"];
            assert_eq!(data["environment"]["GH_TOKEN"], true);
            assert_eq!(data["environment"]["PARALLEL_API_KEY"], false);
            assert_eq!(data["keychain"], "unchecked");
            assert_eq!(data["gh"], "unchecked");
            assert_eq!(data["js_rendering"], cfg!(feature = "js-rendering"));
            assert!(data["pdftotext"].is_null());
        } else {
            assert!(text.contains("GH_TOKEN: set"));
            assert!(text.contains("Lightpanda: unavailable"));
        }
    }
}

#[cfg(unix)]
#[test]
fn doctor_accepts_version_numbers_only() {
    use std::fs::{Permissions, set_permissions, write};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    for (name, script) in [
        ("pdftotext", "echo 'pdftotext version 25.1.0' >&2"),
        ("browser", "echo '1.0.6'"),
    ] {
        let path = dir.path().join(name);
        write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        set_permissions(path, Permissions::from_mode(0o755)).unwrap();
    }
    let output = common::scout_without_env()
        .env("PATH", dir.path())
        .env("SCOUT_LIGHTPANDA", dir.path().join("browser"))
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["data"]["pdftotext"], "25.1.0");
    assert_eq!(envelope["data"]["lightpanda"], "1.0.6");
}

#[test]
fn doctor_lists_all_invalid_settings_without_echoing_values() {
    for json in [true, false] {
        let out = common::scout_with_clean_env()
            .env("SCOUT_FETCH_TIMEOUT_SECS", "0")
            .env("SCOUT_MAX_RETRIES", "private-value")
            .arg("doctor")
            .args(json.then_some("--json"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("private-value"));
        assert!(text.contains("SCOUT_FETCH_TIMEOUT_SECS") && text.contains("SCOUT_MAX_RETRIES"));
        assert!(text.contains("1..=600") && text.contains("0..=10") && text.contains("pdftotext"));
    }
    let out = fetch_command()
        .env("SCOUT_FETCH_TIMEOUT_SECS", "0")
        .output()
        .unwrap();
    assert_cli_failure(&out, 64, "USAGE_ERROR", "fetch");
}

#[test]
fn pdf_range_shortfall_keeps_available_pages_and_numbers() {
    for evidence in [true, false] {
        let mut cmd = fetch_command();
        cmd.args(["--pages", "1-99"])
            .args(evidence.then_some("--evidence"));
        let out = crate::loopback_or_return!(common::with_http_response(
            &mut cmd,
            Some(b"application/pdf"),
            include_bytes!("fixtures/japanese.pdf")
        ));
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            j["degraded_reasons"],
            serde_json::json!(["PDF_RANGE_INCOMPLETE"])
        );
        assert!(j["data"]["markdown"].as_str().unwrap().contains("AI評価"));
        if evidence {
            assert_eq!(j["data"]["evidence"]["citations"][0]["number"], 1);
        }
    }
}

#[test]
fn range_errors_and_broken_pdf_preserve_http_status() {
    for (range, bytes, expected) in [
        (
            "99",
            include_bytes!("fixtures/japanese.pdf").as_slice(),
            "requested start page 99",
        ),
        (
            "1",
            b"%PDF-corrupt".as_slice(),
            "PDF has no extractable text",
        ),
    ] {
        let output = crate::loopback_or_return!(common::with_http_response(
            fetch_command().args(["--pages", range, "--evidence"]),
            Some(b"application/pdf"),
            bytes
        ));
        let err = assert_cli_failure(&output, 65, "DATA_ERROR", "PDF");
        assert!(
            err["message"].as_str().unwrap().starts_with(expected),
            "{err}"
        );
        assert_eq!(err["attempts"][0]["status"], 200);
        assert_eq!(err["attempts"][0]["outcome"], "fetch_error");
    }
}

#[test]
fn fetch_reports_server_retry_delays_with_or_without_evidence() {
    for (status, header, expected) in [
        (429, "60", Some(60)),
        (503, "120", Some(120)),
        (503, "Sun, 06 Nov 1994 08:49:37 GMT", Some(0)),
        (429, "invalid", None),
        (502, "60", None),
    ] {
        let raw =
            format!("HTTP/1.1 {status} Busy\r\nRetry-After: {header}\r\nContent-Length: 0\r\n\r\n");
        let hint = match expected {
            Some(seconds) => format!("Retry after {seconds} seconds"),
            None => "Retry after a short delay".to_owned(),
        };
        for evidence in [false, true] {
            let out = crate::loopback_or_return!(common::with_raw_response(
                fetch_command().args(evidence.then_some("--evidence")),
                raw.as_bytes()
            ));
            let err = assert_cli_failure(&out, 75, "TEMP_FAILURE", "retry");
            assert_eq!(err["next_step"], hint);
            if evidence {
                let attempt = &err["attempts"][0];
                assert_eq!(attempt["outcome"], "http_error");
                assert_eq!(
                    attempt
                        .get("retry_after_secs")
                        .and_then(serde_json::Value::as_u64),
                    expected
                );
            } else {
                assert!(err.get("attempts").is_none());
            }
        }
    }
}

#[test]
fn only_the_shortened_display_exits_partial_and_json_keeps_the_full_text() {
    let body = "line of readable text\n".repeat(5000);
    for flag in [None, Some("--json"), Some("--evidence")] {
        let mut cmd = common::fetch("http://example.com/");
        cmd.args(flag);
        let output = crate::loopback_or_return!(common::with_http_response(
            &mut cmd,
            Some(b"text/plain; charset=utf-8"),
            body.as_bytes()
        ));
        if flag.is_none() {
            assert_eq!(output.status.code(), Some(1));
            assert!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .contains("(truncated: showing")
            );
        } else {
            assert!(output.status.success());
            let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(result["degraded"], false);
            assert!(
                result["data"]["markdown"]
                    .as_str()
                    .unwrap()
                    .ends_with(&body)
            );
            if flag == Some("--evidence") {
                assert_eq!(
                    result["data"]["evidence"]["quality"]["markdown_truncated"],
                    true
                );
            }
        }
    }
}

#[test]
fn empty_text_is_incomplete_with_or_without_evidence() {
    let url = "http://example.com/";
    for body in ["", " \n\u{3000}\t"] {
        for flag in [None, Some("--json"), Some("--evidence")] {
            let mut cmd = common::fetch(url);
            cmd.args(flag);
            let output = crate::loopback_or_return!(common::with_http_response(
                &mut cmd,
                Some(b"text/plain; charset=utf-8"),
                body.as_bytes()
            ));
            let (markdown, _) =
                common::fetch_markdown(output, flag.is_some(), url, Some("EMPTY_CONTENT"));
            if flag.is_none() {
                assert!(
                    markdown.contains("No body text was extracted"),
                    "{markdown}"
                );
            }
        }
    }
}
