use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use tokio::time::timeout;
use tracing::{info, warn};

use crate::brave::client::{BraveClient, BraveError};
use crate::envelope::{CommandOutput, Degradation, DegradedReason};
use crate::fetch::converter::PageDegradation;
use crate::fetch::{FetchError, PageOptions, RedactedLogUrl};
use crate::parallel::{ParallelClient, ParallelError};
use crate::search::engine::{FETCH_TIMEOUT, ResearchReport, SearchResults};
use crate::search::{Lang, Provider};
use crate::secret_source::Credential;
use crate::slack::{SlackError, SlackUrl, parse_slack_url, truncate_slack_output};
use crate::yaml::write_yaml_str_whole;

use super::params::{FetchParams, QUERY, ResearchParams, SearchParams, URL};
use super::save::{ensure_new_file_can_be_created, save_new_file};
use super::{MAX_FETCH_OUTPUT_BYTES, Scout, ScoutError, format_fetch_output, input};

enum SelectedClient<'a> {
    Parallel(&'a ParallelClient),
    Brave(&'a BraveClient),
}

impl SelectedClient<'_> {
    fn provider(&self) -> Provider {
        match self {
            Self::Parallel(_) => Provider::Parallel,
            Self::Brave(_) => Provider::Brave,
        }
    }

    async fn lookup<'q>(
        &self,
        query: &'q str,
        lang: Lang,
    ) -> Result<SearchResults<'q>, ScoutError> {
        let sources = match self {
            Self::Parallel(client) => client.search(query, lang).await?,
            Self::Brave(client) => client.search(query, lang).await?,
        };
        Ok(SearchResults { query, sources })
    }
}

