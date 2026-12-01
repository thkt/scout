use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use reqwest::redirect::Policy;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::fetch::StaticDnsResolver;
use crate::redacted::Redacted;
use crate::secret_source::{SecretFuture, SecretLookupError};
use crate::test_support::test_client_builder;

pub(super) async fn mount_repo_info(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/owner/repo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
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
        })))
        .mount(server)
        .await;
}

pub(super) fn scout_with_github(brave_uri: &str, github_uri: &str) -> Scout {
    ScoutBuilder::for_test()
        .with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
        .with_brave_endpoint(brave_uri)
        .with_github_endpoint(github_uri)
        .build()
}

pub(super) fn scout_with_github_timeout(
    brave_uri: &str,
    github_uri: &str,
    timeout: Duration,
) -> Scout {
    ScoutBuilder::for_test()
        .with_secrets(&[("BRAVE_SEARCH_API_KEY", "test-key")])
        .with_brave_endpoint(brave_uri)
        .with_github_endpoint(github_uri)
        .with_github_timeout(timeout)
        .build()
}

pub(super) fn scout_with_brave(brave_uri: &str) -> Scout {
    scout_with_github(brave_uri, "http://localhost:0")
}

pub(super) fn scout_reaching(addr: SocketAddr) -> Scout {
    let fetch_http = test_client_builder()
        .redirect(Policy::none())
        .resolve("scout-test.example", addr)
        .build()
        .expect("test client builds");
    ScoutBuilder::for_test()
        .with_dns(Arc::new(StaticDnsResolver::public()))
        .with_fetch_http(fetch_http)
        .build()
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
