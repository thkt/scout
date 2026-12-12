use crate::test_support::{
    assert_request_targets, body_ok, checked_requests, expect_get, expect_route, get_route,
    https_fixture_client, json_ok, mock_server_or_skip, readable_article,
};
use std::process::ExitCode;

use serde_json::{Value, json};
use wiremock::matchers::query_param;
use wiremock::{MockServer, ResponseTemplate};

use super::{Scout, ScoutBuilder};
use crate::body_limit::MAX_API_RESPONSE_BYTES;
use crate::envelope::ErrorCode;

const ORIGINAL: &str = "https://gone.example/page?id=7&lang=en";
const ORIGINAL_TARGET: &str = "/page?id=7&lang=en";
const TIMESTAMP: &str = "20261211030539";
const SNAPSHOT: &str =
    "https://web.archive.org/web/20261211030539id_/https://gone.example/page?id=7&lang=en";
const SNAPSHOT_TARGET: &str = "/web/20261211030539id_/https://gone.example/page?id=7&lang=en";
const AVAILABILITY_PATH: &str = "/wayback/available";
const ARCHIVED_BODY: &str = "Archived primary source body";

struct Archive {
    api: MockServer,
    pages: MockServer,
}

macro_rules! archive_or_skip {
    () => {
        Archive {
            api: mock_server_or_skip!("wayback_tests::api"),
            pages: mock_server_or_skip!("wayback_tests::pages"),
        }
    };
}

fn capture(status: &str) -> Value {
    json!({"archived_snapshots": {"closest": {
        "available": true,
        "status": status,
        "timestamp": TIMESTAMP,
        "url": format!("http://web.archive.org/web/{TIMESTAMP}/{ORIGINAL}"),
    }}})
}

impl Archive {
    async fn scout(&self) -> Scout {
        let pages = https_fixture_client(&self.pages, &["gone.example", "web.archive.org"]).await;
        ScoutBuilder {
            wayback_endpoint: Some(format!("{}{AVAILABILITY_PATH}", self.api.uri())),
            ..ScoutBuilder::default()
        }
        .with_page_client(pages)
        .build()
    }

    async fn original_returns(&self, status: u16) {
        expect_get(&self.pages, "/page", 1, ResponseTemplate::new(status)).await;
    }

    async fn availability_returns(&self, response: ResponseTemplate) {
        let route = get_route(AVAILABILITY_PATH).and(query_param("url", ORIGINAL));
        expect_route(&self.api, route, 1, response).await;
    }

    async fn snapshot_returns(&self, response: ResponseTemplate) {
        expect_get(
            &self.pages,
            "/web/20261211030539id_/https://gone.example/page",
            1,
            response,
        )
        .await;
    }

    async fn reset(&self) {
        self.api.reset().await;
        self.pages.reset().await;
    }
}

#[tokio::test]
async fn archived_soft_404_keeps_the_capture_and_warns_about_the_missing_page() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    archive.original_returns(404).await;
    archive.availability_returns(json_ok(capture("200"))).await;
    let message = "We are sorry, the page you requested cannot be found.";
    let html = format!(
        "<title>{message}</title><body><h1>{message}</h1><p>The URL may be misspelled or the page you're looking for is no longer available.</p><img src='/figure.png'></body>"
    );
    archive.snapshot_returns(body_ok(html, "text/html")).await;

    let output = scout
        .run_cli(["fetch", ORIGINAL, "--wayback"])
        .await
        .unwrap();
    let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
    assert!(
        stdout.contains(message) && stdout.contains("bot-check"),
        "{stdout}"
    );
    assert_eq!(envelope["data"]["url"], SNAPSHOT);
    assert!(
        envelope["notes"][0]
            .as_str()
            .unwrap()
            .contains(&format!("captured at {TIMESTAMP}: {SNAPSHOT}"))
    );
    assert_eq!(
        envelope["degraded_reasons"],
        json!(["ARCHIVED_COPY", "ACCESS_WALL"])
    );
}

