mod builder;
mod config;
mod errors;
mod input;
mod params;
mod query;
mod save;

pub(crate) use errors::ScoutError;
pub(crate) use params::Command;

#[cfg(test)]
use builder::ScoutBuilder;
use config::RuntimeConfig;

use reqwest::Client;
use std::borrow::Cow;
use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};

use crate::envelope::{CommandOutput, Degradation, Format};
use crate::fetch::Fetcher;
use crate::fetch::converter::FetchResult;
use crate::openalex::OpenAlexClient;

use crate::secret_source::Secrets;
use crate::wayback::WaybackClient;
use crate::yaml::truncate_and_reneutralize;

use crate::envelope::DegradedReason;

pub(crate) const MAX_FETCH_OUTPUT_BYTES: usize = 100_000;

pub(crate) struct Scout {
    format: Format,
    search_http: Client,
    fetcher: Fetcher,
    #[cfg(test)]
    brave_endpoint: Option<String>,
    #[cfg(test)]
    parallel_endpoint: Option<String>,
    wayback: WaybackClient,
    openalex: OpenAlexClient,
    config: RuntimeConfig,
    secrets: Secrets,
}

impl Scout {
    pub(crate) fn cancel_handle(&self) -> &watch::Sender<bool> {
        self.fetcher.cancel_handle()
    }

    pub(crate) async fn run(&self, cmd: Command) -> Result<CommandOutput, ScoutError> {
        let page_evidence = cmd.evidence();
        let mut output = match cmd {
            Command::Search(params) => {
                let budget = self.config.search_timeout;
                let mut selected = None;
                let deadline = Instant::now() + budget;
                timeout_at(deadline, self.search(params, &mut selected, deadline))
                    .await
                    .unwrap_or_else(|_| Err(ScoutError::timeout("search", budget, selected)))
            }
            Command::Fetch(params) => self.fetch(params).await,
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
    let truncated = notes.len() + result.markdown().len() > MAX_FETCH_OUTPUT_BYTES;
    if let Some(evidence) = &mut result.evidence {
        evidence.quality.markdown_truncated = truncated;
    }
    if format == Format::Markdown && truncated {
        degradation.push("Markdown display truncated", DegradedReason::PartialContent);
    }
    let markdown = format.markdown(|| {
        let body = if notes.is_empty() {
            Cow::Borrowed(result.markdown())
        } else {
            notes.push_str(result.markdown());
            Cow::Owned(notes)
        };
        truncate_and_reneutralize(body, MAX_FETCH_OUTPUT_BYTES).into_owned()
    });
    let data = format.data(&result, "fetch result")?;
    Ok(CommandOutput::with_degradation(markdown, data, degradation))
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod builder_tests;

#[cfg(test)]
mod image_fetch_tests;
#[cfg(test)]
mod open_access_tests;
#[cfg(test)]
mod provider_tests;
#[cfg(test)]
mod query_tests;

#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod wayback_tests;
