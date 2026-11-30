mod builder;
mod config;
mod errors;
mod input;
mod params;
mod query;
mod repo;
mod save;
mod typo;

pub(crate) use errors::ScoutError;
pub(crate) use params::Command;

use builder::ScoutBuilder;
use config::RuntimeConfig;

use std::borrow::Cow;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::{OnceCell, watch};
use tokio::time::timeout;
use tracing::warn;

use crate::brave::client::BraveClient;
use crate::clock::Clock;
use crate::envelope::CommandOutput;
use crate::fetch::converter::FetchResult;
use crate::fetch::{DnsResolver, EgressMode};
use crate::github::GitHubClient;
use crate::secret_source::{Credential, SecretSource};
use crate::slack::SlackClient;
use crate::yaml::truncate_and_reneutralize;

#[cfg(test)]
use crate::envelope::DegradedReason;
#[cfg(test)]
use params::{
    FetchParams, RepoOverviewParams, RepoReadParams, RepoTreeParams, ResearchParams, SearchParams,
};

const MAX_FETCH_OUTPUT_BYTES: usize = 100_000;

pub(crate) struct Scout {
    http: Client,
    /// HTTP client with redirect following disabled for SSRF-safe fetching.
    /// Used by `fetch_page` which handles redirects manually with per-hop SSRF checks.
    fetch_http: Client,
    /// Lazy-initialized on first search or research. Other commands never read
    /// the Brave key, so they never run the Keychain lookup (DR-0039). Tests
    /// pre-set the cell via `ScoutBuilder::with_brave_endpoint`.
    brave: OnceCell<BraveClient>,
    /// Lazy-initialized on first GitHub API call. Non-GitHub commands
    /// (search, fetch, research) never pay the `gh auth token` cost.
    github: OnceCell<GitHubClient>,
    /// Lazy-initialized on first Slack permalink fetch. Mirrors `github`:
    /// non-Slack commands never read `SLACK_TOKEN`. Tests pre-set the cell via
    /// `ScoutBuilder::with_slack_endpoint`.
    slack: OnceCell<SlackClient>,
    /// Sticky shutdown flag delivered even to fetches queued after SIGINT/SIGTERM.
    /// Each CDP invocation subscribes afresh; a Notify would lose earlier wakeups.
    cancel: watch::Sender<bool>,
    /// Tunables overridable via `SCOUT_*` env vars.
    config: RuntimeConfig,
    /// Forwarded into `GitHubClient` on first `github()` call. Held on `Scout`
    /// rather than constructed inside `github()` so tests can inject before
    /// the `OnceCell` initializes.
    clock: Arc<dyn Clock>,
    /// Read inside the selected client's OnceCell initializer.
    secret_source: Arc<dyn SecretSource>,
    /// DNS resolver consulted by the SSRF pre-check on every fetch. Held on
    /// `Scout` so tests can swap a scripted resolver before any real DNS
    /// lookup runs.
    dns: Arc<dyn DnsResolver>,
    /// Egress mode detected once at construction (`ScoutBuilder::from_env`) and
    /// forwarded into every `fetch` via `FetchOptions.egress`. `Proxied` makes
    /// `fetch_page` skip the DNS pre-check and route through the proxy that
    /// `fetch_http` was built with; `Direct` keeps scout resolving and dialing.
    egress: EgressMode,
    /// Whether a repo-read 404 looks up path candidates. Only the JSON envelope
    /// renders them (DR-0010), so Markdown runs skip the repo and tree requests.
    not_found_candidates: bool,
}

impl Scout {
    /// Construct clients synchronously; token subprocesses remain lazy.
    pub(crate) fn new(not_found_candidates: bool) -> Result<Self, ScoutError> {
        Ok(ScoutBuilder::from_env()?
            .with_not_found_candidates(not_found_candidates)
            .build())
    }

    /// Share shutdown state with `lib::run` without borrowing `Scout`.
    pub(crate) fn cancel_handle(&self) -> watch::Sender<bool> {
        self.cancel.clone()
    }

