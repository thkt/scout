use crate::test_support::{json_ok, mount_get, test_client_builder};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use reqwest::redirect::Policy;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::fetch::StaticDnsResolver;
use crate::redacted::Redacted;
use crate::secret_source::{SecretFuture, SecretLookupError};

pub(super) fn cli_command<'a>(args: impl IntoIterator<Item = &'a str>) -> Command {
    use crate::cli::Cli;
    use clap::Parser;
    use std::iter::once;
    Cli::try_parse_from(once("scout").chain(args))
        .expect("valid test command")
        .command
}

pub(super) async fn expect_repo_get(
    server: &MockServer,
    resource: &str,
    response: ResponseTemplate,
) {
    let target = format!("/repos/owner/repo/{resource}");
    Mock::given(method("GET"))
        .and(move |request: &wiremock::Request| request.url[url::Position::BeforePath..] == target)
        .respond_with(response)
        .expect(1)
        .mount(server)
        .await;
}

pub(super) async fn mount_repo_info(server: &MockServer) {
    mount_get(
        server,
        "/repos/owner/repo",
        json_ok(serde_json::json!({
            "full_name": "owner/repo",
            "description": null,
            "html_url": "https://github.com/owner/repo",
            "default_branch": "main",
            "language": null,
            "stargazers_count": 0,
            "forks_count": 0,
            "open_issues_count": 0,
            "topics": null,
            "license": null
        })),
    )
    .await;
}

pub(super) fn scout_with_slack(endpoint: String) -> Scout {
    ScoutBuilder {
        slack_endpoint: Some(endpoint),
        ..ScoutBuilder::default()
    }
    .build()
}

pub(super) fn scout_with_github(brave_uri: &str, github_uri: &str) -> Scout {
    ScoutBuilder {
        github_endpoint: Some(github_uri.to_owned()),
        ..ScoutBuilder::with_brave_endpoint(brave_uri.to_owned())
    }
    .build()
}

pub(super) fn scout_with_github_timeout(
    brave_uri: &str,
    github_uri: &str,
    timeout: Duration,
) -> Scout {
    let mut scout = scout_with_github(brave_uri, github_uri);
    scout.config.github_timeout = timeout;
    scout
}

pub(super) fn scout_with_brave(brave_uri: &str) -> Scout {
    scout_with_github(brave_uri, "http://localhost:0")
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

pub(super) struct FailedLookup(pub(super) Credential);

impl SecretSource for FailedLookup {
    fn fetch(&self, credential: Credential) -> SecretFuture<'_> {
        Box::pin(async move {
            if credential == self.0 {
                Err(SecretLookupError::new(credential, "test lookup denied"))
            } else if credential == Credential::Brave {
                Ok(Redacted::new("brave-mock-key"))
            } else {
                Ok(None)
            }
        })
    }
}
