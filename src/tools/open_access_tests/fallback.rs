use super::*;

#[tokio::test]
async fn without_a_readable_open_access_copy_the_original_result_is_returned() {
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
    let mut other = work(&open(Some(PDF_URL), None), &[]);
    other["doi"] = json!("https://doi.org/10.1234/paper.43");
    let closed = work(
        &json!({"is_oa": false, "pdf_url": PDF_URL, "landing_page_url": null}),
        &[open(None, Some(DOI_URL))],
    );
    for (label, response, candidate) in [
        ("another DOI", json_ok(other), None),
        ("no candidates", json_ok(closed), None),
        ("OpenAlex 503", ResponseTemplate::new(503), None),
        ("OpenAlex 404", ResponseTemplate::new(404), None),
        (
            "OpenAlex over the API cap",
            body_ok(
                format!(
                    "{{\"doi\":null,\"padding\":\"{}\"}}",
                    "x".repeat(MAX_API_RESPONSE_BYTES)
                ),
                "application/json",
            ),
            None,
        ),
        ("not JSON", body_ok("<html>busy</html>", "text/html"), None),
        (
            "candidate fails",
            json_ok(work(&open(Some(PDF_URL), None), &[])),
            Some(ResponseTemplate::new(404)),
        ),
    ] {
        for wall in [false, true] {
            library.reset().await;
            let first = if wall {
                bot_check()
            } else {
                ResponseTemplate::new(403)
            };
            library.page_returns(DOI_TARGET, first).await;
            library.work_returns(response.clone()).await;
            let mut targets = vec![DOI_TARGET];
            if let Some(candidate) = candidate.clone() {
                library.page_returns(PDF_TARGET, candidate).await;
                targets.push(PDF_TARGET);
            }

            let result = scout.run_cli(["fetch", DOI_URL, "--oa"]).await;
            if wall {
                let (_, envelope) = result.unwrap().emitted_formats(ExitCode::from(1));
                assert_eq!(
                    envelope["degraded_reasons"],
                    json!(["ACCESS_WALL"]),
                    "{label}"
                );
                assert_eq!(envelope["data"]["url"], DOI_URL, "{label}");
            } else {
                let err = result.unwrap_err();
                err.assert_kind(ErrorCode::UsageError);
                assert_eq!(err.diagnostic_line(true), original_error, "{label}");
            }
            assert_request_targets(&library.pages, &targets).await;
            checked_requests(&library.api, 1).await;
        }
    }
}

#[tokio::test]
async fn captcha_research_keeps_the_publisher_body_without_an_openalex_lookup() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let html =
        "<title>CAPTCHA usability</title><article>Our study compares CAPTCHA designs.</article>";
    library
        .page_returns(DOI_TARGET, body_ok(html, "text/html"))
        .await;
    let output = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--evidence"])
        .await
        .unwrap();
    let (_, envelope) = output.emitted_formats(ExitCode::from(0));
    assert!(
        envelope["data"]["markdown"]
            .as_str()
            .unwrap()
            .contains("Our study")
    );
    assert_eq!(
        envelope["data"]["evidence"]["attempts"][0]["outcome"],
        "selected"
    );
    checked_requests(&library.api, 0).await;
}

#[tokio::test]
async fn openalex_is_not_asked_without_oa_a_doi_url_or_a_blocked_first_fetch() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let publisher_403 = (PUBLISHER_URL, PUBLISHER_TARGET, ResponseTemplate::new(403));
    let doi_403 = (DOI_URL, DOI_TARGET, ResponseTemplate::new(403));
    let doi_wall = (DOI_URL, DOI_TARGET, bot_check());
    let doi_ok = (DOI_URL, DOI_TARGET, landing_page());
    let doi_500 = (DOI_URL, DOI_TARGET, ResponseTemplate::new(500));
    for ((url, target, response), oa) in [
        (publisher_403, true),
        (doi_403, false),
        (doi_wall, false),
        (doi_ok, true),
        ((DOI_URL, DOI_TARGET, redirect_notice()), false),
        ((PUBLISHER_URL, PUBLISHER_TARGET, redirect_notice()), true),
        (
            (
                DOI_URL,
                DOI_TARGET,
                body_ok("<title>Redirecting</title>", "text/html"),
            ),
            true,
        ),
        (
            (
                DOI_URL,
                DOI_TARGET,
                body_ok(
                    r#"<meta http-equiv="refresh" content="30"><title>Status</title>"#,
                    "text/html",
                ),
            ),
            true,
        ),
        (
            (
                DOI_URL,
                DOI_TARGET,
                body_ok(
                    "<title>Redirecting</title><p>Short abstract</p>",
                    "text/html",
                ),
            ),
            true,
        ),
        (
            (
                DOI_URL,
                DOI_TARGET,
                body_ok(
                    r#"<meta http-equiv="refresh" content="2;url=/next"><title>Redirecting</title><p>Redirecting traffic improves latency.</p>"#,
                    "text/html",
                ),
            ),
            true,
        ),
        (doi_500, true),
    ] {
        library.reset().await;
        library.page_returns(target, response).await;
        let mut args = vec!["fetch", url];
        if oa {
            args.push("--oa");
        }
        let _ = scout.run_cli(args).await;
        checked_requests(&library.api, 0).await;
        assert_request_targets(&library.pages, &[target]).await;
    }
}

