use super::*;

async fn landing_with_metadata(library: &Library, metadata: &str, alternatives: &[Value]) {
    library.reset().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(&open(None, Some(LANDING_URL)), alternatives)))
        .await;
    library
        .page_returns(
            LANDING_TARGET,
            body_ok(format!("{metadata}<p>First copy</p>"), "text/html"),
        )
        .await;
}

const OTHER_DOI: &str = r#"<meta name="citation_doi" content="10.9999/other">"#;

#[tokio::test]
async fn conflicting_copy_is_kept_only_when_no_better_copy_is_readable() {
    let library = library_or_skip!();
    let mut scout = library.scout().await;
    scout.config.fetch_timeout = Duration::from_millis(500);
    let matching = r#"<meta name="dc.identifier" content="https://doi.org/10.1234/paper.42">"#;
    let other = r#"<meta name="citation_doi" content="10.8888/other">"#;
    let copy = |meta: &str| body_ok(format!("{meta}<p>Second copy</p>"), "text/html");
    let alternatives = [open(None, Some(PUBLISHER_URL))];
    for (response, outcome, flag) in [
        (copy(matching), "selected", "--evidence"),
        (copy(""), "selected", "--evidence"),
        (copy(matching), "selected", "--json"),
        (copy(""), "selected", "--json"),
        (copy(other), "doi_mismatch", "--evidence"),
        (ResponseTemplate::new(404), "http_error", "--evidence"),
        (ResponseTemplate::new(404), "http_error", "--raw"),
        (
            landing_page().set_delay(Duration::from_secs(3)),
            "timeout",
            "--evidence",
        ),
    ] {
        landing_with_metadata(&library, OTHER_DOI, &alternatives).await;
        library.page_returns(PUBLISHER_TARGET, response).await;
        let output = scout
            .run_cli(["fetch", DOI_URL, "--oa", flag])
            .await
            .unwrap();
        let (markdown, envelope) = output.emitted_formats(ExitCode::from(1));
        let data = &envelope["data"];
        let selected = outcome == "selected";
        if flag == "--evidence" {
            let attempts = &data["evidence"]["attempts"];
            assert_eq!(
                attempts[1]["outcome"],
                if selected { "doi_mismatch" } else { "selected" }
            );
            assert_eq!(attempts[2]["outcome"], outcome);
        } else {
            assert!(data.get("evidence").is_none());
        }
        if flag == "--raw" {
            assert!(markdown.contains("different DOI") && markdown.contains("First copy"));
        }
        if selected {
            assert_eq!(data["url"], PUBLISHER_URL);
            assert_eq!(envelope["degraded_reasons"], json!(["OPEN_ACCESS_COPY"]));
        } else {
            assert_eq!(data["url"], LANDING_URL);
            assert_eq!(
                envelope["degraded_reasons"],
                json!(["OPEN_ACCESS_COPY", "DOI_MISMATCH"])
            );
        }
    }
}

#[tokio::test]
async fn declared_doi_is_preserved_and_only_conflicts_warn() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let matching = r#"<meta name="citation_doi" content="10.1234/paper.42">"#;
    let dc = |value: &str| format!(r#"<meta name="dc.identifier" content="{value}">"#);
    let expected = Some("10.1234/paper.42");
    for (metadata, declared, warning) in [
        (matching.to_owned(), expected, None),
        (dc("10.0.0.1/path") + matching, expected, None),
        (dc("10.9999/other") + matching, expected, None),
        (dc("https://doi.org/10.0.0.1/path"), None, None),
        (OTHER_DOI.to_owned() + matching, None, Some("AMBIGUOUS_DOI")),
        (
            OTHER_DOI.to_owned(),
            Some("10.9999/other"),
            Some("DOI_MISMATCH"),
        ),
    ] {
        let alternatives = [open(None, Some(PUBLISHER_URL))];
        let others = if warning == Some("DOI_MISMATCH") {
            &[][..]
        } else {
            &alternatives
        };
        landing_with_metadata(&library, &metadata, others).await;
        let output = scout
            .run_cli(["fetch", DOI_URL, "--oa", "--evidence"])
            .await
            .unwrap();
        let e = &output.data()["evidence"];
        assert_eq!(e["provenance"]["doi"], "10.1234/Paper.42");
        assert_eq!(e["provenance"]["declared_doi"], json!(declared));
        let (_, json) = output.emitted_formats(ExitCode::from(1));
        let mut reasons = vec!["OPEN_ACCESS_COPY"];
        reasons.extend(warning);
        assert_eq!(json["degraded_reasons"], json!(reasons));
        assert_request_targets(&library.pages, &[DOI_TARGET, LANDING_TARGET]).await;
    }
}