impl Scout {
    async fn search_client(
        &self,
        provider: Option<Provider>,
    ) -> Result<SelectedClient<'_>, ScoutError> {
        if provider == Some(Provider::Brave) {
            return Ok(SelectedClient::Brave(self.brave().await?));
        }
        let parallel = self
            .parallel
            .get_or_try_init(|| async {
                let key = self.secret_source.fetch(Credential::Parallel).await?;
                let client = ParallelClient::from_secret(
                    self.search_http.clone(),
                    self.config.max_retries,
                    key,
                    self.clock,
                )?;
                #[cfg(test)]
                let client = match &self.parallel_endpoint {
                    Some(endpoint) => client.at_base_url(endpoint),
                    None => client,
                };
                Ok(client)
            })
            .await;
        match parallel {
            Ok(client) => Ok(SelectedClient::Parallel(client)),
            Err(ParallelError::ApiKeyNotSet) if provider.is_none() => self
                .brave()
                .await
                .map(SelectedClient::Brave)
                .map_err(|error| match error {
                    BraveError::ApiKeyNotSet => ScoutError::missing_search_keys(),
                    other => other.into(),
                }),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) async fn search(
        &self,
        params: SearchParams,
        selected: &mut Option<Provider>,
    ) -> Result<CommandOutput, ScoutError> {
        let [query] = input::resolve([(params.query, "query", QUERY)]).await?;

        info!(query = %query, "search");

        let client = self.search_client(params.provider).await?;
        *selected = Some(client.provider());
        let results = client.lookup(&query, params.lang).await?;

        info!(sources = results.sources.len(), "search complete");

        let markdown = results
            .sources
            .iter()
            .map(|s| s.url.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let data = to_data_value(&results, "search results")?;
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn fetch(&self, params: FetchParams) -> Result<CommandOutput, ScoutError> {
        let [url] = input::resolve([(params.url, "url", URL)]).await?;

        if let Some(slack_url) = parse_slack_url(&url) {
            for (set, flag) in [
                (params.js, "--js"),
                (params.raw, "--raw"),
                (params.output.is_some(), "--output"),
            ] {
                if set {
                    return Err(ScoutError::user_error(format!(
                        "{flag} does not apply to a Slack permalink; remove it"
                    )));
                }
            }
            return self.fetch_slack(slack_url).await;
        }

        info!(url = %RedactedLogUrl(&url), js = params.js, raw = params.raw, "fetch");

        if let Some(path) = params.output {
            return self.fetch_image_to(&url, params.js, Path::new(&path)).await;
        }
        let opts = PageOptions {
            js: params.js,
            raw: params.raw,
            agent_search: true,
        };
        let result = self
            .within_fetch_timeout(&url, self.fetcher.page(&url, opts))
            .await?;

        info!(url = %RedactedLogUrl(&url), "fetch complete");
        let markdown = format_fetch_output(&result);
        let data = to_data_value(&result, "fetch result")?;
        let mut degradation = Degradation::default();
        for page_degradation in result.degradations() {
            let note = match page_degradation {
                PageDegradation::RawFallback => {
                    "Readability extraction failed; raw page conversion was used instead."
                }
                PageDegradation::DecodeUncertain => {
                    "Character encoding could not be determined; the body is a best-effort decode and may be garbled. Do not trust it as a faithful primary source."
                }
            };
            degradation.push(String::from(note), page_degradation.reason());
        }
        Ok(CommandOutput::with_degradation(markdown, data, degradation))
    }

    async fn fetch_image_to(
        &self,
        url: &str,
        js: bool,
        path: &Path,
    ) -> Result<CommandOutput, ScoutError> {
        ensure_new_file_can_be_created(path)?;
        let image = self
            .within_fetch_timeout(url, self.fetcher.image(url, js))
            .await?;
        if *self.cancel_handle().borrow() {
            return Err(ScoutError::io_error(
                "interrupted before the image was saved",
            ));
        }
        save_new_file(path, &image.bytes)?;
        info!(url = %RedactedLogUrl(url), bytes = image.bytes.len(), "fetch complete (image saved)");

        let path = path.display().to_string();
        let content_type = image.format.mime();
        let mut markdown = String::from("---\n");
        write_yaml_str_whole(&mut markdown, "path", &path);
        write_yaml_str_whole(&mut markdown, "url", &image.url);
        write_yaml_str_whole(&mut markdown, "content_type", content_type);
        let _ = writeln!(markdown, "bytes: {}", image.bytes.len());
        markdown.push_str("---\n");
        let data = serde_json::json!({
            "path": path,
            "url": image.url,
            "content_type": content_type,
            "bytes": image.bytes.len(),
        });
        Ok(CommandOutput::ok(markdown, data))
    }

    async fn within_fetch_timeout<T>(
        &self,
        url: &str,
        fetch: impl Future<Output = Result<T, FetchError>>,
    ) -> Result<T, FetchError> {
        let fetch_timeout = self.config.fetch_timeout;
        timeout(fetch_timeout, fetch).await.unwrap_or_else(|_| {
            warn!(
                url = %RedactedLogUrl(url),
                timeout_secs = fetch_timeout.as_secs(),
                "fetch timed out"
            );
            Err(FetchError::no_response_within(fetch_timeout))
        })
    }

    async fn fetch_slack(&self, slack_url: SlackUrl) -> Result<CommandOutput, ScoutError> {
        info!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), "fetch (slack)");
        let slack_fetch = async {
            let client = self.slack().await?;
            Ok::<_, ScoutError>(client.fetch_message(&slack_url).await)
        };
        let slack_timeout = self.config.slack_timeout;
        let outcome = timeout(slack_timeout, slack_fetch)
            .await
            .unwrap_or_else(|_| {
                warn!(
                    workspace = %slack_url.workspace(),
                    channel = %slack_url.channel(),
                    timeout_secs = slack_timeout.as_secs(),
                    "slack fetch timed out"
                );
                Ok(Err(SlackError::Timeout(format!(
                    "no response within {}s",
                    slack_timeout.as_secs()
                ))))
            })?
            .inspect_err(|e| {
                warn!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), error = %e, "slack fetch failed");
            })?;
        info!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), "fetch (slack) complete");

        let truncated = truncate_slack_output(&outcome.markdown, MAX_FETCH_OUTPUT_BYTES);
        let output_truncated = truncated.is_some();

        let mut degradation = outcome.degradation;
        let body = truncated.unwrap_or(outcome.markdown);
        let markdown = insert_preamble_notes(body, degradation.notes());

        if output_truncated {
            degradation.push(
                "Output truncated at the size cap; trailing content is omitted.".to_owned(),
                DegradedReason::SlackOutputTruncated,
            );
        }

        let data = serde_json::json!({
            "url": slack_url.raw_url(),
            "markdown": markdown,
        });
        Ok(CommandOutput::with_degradation(markdown, data, degradation))
    }

    pub(super) async fn research(
        &self,
        params: ResearchParams,
        selected: &mut Option<Provider>,
    ) -> Result<CommandOutput, ScoutError> {
        let [query] = input::resolve([(params.query, "query", QUERY)]).await?;

        info!(query = %query, depth = params.depth, "research");

        let client = self.search_client(params.provider).await?;
        *selected = Some(client.provider());
        let report = match client.lookup(&query, params.lang).await {
            Ok(results) => {
                results
                    .fetch_pages(&self.fetcher, params.depth, FETCH_TIMEOUT)
                    .await
            }
            Err(e) if e.retryable() => {
                warn!(provider = %client.provider(), error = %e, "search failed; returning degraded report");
                ResearchReport::search_failed(&query, e.message().to_owned())
            }
            Err(e) => return Err(e),
        };

        info!(
            pages = report.fetched_pages.len(),
            failed = report.failed_urls.len(),
            sources = report.search.sources.len(),
            "research complete"
        );

        let (markdown, degradation) = report.render(client.provider());
        let data = to_data_value(&report, "research report")?;
        Ok(CommandOutput::with_degradation(markdown, data, degradation))
    }
}

pub(super) fn to_data_value<T: serde::Serialize>(
    value: &T,
    what: &str,
) -> Result<serde_json::Value, ScoutError> {
    serde_json::to_value(value)
        .map_err(|e| ScoutError::internal_bug(format!("failed to serialize {what}: {e}")))
}

pub(super) fn insert_preamble_notes(mut markdown: String, notes: &[String]) -> String {
    const FRONTMATTER_END: &str = "---\n\n";
    if notes.is_empty() {
        return markdown;
    }
    let preamble = format!("> Note: {}\n\n", notes.join(" "));
    let insert_at = markdown
        .find(FRONTMATTER_END)
        .map_or(0, |idx| idx + FRONTMATTER_END.len());
    markdown.insert_str(insert_at, &preamble);
    markdown
}
