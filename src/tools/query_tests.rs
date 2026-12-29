mod evidence;
mod fetch;
mod metadata;
mod refresh;
mod search;

use crate::test_support::{
    WINDOWS_1252_HTML, any_path, body_ok, checked_requests, expect_get, expect_route,
    https_fixture_client, json_ok, mock_server_or_skip, mount_get, ok_after_secs, redirect,
};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use super::test_helpers::*;
use super::*;
use crate::envelope::ErrorCode;
use crate::fetch::StaticDnsResolver;
use crate::fetch::converter::plain_text_result;
use serde_json::json;

use wiremock::{MockServer, ResponseTemplate};

async fn scout_with_pages(server: &MockServer, hosts: &[&str]) -> Scout {
    ScoutBuilder::with_parallel_endpoint(server.uri())
        .with_page_client(https_fixture_client(server, hosts).await)
        .build()
}

async fn article_evidence(server: &MockServer, scout: &Scout, html: String) -> CommandOutput {
    expect_get(server, "/article", 1, body_ok(html, "text/html")).await;
    scout
        .run_cli(["fetch", "https://source.example/article", "--evidence"])
        .await
        .unwrap()
}
