mod builder;
mod config;
pub(crate) mod doctor;
mod errors;
mod input;
mod params;
mod query;
mod repo;
mod save;
mod typo;

pub(crate) use errors::ScoutError;
pub(crate) use params::Command;

#[cfg(test)]
use builder::ScoutBuilder;
use config::RuntimeConfig;

use std::future::Future;
#[cfg(test)]
use std::sync::Arc;

use reqwest::Client;
use tokio::sync::{OnceCell, watch};
use tokio::time::{Instant, timeout, timeout_at};
use tracing::warn;

use crate::brave::client::{BraveClient, BraveError};
use crate::envelope::{CommandOutput, Degradation};
use crate::fetch::Fetcher;
use crate::fetch::converter::FetchResult;
use crate::github::GitHubClient;
use crate::openalex::OpenAlexClient;
use crate::parallel::{ParallelClient, ParallelError};
#[cfg(test)]
use crate::secret_source::SecretSource;
use crate::secret_source::{Credential, Secrets};
use crate::wayback::WaybackClient;
use crate::yaml::truncate_and_reneutralize;

use crate::envelope::DegradedReason;

const MAX_FETCH_OUTPUT_BYTES: usize = 100_000;

pub(crate) struct Scout {
    http: Client,
    search_http: Client,
    fetcher: Fetcher,
    brave: OnceCell<BraveClient>,
    parallel: OnceCell<ParallelClient>,
    #[cfg(test)]
    brave_endpoint: Option<String>,
    #[cfg(test)]
    parallel_endpoint: Option<String>,
    github: OnceCell<GitHubClient>,
    wayback: WaybackClient,
    openalex: OpenAlexClient,
    config: RuntimeConfig,
    secrets: Secrets,
}

macro_rules! search_client {
    ($field:ident, $credential:ident, $client:ident, $error:ident, $endpoint:ident) => {
        async fn $field(&self) -> Result<&$client, $error> {
            self.$field
                .get_or_try_init(|| async {
                    let key = self
                        .secrets
                        .fetch(Credential::$credential)
                        .await?
                        .ok_or($error::ApiKeyNotSet)?;
                    let client = $client::new(self.search_http.clone(), key, self.config.retry);
                    #[cfg(test)]
                    let client = client.with_test_endpoint(self.$endpoint.as_deref());
                    Ok(client)
                })
                .await
        }
    };
}

impl Scout {
    pub(crate) fn cancel_handle(&self) -> &watch::Sender<bool> {
        self.fetcher.cancel_handle()
    }

    async fn github(&self) -> &GitHubClient {
        self.github
            .get_or_init(|| async {
                let token = self.secrets.optional_token(Credential::GitHub).await;
                GitHubClient::from_secret(self.http.clone(), token, self.config.retry)
            })
            .await
    }

    search_client!(brave, Brave, BraveClient, BraveError, brave_endpoint);
    search_client!(
        parallel,
        Parallel,
        ParallelClient,
        ParallelError,
        parallel_endpoint
    );

    async fn with_github_timeout(
        &self,
        label: &str,
        fut: impl Future<Output = Result<CommandOutput, ScoutError>>,
    ) -> Result<CommandOutput, ScoutError> {
        let budget = self.config.github_timeout;
        timeout(budget, fut)
            .await
            .unwrap_or_else(|_| Err(self.github_timeout_error(label)))
    }

    fn github_timeout_error(&self, label: &str) -> ScoutError {
        let budget = self.config.github_timeout;
        warn!(
            command = label,
            timeout_secs = budget.as_secs(),
            "command timed out"
        );
        ScoutError::timeout(label, budget, None)
    }

    async fn run_search(
        &self,
        params: params::SearchParams,
        depth: Option<u8>,
        evidence: bool,
    ) -> Result<CommandOutput, ScoutError> {
        let (label, budget) = if depth.is_some() {
            ("research", self.config.research_timeout)
        } else {
            ("search", self.config.search_timeout)
        };
        let deadline = Instant::now() + budget;
        let mut selected = None;
        timeout_at(
            deadline,
            self.search(params, depth, evidence, &mut selected, deadline),
        )
        .await
        .unwrap_or_else(|_| {
            if let Some(depth) = depth {
                warn!(depth, timeout_secs = budget.as_secs(), "research timed out");
            }
            Err(ScoutError::timeout(label, budget, selected))
        })
    }

    pub(crate) async fn run(&self, cmd: Command) -> Result<CommandOutput, ScoutError> {
        match cmd {
            Command::Doctor => Ok(doctor::report().await),
            Command::Search(params) => self.run_search(params, None, false).await,
            Command::Fetch(params) => self.fetch(params).await,
            Command::Research(params) => {
                self.run_search(params.search, Some(params.depth), params.evidence)
                    .await
            }
            Command::RepoTree(params) => {
                self.with_github_timeout("repo-tree", self.repo_tree(params))
                    .await
            }
            Command::RepoRead(params) => self.repo_read(params).await,
            Command::RepoOverview(params) => {
                self.with_github_timeout("repo-overview", self.repo_overview(params))
                    .await
            }
        }
    }
}

fn fetch_output(
    result: &FetchResult,
    copy_note: Option<(String, DegradedReason)>,
) -> Result<CommandOutput, ScoutError> {
    let mut body = result.with_heading_offset(2);
    let mut notes = String::new();
    let mut degradation = Degradation::default();
    if let Some((note, reason)) = copy_note {
        notes = format!("> Note: {note}\n\n");
        degradation.push(note, reason);
    }
    for rule in result.degradations() {
        notes.push_str(rule.markdown);
        degradation.push(rule.fetch_note, rule.reason);
    }
    if !notes.is_empty() {
        notes.push_str(&body);
        body = notes.into();
    }
    result.evidence_notes(&mut degradation);
    let truncated = body.len() > MAX_FETCH_OUTPUT_BYTES;
    let markdown = truncate_and_reneutralize(body, MAX_FETCH_OUTPUT_BYTES).into_owned();
    let mut data = query::to_data_value(result, "fetch result")?;
    if result.evidence.is_some() {
        data["evidence"]["quality"]["markdown_truncated"] = truncated.into();
    }
    Ok(CommandOutput::with_degradation(markdown, data, degradation))
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod builder_tests;
#[cfg(test)]
mod concurrency_tests;
#[cfg(test)]
mod image_fetch_tests;
#[cfg(test)]
mod open_access_tests;
#[cfg(test)]
mod provider_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod repo_io_tests;
#[cfg(test)]
mod repo_request_flow_tests;
#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod wayback_tests;