    async fn github(&self) -> &GitHubClient {
        self.github
            .get_or_init(|| async {
                let token = self.secret_source.fetch(Credential::GitHub).await;
                GitHubClient::from_secret(self.http.clone(), self.config.max_retries, token)
                    .with_clock(self.clock.clone())
            })
            .await
    }

    /// Defer the Brave key read, and its Keychain lookup, until the first
    /// search or research.
    async fn brave(&self) -> Result<&BraveClient, ScoutError> {
        self.brave
            .get_or_try_init(|| async {
                let api_key = self.secret_source.fetch(Credential::Brave).await;
                BraveClient::from_secret(self.http.clone(), self.config.max_retries, api_key)
                    .map(|c| c.with_clock(self.clock.clone()))
                    .map_err(ScoutError::from)
            })
            .await
    }

    /// Defer the fallible Slack token read until the first Slack fetch.
    /// Tests can pre-set the client via ScoutBuilder.
    async fn slack(&self) -> Result<&SlackClient, ScoutError> {
        self.slack
            .get_or_try_init(|| async {
                let token = self.secret_source.fetch(Credential::Slack).await;
                SlackClient::from_secret(self.http.clone(), self.config.max_retries, token)
                    .map(|c| c.with_clock(self.clock.clone()))
                    .map_err(ScoutError::from)
            })
            .await
    }

    /// Cap a whole command: each HTTP call can exhaust its own timeout and
    /// retry budget, and rate-limit waits run up to `MAX_RETRY_AFTER_SECS`, so
    /// without this a command could take minutes in total.
    async fn with_command_timeout<F>(
        &self,
        label: &str,
        budget: Duration,
        fut: F,
    ) -> Result<CommandOutput, ScoutError>
    where
        F: Future<Output = Result<CommandOutput, ScoutError>>,
    {
        timeout(budget, fut).await.unwrap_or_else(|_| {
            warn!(
                command = label,
                timeout_secs = budget.as_secs(),
                "command timed out"
            );
            Err(ScoutError::timeout(format!(
                "{label} timed out after {}s",
                budget.as_secs()
            )))
        })
    }

    pub(crate) async fn run(&self, cmd: Command) -> Result<CommandOutput, ScoutError> {
        match cmd {
            Command::Search(params) => {
                self.with_command_timeout("search", self.config.search_timeout, self.search(params))
                    .await
            }
            Command::Fetch(params) => self.fetch(params).await,
            Command::Research(params) => self.research(params).await,
            Command::RepoTree(params) => {
                self.with_command_timeout(
                    "repo-tree",
                    self.config.github_timeout,
                    self.repo_tree(params),
                )
                .await
            }
            Command::RepoRead(params) => {
                self.with_command_timeout(
                    "repo-read",
                    self.config.github_timeout,
                    self.repo_read(params),
                )
                .await
            }
            Command::RepoOverview(params) => {
                self.with_command_timeout(
                    "repo-overview",
                    self.config.github_timeout,
                    self.repo_overview(params),
                )
                .await
            }
        }
    }
}

/// Put degradation notes in the body so non-JSON callers also see them.
/// Match research ordering: raw fallback before decoding uncertainty.
fn format_fetch_output(result: &FetchResult) -> String {
    let body = result.with_heading_offset(2);
    let mut output = String::new();
    result.push_markdown_notes(&mut output);
    if output.is_empty() {
        output = body.into_owned();
    } else {
        output.push_str(&body);
    }

    match truncate_and_reneutralize(&output, MAX_FETCH_OUTPUT_BYTES) {
        Cow::Borrowed(_) => output,
        Cow::Owned(truncated) => truncated,
    }
}

#[cfg(test)]
mod builder_tests;
#[cfg(test)]
mod concurrency_tests;
#[cfg(test)]
mod image_fetch_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod repo_io_tests;
#[cfg(test)]
mod repo_request_flow_tests;
#[cfg(test)]
mod slack_fetch_tests;
#[cfg(test)]
mod test_helpers;
