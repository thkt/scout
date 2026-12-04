use crate::test_support::{
    any_path, expect_get, expect_route, json_ok, repo_metadata, test_client_builder,
};
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;

use reqwest::redirect::Policy;
use wiremock::{MockServer, ResponseTemplate};

use super::*;
use crate::envelope::ErrorCode;
use crate::fetch::StaticDnsResolver;
use crate::redacted::Redacted;
use crate::secret_source::SecretLookupError;

impl CommandOutput {
    #[track_caller]
    pub(super) fn emitted_formats(self, expected_exit: ExitCode) -> (String, serde_json::Value) {
        let emit = |result, json_mode| {
            let mut stdout = Vec::new();
            let exit = crate::emit_success(result, json_mode, &mut stdout);
            assert_eq!(exit, expected_exit, "json_mode={json_mode}: {stdout:?}");
            stdout
        };
        let json = serde_json::from_slice(&emit(self.clone(), true)).unwrap();
        assert_eq!(json, serde_json::to_value(&self).unwrap());
        (String::from_utf8(emit(self, false)).unwrap(), json)
    }

    #[track_caller]
    pub(super) fn urls(&self, field: &str) -> Vec<&str> {
        self.data()[field]
            .as_array()
            .expect("array of result rows")
            .iter()
            .map(|row| row["url"].as_str().expect("result row URL"))
            .collect()
    }
}

impl Scout {
    pub(super) fn run_cli<'a>(
        &self,
        args: impl IntoIterator<Item = &'a str>,
    ) -> impl Future<Output = Result<CommandOutput, ScoutError>> {
        use crate::cli::Cli;
        use clap::Parser;
        use std::iter::once;
        let cli = Cli::try_parse_from(once("scout").chain(args)).expect("valid test command");
        self.run(cli.command)
    }
}

#[track_caller]
pub(super) fn assert_missing_path(err: &ScoutError, target: &str, candidates: &[&str]) {
    let message = format!("Not found: {target}");
    let hint = "Check that the repository or path exists, and that you have access";
    err.assert_kind(ErrorCode::NotFound);
    assert_eq!(err.message(), message);
    assert_eq!(err.candidates(), candidates);
    assert_eq!(err.to_string(), format!("{message} — {hint}"));
    let mut details = serde_json::json!({"code":"NOT_FOUND", "message":message, "next_step":hint, "retryable":false});
    if !candidates.is_empty() {
        details["candidates"] = serde_json::json!(candidates);
    }
    let actual: serde_json::Value = serde_json::from_str(&err.json_line()).unwrap();
    assert_eq!(actual, serde_json::json!({"error": details}));
}

pub(super) async fn expect_repo_get(
    server: &MockServer,
    resource: &str,
    response: ResponseTemplate,
) {
    let target = format!("/repos/owner/repo/{resource}");
    let route = any_path("GET")
        .and(move |request: &wiremock::Request| request.url[url::Position::BeforePath..] == target);
    expect_route(server, route, 1, response).await;
}

pub(super) async fn mount_repo_info(server: &MockServer) {
    let mut repo = repo_metadata("owner/repo");
    repo["topics"] = serde_json::Value::Null;
    expect_get(server, "/repos/owner/repo", 1, json_ok(repo)).await;
}

pub(super) fn scout_with_slack(endpoint: &str) -> Scout {
    let mut scout = ScoutBuilder::default().build();
    scout.slack = OnceCell::new_with(Some(SlackClient::with_base_url(
        scout.http.clone(),
        endpoint,
        scout.config.retry.clock,
    )));
    scout
}

impl Scout {
    pub(super) fn with_github_endpoint(mut self, endpoint: &str) -> Self {
        self.github = OnceCell::new_with(Some(GitHubClient::with_base_url(
            self.http.clone(),
            endpoint,
            self.config.retry.clock,
        )));
        self
    }
}

pub(super) fn scout_with_github(endpoint: &str) -> Scout {
    ScoutBuilder::default()
        .build()
        .with_github_endpoint(endpoint)
}

pub(super) fn scout_with_brave(endpoint: &str) -> Scout {
    ScoutBuilder::with_brave_endpoint(endpoint.into())
        .build()
        .with_github_endpoint("http://localhost:0")
}

pub(super) async fn mount_overview(
    server: &MockServer,
    readme: ResponseTemplate,
    blob: Option<ResponseTemplate>,
    lists: [ResponseTemplate; 3],
) {
    mount_repo_info(server).await;
    expect_repo_get(server, "readme", readme).await;
    if let Some(blob) = blob {
        expect_repo_get(server, "git/blobs/readme", blob).await;
    }
    let endpoints = [
        "issues?state=open&sort=updated&direction=desc&per_page=5",
        "pulls?state=open&sort=updated&direction=desc&per_page=5",
        "releases?per_page=3",
    ];
    for (endpoint, response) in endpoints.into_iter().zip(lists) {
        expect_repo_get(server, endpoint, response).await;
    }
}

impl ScoutBuilder {
    pub(super) fn with_brave_endpoint(endpoint: String) -> Self {
        Self {
            brave_endpoint: Some(endpoint),
            ..Self::with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
        }
    }

    pub(super) fn with_page_client(mut self, client: reqwest::Client) -> Self {
        self.fetch_http = Some(client);
        self.dns = Some(Arc::new(StaticDnsResolver::public()));
        self
    }
}

pub(super) fn scout_reaching(addr: SocketAddr) -> Scout {
    let fetch_http = test_client_builder()
        .redirect(Policy::none())
        .resolve("scout-test.example", addr)
        .build()
        .expect("test client builds");
    ScoutBuilder::default().with_page_client(fetch_http).build()
}

pub(super) fn failed_lookup(failed: Credential) -> SecretSource {
    Box::new(move |credential| {
        Box::pin(async move {
            if credential == failed {
                Err(SecretLookupError::new(credential, "test lookup denied"))
            } else if credential == Credential::Brave {
                Ok(Redacted::new("brave-mock-key"))
            } else {
                Ok(None)
            }
        })
    })
}
