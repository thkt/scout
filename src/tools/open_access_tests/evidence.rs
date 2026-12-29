use super::*;

#[tokio::test]
async fn notes_of_the_open_access_copy_follow_the_open_access_note() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let short = format!("Primary source: {}", "お知らせ".repeat(71));
    let html = format!(
        "<html><head><title>Notice</title></head><body><main><article><p>{short}</p><img src=\"/scan.png\" width=\"800\"></article></main></body></html>"
    );
    library.page_returns(DOI_TARGET, bot_check()).await;
    library
        .work_returns(json_ok(work(&open(None, Some(LANDING_URL)), &[])))
        .await;
    library
        .page_returns(LANDING_TARGET, body_ok(html, "text/html"))
        .await;

    let output = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap();
    let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
    assert!(
        stdout.starts_with(&format!("> Note: {}\n\n> Note: ", note(LANDING_URL))),
        "{stdout}"
    );
    assert_eq!(
        envelope["degraded_reasons"],
        json!(["OPEN_ACCESS_COPY", "TEXT_IN_IMAGES"])
    );
    assert_eq!(envelope["notes"][0], note(LANDING_URL));
}

#[tokio::test]
async fn evidence_distinguishes_the_requested_doi_from_the_actual_pdf_version() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    let mut location = open(Some(PDF_URL), None);
    location["version"] = json!("submittedVersion");
    library.work_returns(json_ok(work(&location, &[]))).await;
    library.page_returns(PDF_TARGET, pdf()).await;
    let output = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--json", "--evidence"])
        .await
        .unwrap();
    let e = &output.data()["evidence"];
    let p = &e["provenance"];
    assert_eq!(p["source_kind"], "open_access_copy");
    assert_eq!(p["openalex_version"], "submittedVersion");
    assert_eq!(
        e["attempts"],
        json!([{"source":"original","status":403,"outcome":"http_error"},{"source":"openalex_pdf","status":200,"outcome":"selected"}])
    );
    assert_eq!(p["requested_url"], DOI_URL);
    assert_eq!(p["final_url"], PDF_URL);
    assert_eq!(e["quality"]["warnings"], json!(["OPEN_ACCESS_COPY"]));
    assert_eq!(e["citations"][0]["kind"], "page");
    assert_eq!(e["citations"][0]["number"], 1);
    assert!(
        output
            .emitted_formats(ExitCode::from(1))
            .0
            .contains("preprint")
    );
}

#[tokio::test]
async fn failed_candidates_keep_the_original_denial_and_safe_attempts() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(&open(Some(PDF_URL), Some(LANDING_URL)), &[])))
        .await;
    library
        .page_returns(PDF_TARGET, download_interstitial())
        .await;
    library.page_returns(LANDING_TARGET, bot_check()).await;
    let err = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--evidence"])
        .await
        .unwrap_err();
    err.assert_kind(ErrorCode::UsageError);
    let line: Value = serde_json::from_str(&err.diagnostic_line(true)).unwrap();
    let e = &line["error"];
    assert_eq!(e["message"], "fetch failed: status 403");
    assert!(e["next_step"].as_str().unwrap().contains("Access denied"));
    assert_eq!(
        e["attempts"],
        json!([
 {"source":"original","status":403,"outcome":"http_error"},
 {"source":"openalex_pdf","status":200,"outcome":"content_mismatch"},
 {"source":"openalex_landing","status":200,"outcome":"access_wall"}])
    );
    assert_request_targets(&library.pages, &[DOI_TARGET, PDF_TARGET, LANDING_TARGET]).await;
}

#[tokio::test]
async fn a_candidate_cut_off_by_the_deadline_keeps_its_place_in_the_history() {
    let library = library_or_skip!();
    let mut scout = library.scout().await;
    scout.config.fetch_timeout = Duration::from_secs(1);
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(401))
        .await;
    library
        .work_returns(json_ok(work(&open(None, Some(LANDING_URL)), &[])))
        .await;
    library
        .page_returns(
            LANDING_TARGET,
            landing_page().set_delay(Duration::from_secs(3)),
        )
        .await;
    let err = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--evidence"])
        .await
        .unwrap_err();
    let line: Value = serde_json::from_str(&err.diagnostic_line(true)).unwrap();
    let e = &line["error"];
    assert!(e["next_step"].as_str().unwrap().contains("authentication"));
    assert_eq!(
        e["attempts"][1],
        json!({"source":"openalex_landing","status":null,"outcome":"timeout"})
    );
}
