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

mod candidates;
mod evidence;
mod fallback;
mod metadata;