#[tokio::test]
async fn with_oa_and_wayback_only_the_retry_for_the_first_status_runs() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    let timestamp = "20261211030539";
    let snapshot_target = format!("/web/{timestamp}id_/{DOI_URL}");
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(404))
        .await;
    let capture = json!({"archived_snapshots": {"closest": {
        "available": true, "status": "200", "timestamp": timestamp,
        "url": format!("http://web.archive.org/web/{timestamp}/{DOI_URL}"),
    }}});
    let availability = get_route(AVAILABILITY_PATH).and(query_param("url", DOI_URL));
    expect_route(&library.api, availability, 1, json_ok(capture)).await;
    library.page_returns(&snapshot_target, landing_page()).await;
    let output = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--wayback"])
        .await
        .unwrap();
    let (_, envelope) = output.emitted_formats(ExitCode::from(1));
    assert_eq!(envelope["degraded_reasons"], json!(["ARCHIVED_COPY"]));
    let requests = checked_requests(&library.api, 1).await;
    assert_eq!(requests[0].url.path(), AVAILABILITY_PATH);

    library.reset().await;
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(json_ok(work(&open(Some(PDF_URL), None), &[])))
        .await;
    library.page_returns(PDF_TARGET, pdf()).await;
    let output = scout
        .run_cli(["fetch", DOI_URL, "--oa", "--wayback"])
        .await
        .unwrap();
    let (_, envelope) = output.emitted_formats(ExitCode::from(1));
    assert_eq!(envelope["degraded_reasons"], json!(["OPEN_ACCESS_COPY"]));
    let requests = checked_requests(&library.api, 1).await;
    assert_eq!(requests[0].url.path(), WORK_PATH);
}

#[tokio::test]
async fn an_unresolved_redirect_keeps_the_original_notice_and_notes() {
    let library = library_or_skip!();
    let scout = library.scout().await;
    library.page_returns(DOI_TARGET, redirect_notice()).await;
    let original = scout
        .run_cli(["fetch", DOI_URL])
        .await
        .unwrap()
        .emitted_formats(ExitCode::from(1));
    assert_eq!(original.1["degraded_reasons"], json!(["REDIRECT_NOTICE"]));
    library.reset().await;
    library.page_returns(DOI_TARGET, redirect_notice()).await;
    library
        .work_returns(json_ok(work(&open(None, Some(LANDING_URL)), &[])))
        .await;
    library
        .page_returns(LANDING_TARGET, redirect_notice())
        .await;
    let result = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap();
    assert_eq!(result.emitted_formats(ExitCode::from(1)), original);
    assert_request_targets(&library.pages, &[DOI_TARGET, LANDING_TARGET]).await;
    checked_requests(&library.api, 1).await;
}

#[tokio::test]
async fn a_timed_out_candidate_keeps_the_original_redirect_notice() {
    let library = library_or_skip!();
    let mut scout = library.scout().await;
    library.page_returns(DOI_TARGET, redirect_notice()).await;
    let original = scout
        .run_cli(["fetch", DOI_URL, "--raw"])
        .await
        .unwrap()
        .emitted_formats(ExitCode::from(1));
    library.reset().await;
    library.page_returns(DOI_TARGET, redirect_notice()).await;
    library
        .work_returns(json_ok(work(&open(None, Some(LANDING_URL)), &[])))
        .await;
    library
        .page_returns(
            LANDING_TARGET,
            landing_page().set_delay(Duration::from_secs(3)),
        )
        .await;
    scout.config.fetch_timeout = Duration::from_millis(500);
    let result = scout
        .run_cli(["fetch", DOI_URL, "--raw", "--oa"])
        .await
        .unwrap();
    assert_eq!(result.emitted_formats(ExitCode::from(1)), original);
    assert_request_targets(&library.pages, &[DOI_TARGET, LANDING_TARGET]).await;
    checked_requests(&library.api, 1).await;
}

#[tokio::test]
async fn an_open_access_search_past_the_fetch_timeout_returns_the_original_error() {
    let library = library_or_skip!();
    let mut scout = library.scout().await;
    scout.config.fetch_timeout = Duration::from_millis(500);
    library
        .page_returns(DOI_TARGET, ResponseTemplate::new(403))
        .await;
    library
        .work_returns(
            json_ok(work(&open(Some(PDF_URL), None), &[])).set_delay(Duration::from_secs(3)),
        )
        .await;
    expect_get(&library.pages, PDF_TARGET, 0..=1, pdf()).await;
    let err = scout.run_cli(["fetch", DOI_URL, "--oa"]).await.unwrap_err();
    err.assert_kind(ErrorCode::UsageError);
    assert_eq!(err.message(), "fetch failed: status 403");
}
