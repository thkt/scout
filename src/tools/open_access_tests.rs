use crate::test_support::{
    assert_request_targets, body_ok, checked_requests, expect_get, expect_route, get_route,
    https_fixture_client, json_ok, mock_server_or_skip, readable_article,
};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::query_param;
use wiremock::{MockServer, ResponseTemplate};

use super::{Scout, ScoutBuilder};
use crate::body_limit::MAX_API_RESPONSE_BYTES;
use crate::envelope::ErrorCode;

const DOI_URL: &str = "https://doi.org/10.1234/Paper.42";
const DOI_TARGET: &str = "/10.1234/Paper.42";
const WORK_PATH: &str = "/works/doi:10.1234/Paper.42";
const AVAILABILITY_PATH: &str = "/wayback/available";
const PDF_URL: &str = "https://repo.example/files/paper.pdf";
const PDF_TARGET: &str = "/files/paper.pdf";
const PDF_TEXT: &str = "AI評価";
const LANDING_URL: &str = "https://preprint.example/record/7";
const LANDING_TARGET: &str = "/record/7";
const LANDING_BODY: &str = "Open copy of the paper body";
const PUBLISHER_URL: &str = "https://publisher.example/article/42";
const PUBLISHER_TARGET: &str = "/article/42";
const HOSTS: [&str; 6] = [
    "doi.org",
    "publisher.example",
    "repo.example",
    "preprint.example",
    "mirror.example",
    "web.archive.org",
];

struct Library {
    api: MockServer,
    pages: MockServer,
}

macro_rules! library_or_skip {
    () => {
        Library {
            api: mock_server_or_skip!("open_access_tests::api"),
            pages: mock_server_or_skip!("open_access_tests::pages"),
        }
    };
}

fn bot_check() -> ResponseTemplate {
    let html = readable_article(
        "Just a moment...",
        "Just a moment...",
        "",
        "<p>Verify you are human by completing the action below.</p>",
    );
    body_ok(html, "text/html")
}

fn redirect_notice() -> ResponseTemplate {
    body_ok(
        r#"<html><head><title>Redirecting</title>
        <meta http-equiv="refresh" content="2; URL=/destination">
        </head><body onload="location.href='/destination'"></body></html>"#,
        "text/html",
    )
}

fn landing_page() -> ResponseTemplate {
    let payload = format!("<p>{LANDING_BODY}</p>");
    body_ok(
        readable_article("Preprint", "Preprint heading", "By A. Writer", &payload),
        "text/html",
    )
}

fn pdf() -> ResponseTemplate {
    body_ok(
        include_bytes!("../../tests/fixtures/japanese.pdf").to_vec(),
        "application/pdf",
    )
}

fn download_interstitial() -> ResponseTemplate {
    body_ok(
        "<html><head><title>Preparing to download ...</title></head><body></body></html>",
        "text/html",
    )
}

fn open(pdf_url: Option<&str>, landing_page_url: Option<&str>) -> Value {
    json!({"is_oa": true, "pdf_url": pdf_url, "landing_page_url": landing_page_url})
}

fn work(best: &Value, locations: &[Value]) -> Value {
    json!({
        "doi": "https://doi.org/10.1234/paper.42",
        "best_oa_location": best,
        "locations": locations,
    })
}

fn note(url: &str) -> String {
    format!(
        "The publisher page was not readable. This is an open-access copy found through OpenAlex: {url}"
    )
}

impl Library {
    async fn scout(&self) -> Scout {
        let pages = https_fixture_client(&self.pages, &HOSTS).await;
        ScoutBuilder {
            openalex_endpoint: Some(format!("{}/works/", self.api.uri())),
            wayback_endpoint: Some(format!("{}{AVAILABILITY_PATH}", self.api.uri())),
            ..ScoutBuilder::default()
        }
        .with_page_client(pages)
        .build()
    }

    async fn page_returns(&self, target: &str, response: ResponseTemplate) {
        expect_get(&self.pages, target, 1, response).await;
    }

    async fn work_returns(&self, response: ResponseTemplate) {
        let route =
            get_route(WORK_PATH).and(query_param("select", "doi,best_oa_location,locations"));
        expect_route(&self.api, route, 1, response).await;
    }

    async fn reset(&self) {
        self.api.reset().await;
        self.pages.reset().await;
    }
}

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