#[tokio::test]
async fn empty_landings_do_not_hide_a_later_pdf() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    for response in [
        ResponseTemplate::new(204),
        body_ok("   ", "text/plain"),
        body_ok(
            "<div role='main'></div><footer>About our journal</footer>",
            "text/html",
        ),
    ] {
        library.reset().await;
        library
            .page_returns(DOI_TARGET, ResponseTemplate::new(403))
            .await;
        library
            .work_returns(json_ok(work(
                &open(None, Some(LANDING_URL)),
                &[open(Some(PDF_URL), None)],
            )))
            .await;
        library.page_returns(LANDING_TARGET, response).await;
        library.page_returns(PDF_TARGET, pdf()).await;
        let output = scout
            .run_cli(["fetch", DOI_URL, "--oa", "--evidence"])
            .await
            .unwrap();
        assert_eq!(output.data()["url"], PDF_URL);
        assert_eq!(
            output.data()["evidence"]["attempts"][1]["outcome"],
            "empty_content"
        );
    }
}

#[tokio::test]
async fn openalex_lookup_failures_are_distinct_from_absent_copies() {
    let library = library_or_skip!();
    let mut scout = library.scout().await;
    scout.config.fetch_timeout = Duration::from_secs(1);
    for (response, outcome, status) in [
        (json_ok(work(&Value::Null, &[])), "no_candidates", None),
        (ResponseTemplate::new(429), "http_error", Some(429)),
        (
            body_ok("bad json", "application/json"),
            "invalid_response",
            None,
        ),
        (
            ResponseTemplate::new(200).set_delay(Duration::from_secs(3)),
            "timeout",
            None,
        ),
    ] {
        library.reset().await;
        library
            .page_returns(DOI_TARGET, ResponseTemplate::new(403))
            .await;
        library.work_returns(response).await;
        let err = scout
            .run_cli(["fetch", DOI_URL, "--oa", "--evidence"])
            .await
            .unwrap_err();
        let j: Value = serde_json::from_str(&err.diagnostic_line(true)).unwrap();
        assert_eq!(j["error"]["message"], "fetch failed: status 403");
        assert_eq!(
            j["error"]["attempts"][1],
            json!({"source":"openalex_lookup","status":status,"outcome":outcome})
        );
    }
}

#[tokio::test]
async fn page_selection_allows_a_doi_wall_but_requires_a_pdf_copy() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    for response in [bot_check(), redirect_notice()] {
        library.reset().await;
        library.page_returns(DOI_TARGET, response).await;
        library
            .work_returns(json_ok(work(
                &open(None, Some(LANDING_URL)),
                &[open(Some(PDF_URL), None)],
            )))
            .await;
        library.page_returns(LANDING_TARGET, landing_page()).await;
        library.page_returns(PDF_TARGET, pdf()).await;
        let output = scout
            .run_cli(["fetch", DOI_URL, "--oa", "--evidence", "--pages", "1"])
            .await
            .unwrap();
        assert_eq!(output.data()["url"], PDF_URL);
        assert_eq!(
            output.data()["evidence"]["attempts"][1]["outcome"],
            "content_mismatch"
        );
        assert_eq!(output.data()["evidence"]["citations"][0]["number"], 1);
    }
    library.reset().await;
    library.page_returns(DOI_TARGET, bot_check()).await;
    library.work_returns(json_ok(work(&Value::Null, &[]))).await;
    let err = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--pages", "1"])
        .await
        .unwrap_err();
    err.assert_kind(ErrorCode::DataError);
}