#[tokio::test]
async fn a_404_or_410_page_is_read_from_its_wayback_copy_with_a_note_and_exit_1() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    for status in [404, 410] {
        archive.reset().await;
        archive.original_returns(status).await;
        archive.availability_returns(json_ok(capture("200"))).await;
        archive
            .snapshot_returns(body_ok(ARCHIVED_BODY, "text/plain"))
            .await;

        let output = scout
            .run_cli(["fetch", ORIGINAL, "--wayback"])
            .await
            .unwrap();
        let note = format!(
            "The page returned {status}. This is the Internet Archive copy captured at {TIMESTAMP}: {SNAPSHOT}"
        );
        let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
        assert!(
            stdout.starts_with(&format!("> Note: {note}\n\n")),
            "{stdout}"
        );
        assert!(stdout.contains(ARCHIVED_BODY), "{stdout}");
        assert_eq!(envelope["degraded"], true);
        assert_eq!(envelope["degraded_reasons"], json!(["ARCHIVED_COPY"]));
        assert_eq!(envelope["notes"], json!([note]));
        assert_eq!(envelope["data"]["url"], SNAPSHOT);
        assert_request_targets(&archive.pages, &[ORIGINAL_TARGET, SNAPSHOT_TARGET]).await;
        checked_requests(&archive.api, 1).await;
    }
}

#[tokio::test]
async fn without_a_usable_wayback_copy_the_original_not_found_error_is_returned() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    archive.original_returns(404).await;
    let original_error = scout
        .run_cli(["fetch", ORIGINAL])
        .await
        .unwrap_err()
        .diagnostic_line(true);
    let oversized = format!(
        "{{\"archived_snapshots\":{{}},\"padding\":\"{}\"}}",
        "x".repeat(MAX_API_RESPONSE_BYTES)
    );
    let no_snapshot = json_ok(json!({"archived_snapshots": {}}));
    for (label, availability, snapshot) in [
        ("no snapshot", no_snapshot, None),
        ("capture status 404", json_ok(capture("404")), None),
        ("availability 503", ResponseTemplate::new(503), None),
        (
            "availability not JSON",
            body_ok("<html>busy</html>", "text/html"),
            None,
        ),
        (
            "availability over the API cap",
            body_ok(oversized, "application/json"),
            None,
        ),
        (
            "snapshot 404",
            json_ok(capture("200")),
            Some(ResponseTemplate::new(404)),
        ),
    ] {
        archive.reset().await;
        archive.original_returns(404).await;
        archive.availability_returns(availability).await;
        let mut targets = vec![ORIGINAL_TARGET];
        if let Some(response) = snapshot {
            archive.snapshot_returns(response).await;
            targets.push(SNAPSHOT_TARGET);
        }

        let err = scout
            .run_cli(["fetch", ORIGINAL, "--wayback"])
            .await
            .unwrap_err();
        err.assert_kind(ErrorCode::NotFound);
        assert_eq!(err.diagnostic_line(true), original_error, "{label}");
        assert_request_targets(&archive.pages, &targets).await;
        checked_requests(&archive.api, 1).await;
    }
}

#[tokio::test]
async fn a_410_without_a_wayback_copy_keeps_its_data_error() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    archive.original_returns(410).await;
    archive
        .availability_returns(json_ok(json!({"archived_snapshots": {}})))
        .await;
    let err = scout
        .run_cli(["fetch", ORIGINAL, "--wayback"])
        .await
        .unwrap_err();
    err.assert_kind(ErrorCode::DataError);
    assert_eq!(err.message(), "fetch failed: status 410");
    checked_requests(&archive.api, 1).await;
}

#[tokio::test]
async fn the_wayback_api_is_not_asked_unless_wayback_is_set_and_the_page_returned_404_or_410() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    for (status, wayback, kind) in [
        (403, true, ErrorCode::UsageError),
        (500, true, ErrorCode::TempFailure),
        (404, false, ErrorCode::NotFound),
        (410, false, ErrorCode::DataError),
    ] {
        archive.reset().await;
        archive.original_returns(status).await;
        let mut args = vec!["fetch", ORIGINAL];
        if wayback {
            args.push("--wayback");
        }
        let err = scout.run_cli(args).await.unwrap_err();
        err.assert_kind(kind);
        assert_eq!(err.message(), format!("fetch failed: status {status}"));
        checked_requests(&archive.api, 0).await;
        assert_request_targets(&archive.pages, &[ORIGINAL_TARGET]).await;
    }
}

