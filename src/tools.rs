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
use tokio::sync::watch;
use tokio::time::{Instant, timeout, timeout_at};
use tracing::warn;

use crate::envelope::{CommandOutput, Degradation, Format};
use crate::fetch::Fetcher;
use crate::fetch::converter::FetchResult;
use crate::github::GitHubClient;
use crate::openalex::OpenAlexClient;
#[cfg(test)]
use crate::secret_source::SecretSource;
use crate::secret_source::{Credential, Secrets};
use crate::wayback::WaybackClient;
use crate::yaml::truncate_and_reneutralize;

use crate::envelope::DegradedReason;

const MAX_FETCH_OUTPUT_BYTES: usize = 100_000;

pub(crate) struct Scout {
    format: Format,
    http: Client,
    search_http: Client,
    fetcher: Fetcher,
    #[cfg(test)]
    brave_endpoint: Option<String>,
    #[cfg(test)]
    parallel_endpoint: Option<String>,
    #[cfg(test)]
    github_endpoint: Option<String>,
    wayback: WaybackClient,
    openalex: OpenAlexClient,
    config: RuntimeConfig,
    secrets: Secrets,
}

impl Scout {
    pub(crate) fn cancel_handle(&self) -> &watch::Sender<bool> {
        self.fetcher.cancel_handle()
    }

    async fn github(&self) -> GitHubClient {
        let token = self.secrets.optional_token(Credential::GitHub).await;
        let client = GitHubClient::from_secret(self.http.clone(), token, self.config.retry);
        #[cfg(test)]
        let client = client.with_test_endpoint(self.github_endpoint.as_deref());
        client
    }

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
        let page_evidence =
            cmd.evidence() && matches!(cmd, Command::Fetch(_) | Command::Research(_));
        let mut output = match cmd {
            Command::Doctor => Ok(doctor::report(self.format).await),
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
        }?;
        if !page_evidence {
            output.sort_data_keys();
        }
        Ok(output)
    }
}

impl Format {
    fn data<T: serde::Serialize>(
        self,
        value: &T,
        what: &str,
    ) -> Result<serde_json::Value, ScoutError> {
        if self == Self::Markdown {
            return Ok(serde_json::Value::Null);
        }
        serde_json::to_value(value)
            .map_err(|e| ScoutError::internal_bug(format!("failed to serialize {what}: {e}")))
    }
}

fn fetch_output(
    mut result: FetchResult,
    copy_note: Option<(String, DegradedReason)>,
    format: Format,
) -> Result<CommandOutput, ScoutError> {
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
    result.evidence_notes(&mut degradation);
    let notes_len = notes.len();
    let markdown = format.markdown(|| {
        let mut body = result.with_heading_offset(2);
        if !notes.is_empty() {
            notes.push_str(&body);
            body = notes.into();
        }
        if format == Format::Markdown && body.len() > MAX_FETCH_OUTPUT_BYTES {
            degradation.push("Markdown display truncated", DegradedReason::PartialContent);
        }
        truncate_and_reneutralize(body, MAX_FETCH_OUTPUT_BYTES).into_owned()
    });
    result.record_display_limit(2, notes_len, MAX_FETCH_OUTPUT_BYTES);
    let data = format.data(&result, "fetch result")?;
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
