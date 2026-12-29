use super::*;

#[cfg(unix)]
#[test]
fn pdf_page_selection_keeps_source_numbers_and_detects_local_corruption() {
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
    let start = usize::try_from(page["start_byte"].as_u64().unwrap()).unwrap();
    let end = usize::try_from(page["end_byte"].as_u64().unwrap()).unwrap();
    assert_eq!(
        &body["data"]["markdown"].as_str().unwrap()[start..end],
        broken
    );
    assert_eq!(page["kind"], "page");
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
fn pdf_range_shortfall_keeps_available_pages_and_numbers() {
    for evidence in [true, false] {
        let mut cmd = fetch_command();
        cmd.args(["--pages", "1-99"])
            .args(evidence.then_some("--evidence"));
        let out = crate::loopback_or_return!(common::with_http_response(
            &mut cmd,
            Some(b"application/pdf"),
            include_bytes!("../fixtures/japanese.pdf")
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
            include_bytes!("../fixtures/japanese.pdf").as_slice(),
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