#[tokio::test]
async fn relative_links_in_an_html_copy_resolve_against_the_original_url() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    let original = "https://gone.example/dir/page";
    let snapshot = format!("https://web.archive.org/web/{TIMESTAMP}id_/{original}");
    expect_get(&archive.pages, "/dir/page", 1, ResponseTemplate::new(404)).await;
    let route = get_route(AVAILABILITY_PATH).and(query_param("url", original));
    expect_route(&archive.api, route, 1, json_ok(capture("200"))).await;
    let links = r#"<p>Read <a href="/next">next</a>, <a href="other.html">other</a> and <a href="https://elsewhere.example/x">abs</a>.</p>"#;
    let html = readable_article("Archived", "Archived heading", "By A. Writer", links);
    expect_get(
        &archive.pages,
        format!("/web/{TIMESTAMP}id_/{original}"),
        1,
        body_ok(html, "text/html"),
    )
    .await;

    let output = scout
        .run_cli(["fetch", original, "--wayback"])
        .await
        .unwrap();
    let markdown = output.markdown();
    for link in [
        "[next](https://gone.example/next)",
        "[other](https://gone.example/dir/other.html)",
        "[abs](https://elsewhere.example/x)",
    ] {
        assert!(markdown.contains(link), "{link}: {markdown}");
    }
    assert!(
        !markdown.contains("](https://web.archive.org"),
        "{markdown}"
    );
    assert_eq!(output.data()["url"], snapshot.as_str());
    assert_request_targets(
        &archive.pages,
        &["/dir/page", &format!("/web/{TIMESTAMP}id_/{original}")],
    )
    .await;
}

#[tokio::test]
async fn redirected_archive_notes_identify_the_copy_actually_read() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    for (segment, time) in [
        ("20261212000000id_", "20261212000000"),
        ("latest", "unknown"),
    ] {
        archive.reset().await;
        archive.original_returns(404).await;
        archive.availability_returns(json_ok(capture("200"))).await;
        let path = format!("/web/{segment}/https://gone.example/page");
        let url = format!("https://web.archive.org{path}");
        archive
            .snapshot_returns(ResponseTemplate::new(302).insert_header("Location", url.as_str()))
            .await;
        expect_get(
            &archive.pages,
            &path,
            1,
            body_ok(ARCHIVED_BODY, "text/plain"),
        )
        .await;
        let output = scout
            .run_cli(["fetch", ORIGINAL, "--wayback"])
            .await
            .unwrap();
        let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
        assert_eq!(envelope["data"]["url"], url);
        assert_eq!(envelope["degraded_reasons"], json!(["ARCHIVED_COPY"]));
        assert!(stdout.contains(ARCHIVED_BODY));
        let note = envelope["notes"][0].as_str().unwrap();
        assert!(
            stdout.contains(note)
                && note.contains(&url)
                && note.contains(time)
                && !note.contains(TIMESTAMP),
            "{note}"
        );
    }
}

#[tokio::test]
async fn evidence_preserves_original_and_archive_urls_separately() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    archive.original_returns(410).await;
    archive.availability_returns(json_ok(capture("200"))).await;
    archive
        .snapshot_returns(body_ok(ARCHIVED_BODY, "text/plain"))
        .await;
    let result = scout
        .run_cli(["fetch", ORIGINAL, "--wayback", "--json", "--evidence"])
        .await
        .unwrap();
    let p = &result.data()["evidence"]["provenance"];
    assert_eq!(p["requested_url"], ORIGINAL);
    assert_eq!(p["archive_timestamp"], TIMESTAMP);
    assert_eq!(p["final_url"], SNAPSHOT);
    assert_eq!(p["source_kind"], "archived_copy");
    assert_eq!(
        result.data()["evidence"]["attempts"],
        json!([{"source":"original","outcome":"http_error","status":410},{"source":"wayback","outcome":"selected","status":200}])
    );
}

