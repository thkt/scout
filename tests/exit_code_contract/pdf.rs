#[path = "pages.rs"]
mod pages;
use super::*;
#[cfg(unix)]
use std::process::Output;

#[test]
fn missing_pdf_extractor_exits_74_with_an_io_error_on_stderr() {
    let pdf = include_bytes!("../fixtures/japanese.pdf");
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
            include_bytes!("../fixtures/fares.pdf"),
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
            include_bytes!("../fixtures/library_report.pdf"),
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
