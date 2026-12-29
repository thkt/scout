use super::*;

#[tokio::test]
async fn a_blocked_doi_is_read_from_the_open_access_pdf_with_a_note_and_exit_1() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    for (label, first) in [
        ("403", ResponseTemplate::new(403)),
        ("401", ResponseTemplate::new(401)),
        ("bot check", bot_check()),
    ] {
        library.reset().await;
        library.page_returns(DOI_TARGET, first).await;
        library
            .work_returns(json_ok(work(&open(Some(PDF_URL), None), &[])))
            .await;
        library.page_returns(PDF_TARGET, pdf()).await;

        let output = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap();
        let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
        assert!(
            stdout.starts_with(&format!("> Note: {}\n\n", note(PDF_URL))),
            "{label}: {stdout}"
        );
        assert!(stdout.contains(PDF_TEXT), "{label}: {stdout}");
        assert_eq!(
            envelope["degraded_reasons"],
            json!(["OPEN_ACCESS_COPY"]),
            "{label}"
        );
        assert_eq!(envelope["notes"], json!([note(PDF_URL)]), "{label}");
        assert_eq!(envelope["data"]["url"], PDF_URL, "{label}");
        assert_request_targets(&library.pages, &[DOI_TARGET, PDF_TARGET]).await;
        checked_requests(&library.api, 1).await;
    }
}

#[tokio::test]
async fn landing_pages_on_the_input_or_last_host_are_skipped_and_another_landing_page_is_read() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let redirect = || ResponseTemplate::new(302).insert_header("Location", PUBLISHER_URL);
    for (label, publisher) in [
        ("redirect notice", redirect_notice()),
        ("403", ResponseTemplate::new(403)),
        ("bot check", bot_check()),
    ] {
        library.reset().await;
        library.page_returns(DOI_TARGET, redirect()).await;
        library.page_returns(PUBLISHER_TARGET, publisher).await;
        let found = work(
            &open(None, Some("https://doi.org/10.1234/paper.42")),
            &[
                open(None, Some("https://DOI.org/10.1234/paper.42")),
                open(None, Some("https://publisher.example/article/42/full")),
                open(None, Some(LANDING_URL)),
            ],
        );
        library.work_returns(json_ok(found)).await;
        let final_url = "https://preprint.example/full/7";
        library
            .page_returns(
                LANDING_TARGET,
                ResponseTemplate::new(302).insert_header("Location", final_url),
            )
            .await;
        library.page_returns("/full/7", landing_page()).await;

        let output = scout
            .run_cli(["--json", "fetch", DOI_URL, "--oa"])
            .await
            .unwrap();
        let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
        assert!(stdout.contains(LANDING_BODY), "{label}: {stdout}");
        assert!(stdout.contains(&note(LANDING_URL)), "{label}: {stdout}");
        assert_eq!(
            envelope["degraded_reasons"],
            json!(["OPEN_ACCESS_COPY"]),
            "{label}"
        );
        assert_eq!(envelope["notes"], json!([note(LANDING_URL)]), "{label}");
        assert!(
            envelope["data"]["markdown"]
                .as_str()
                .unwrap()
                .contains(LANDING_BODY)
        );
        assert_eq!(envelope["data"]["url"], final_url, "{label}");
        assert_request_targets(
            &library.pages,
            &[DOI_TARGET, PUBLISHER_TARGET, LANDING_TARGET, "/full/7"],
        )
        .await;
    }
}

#[tokio::test]
async fn failed_or_walled_candidates_are_skipped_and_at_most_three_are_tried() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let mirror = |n: u8| format!("https://mirror.example/copy{n}.pdf");
    let locations: Vec<Value> = (1..=4).map(|n| open(Some(&mirror(n)), None)).collect();
    let original_error = {
        library
            .page_returns(DOI_TARGET, ResponseTemplate::new(403))
            .await;
        scout
            .run_cli(["fetch", DOI_URL])
            .await
            .unwrap_err()
            .diagnostic_line(true)
    };

    library.reset().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(&Value::Null, &locations)))
        .await;
    library
        .page_returns("/copy1.pdf", ResponseTemplate::new(404))
        .await;
    library.page_returns("/copy2.pdf", pdf()).await;
    let output = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap();
    let (stdout, _) = output.emitted_formats(ExitCode::from(1));
    assert!(stdout.contains(&note(&mirror(2))), "{stdout}");
    assert!(stdout.contains(PDF_TEXT), "{stdout}");
    assert_request_targets(&library.pages, &[DOI_TARGET, "/copy1.pdf", "/copy2.pdf"]).await;

    library.reset().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(&Value::Null, &locations)))
        .await;
    library
        .page_returns("/copy1.pdf", ResponseTemplate::new(404))
        .await;
    library.page_returns("/copy2.pdf", bot_check()).await;
    library
        .page_returns("/copy3.pdf", ResponseTemplate::new(500))
        .await;
    expect_get(&library.pages, "/copy4.pdf", 0, pdf()).await;
    let err = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap_err();
    err.assert_kind(ErrorCode::UsageError);
    assert_eq!(err.diagnostic_line(true), original_error);
    assert_request_targets(
        &library.pages,
        &[DOI_TARGET, "/copy1.pdf", "/copy2.pdf", "/copy3.pdf"],
    )
    .await;
}

#[tokio::test]
async fn a_pdf_candidate_answered_with_html_is_skipped_for_the_landing_page() {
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
    library.page_returns(LANDING_TARGET, landing_page()).await;

    let output = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap();
    let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
    assert!(stdout.contains(LANDING_BODY), "{stdout}");
    assert!(!stdout.contains("Preparing to download"), "{stdout}");
    assert_eq!(envelope["degraded_reasons"], json!(["OPEN_ACCESS_COPY"]));
    assert_eq!(envelope["notes"], json!([note(LANDING_URL)]));
    assert_eq!(envelope["data"]["url"], LANDING_URL);
    assert_request_targets(&library.pages, &[DOI_TARGET, PDF_TARGET, LANDING_TARGET]).await;
}

#[tokio::test]
async fn a_pdf_candidate_answered_with_html_alone_leaves_the_original_error() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    let original_error = scout
        .run_cli(["fetch", DOI_URL])
        .await
        .unwrap_err()
        .diagnostic_line(true);

    library.reset().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(&open(Some(PDF_URL), None), &[])))
        .await;
    library
        .page_returns(PDF_TARGET, download_interstitial())
        .await;
    let err = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap_err();
    err.assert_kind(ErrorCode::UsageError);
    assert_eq!(err.diagnostic_line(true), original_error);
    assert_request_targets(&library.pages, &[DOI_TARGET, PDF_TARGET]).await;
}

#[tokio::test]
async fn pdf_candidates_answered_with_html_count_toward_the_three_tried() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let mirror = |n: u8| format!("https://mirror.example/copy{n}.pdf");
    let locations: Vec<Value> = (1..=3).map(|n| open(Some(&mirror(n)), None)).collect();
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(
            &Value::Null,
            &[locations, vec![open(None, Some(LANDING_URL))]].concat(),
        )))
        .await;
    for n in 1..=3 {
        library
            .page_returns(&format!("/copy{n}.pdf"), download_interstitial())
            .await;
    }
    expect_get(&library.pages, LANDING_TARGET, 0, landing_page()).await;

    let err = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap_err();
    err.assert_kind(ErrorCode::UsageError);
    assert_request_targets(
        &library.pages,
        &[DOI_TARGET, "/copy1.pdf", "/copy2.pdf", "/copy3.pdf"],
    )
    .await;
}