#[cfg(feature = "js-rendering")]
#[tokio::test]
#[ignore = "requires Lightpanda"]
async fn wayback_js_renders_the_snapshot_and_preserves_its_source() {
    use crate::test_support::BROWSER_FIXTURE;

    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    let html = readable_article(
        "Archived",
        "Archived heading",
        "By A. Writer",
        r#"
        <p id="report">Static edition</p>
        <script>
        const report = document.getElementById('report');
        report.textContent = ['Final', 'count', 19 + 23].join(' ');
        const link = document.createElement('a');
        link.href = 'details.html';
        link.textContent = 'Details';
        report.appendChild(link);
        </script>"#,
    );
    for js in [false, true] {
        archive.reset().await;
        archive.original_returns(404).await;
        archive.availability_returns(json_ok(capture("200"))).await;
        archive
            .snapshot_returns(body_ok(html.clone(), "text/html"))
            .await;
        let mut args = vec!["fetch", ORIGINAL, "--wayback"];
        if js {
            args.push("--js");
        }
        let output = BROWSER_FIXTURE
            .scope((SNAPSHOT, html.clone()), scout.run_cli(args))
            .await
            .unwrap();
        let (stdout, envelope) = output.emitted_formats(ExitCode::from(1));
        let markdown = envelope["data"]["markdown"].as_str().unwrap();
        for body in [stdout.as_str(), markdown] {
            assert_eq!(body.contains("Final count 42"), js, "{body}");
            assert_eq!(body.contains("Static edition"), !js, "{body}");
            assert_eq!(
                body.contains("[Details](https://gone.example/details.html)"),
                js,
                "{body}"
            );
        }
        assert_eq!(envelope["data"]["url"], SNAPSHOT);
        assert_eq!(envelope["degraded_reasons"], json!(["ARCHIVED_COPY"]));
        let note = format!(
            "The page returned 404. This is the Internet Archive copy captured at {TIMESTAMP}: {SNAPSHOT}"
        );
        assert_eq!(envelope["notes"], json!([note]));
        assert!(stdout.contains(&note));
        assert_request_targets(&archive.pages, &[ORIGINAL_TARGET, SNAPSHOT_TARGET]).await;
        checked_requests(&archive.api, 1).await;
    }
}

#[cfg(feature = "js-rendering")]
#[tokio::test]
async fn wayback_js_preserves_the_original_error_when_the_snapshot_fails() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    for (status, kind) in [(404, ErrorCode::NotFound), (410, ErrorCode::DataError)] {
        archive.reset().await;
        archive.original_returns(status).await;
        archive.availability_returns(json_ok(capture("200"))).await;
        archive.snapshot_returns(ResponseTemplate::new(403)).await;
        let error = scout
            .run_cli(["fetch", ORIGINAL, "--wayback", "--js"])
            .await
            .unwrap_err();
        error.assert_kind(kind);
        assert_eq!(error.message(), format!("fetch failed: status {status}"));
        assert_request_targets(&archive.pages, &[ORIGINAL_TARGET, SNAPSHOT_TARGET]).await;
        checked_requests(&archive.api, 1).await;
    }
}

#[tokio::test]
async fn wayback_evidence_distinguishes_missing_and_failed_lookups() {
    let archive = archive_or_skip!();
    let scout = archive.scout().await;
    for (response, reason) in [
        (json_ok(json!({"archived_snapshots":{}})), "no_candidates"),
        (ResponseTemplate::new(503), "http_error"),
        (body_ok("broken", "application/json"), "invalid_response"),
    ] {
        archive.reset().await;
        archive.original_returns(404).await;
        archive.availability_returns(response).await;
        let err = scout
            .run_cli(["fetch", ORIGINAL, "--wayback", "--evidence"])
            .await
            .unwrap_err();
        err.assert_kind(ErrorCode::NotFound);
        let j: serde_json::Value = serde_json::from_str(&err.diagnostic_line(true)).unwrap();
        let lookup = &j["error"]["attempts"][1];
        assert_eq!(lookup["source"], "wayback_lookup");
        assert_eq!(lookup["outcome"], reason);
    }
}
