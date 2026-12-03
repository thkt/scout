use crate::parallel::ParallelClient;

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

#[cfg(test)]
use builder::ScoutBuilder;
use config::RuntimeConfig;

use std::borrow::Cow;
use std::future::Future;
#[cfg(test)]
use std::sync::Arc;

use reqwest::Client;
use tokio::sync::{OnceCell, watch};
use tokio::time::timeout;
use tracing::warn;

use crate::brave::client::{BraveClient, BraveError};
use crate::envelope::CommandOutput;
use crate::fetch::Fetcher;
use crate::fetch::converter::FetchResult;
use crate::github::GitHubClient;
#[cfg(test)]
use crate::secret_source::SecretSource;
use crate::secret_source::{Credential, Secrets};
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
    search_http: Client,
    fetcher: Fetcher,
    brave: OnceCell<BraveClient>,
    parallel: OnceCell<ParallelClient>,
    #[cfg(test)]
    brave_endpoint: Option<String>,
    #[cfg(test)]
    parallel_endpoint: Option<String>,
    github: OnceCell<GitHubClient>,
    slack: OnceCell<SlackClient>,
    config: RuntimeConfig,
    secrets: Secrets,
    not_found_candidates: bool,
}

impl Scout {
    pub(crate) fn cancel_handle(&self) -> watch::Sender<bool> {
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

    async fn brave(&self) -> Result<&BraveClient, BraveError> {
        self.brave
            .get_or_try_init(|| async {
                let key = self
                    .secrets
                    .fetch(Credential::Brave)
                    .await?
                    .ok_or(BraveError::ApiKeyNotSet)?;
                let client = BraveClient::new(self.search_http.clone(), key, self.config.retry);
                #[cfg(test)]
                let client = match &self.brave_endpoint {
                    Some(endpoint) => client.at_base_url(endpoint),
                    None => client,
                };
                Ok(client)
            })
            .await
    }

    async fn slack(&self) -> Result<&SlackClient, ScoutError> {
        self.slack
            .get_or_try_init(|| async {
                let token = self.secrets.optional_token(Credential::Slack).await;
                SlackClient::from_secret(self.http.clone(), token, self.config.retry)
                    .map_err(ScoutError::from)
            })
            .await
    }

    async fn with_github_timeout(
        &self,
        label: &str,
        fut: impl Future<Output = Result<CommandOutput, ScoutError>>,
    ) -> Result<CommandOutput, ScoutError> {
        let budget = self.config.github_timeout;
        timeout(budget, fut).await.unwrap_or_else(|_| {
            warn!(
                command = label,
                timeout_secs = budget.as_secs(),
                "command timed out"
            );
            Err(ScoutError::timeout(label, budget))
        })
    }

    pub(crate) async fn run(&self, cmd: Command) -> Result<CommandOutput, ScoutError> {
        match cmd {
            Command::Search(params) => {
                let budget = self.config.search_timeout;
                let mut selected = None;
                timeout(budget, self.search(params, &mut selected))
                    .await
                    .map_err(|_| ScoutError::search_timeout("search", budget, selected))?
            }
            Command::Fetch(params) => self.fetch(params).await,
            Command::Research(params) => {
                let depth = params.depth;
                let budget = self.config.research_timeout;
                let mut selected = None;
                timeout(budget, self.research(params, &mut selected))
                    .await
                    .unwrap_or_else(|_| {
                        warn!(depth, timeout_secs = budget.as_secs(), "research timed out");
                        Err(ScoutError::search_timeout("research", budget, selected))
                    })
            }
            Command::RepoTree(params) => {
                self.with_github_timeout("repo-tree", self.repo_tree(params))
                    .await
            }
            Command::RepoRead(params) => {
                let mut missing = None;
                self.with_github_timeout("repo-read", self.repo_read(params, &mut missing))
                    .await
                    .map_err(|error| missing.unwrap_or(error))
            }
            Command::RepoOverview(params) => {
                self.with_github_timeout("repo-overview", self.repo_overview(params))
                    .await
            }
        }
    }
}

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
mod budget_tests;
#[cfg(test)]
mod builder_tests;
#[cfg(test)]
mod concurrency_tests;
#[cfg(test)]
mod image_fetch_tests;
#[cfg(test)]
mod provider_tests;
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
