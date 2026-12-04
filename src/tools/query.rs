use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use tokio::time::{Instant, timeout, timeout_at};
use tracing::{info, warn};

use crate::brave::client::{BraveClient, BraveError};
use crate::envelope::{CommandOutput, Degradation, DegradedReason};
use crate::fetch::{FetchError, PageOptions, RedactedLogUrl};
use crate::parallel::{ParallelClient, ParallelError, SearchRefill};
use crate::search::engine::{FETCH_TIMEOUT, ResearchReport, SearchResults};
use crate::search::{Provider, normalize_sources};
use crate::secret_source::Credential;
use crate::slack::{SlackError, SlackUrl, parse_slack_url, truncate_slack_output};
use crate::yaml::write_yaml_str_whole;

use super::params::{FetchParams, QUERY, SearchParams, URL};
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
                let key = self
                    .secrets
                    .fetch(Credential::Parallel)
                    .await?
                    .ok_or(ParallelError::ApiKeyNotSet)?;
                let client = ParallelClient::new(self.search_http.clone(), key, self.config.retry);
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
        depth: Option<u8>,
        selected: &mut Option<Provider>,
        deadline: Instant,
    ) -> Result<CommandOutput, ScoutError> {
        let [query] = input::resolve([(params.query, "query", QUERY)]).await?;

        if let Some(depth) = depth {
            info!(query = %query, depth, "research");
        } else {
            info!(query = %query, "search");
        }
        let client = self.search_client(params.provider).await?;
        let provider = client.provider();
        *selected = Some(provider);
        let parallel_search = matches!(client, SelectedClient::Parallel(_)) && depth.is_none();
        let mut identities = HashMap::new();
        let lookup: Result<_, ScoutError> = match &client {
            SelectedClient::Parallel(parallel) => parallel
                .search(&query, params.lang, None)
                .await
                .map_err(Into::into),
            SelectedClient::Brave(brave) => brave
                .search(&query, params.lang)
                .await
                .map(|sources| (sources, None))
                .map_err(Into::into),
        };
        let (report, session_id) = match lookup {
            Ok((mut sources, session_id)) => {
                normalize_sources(&mut sources);
                let report = SearchResults {
                    query: &query,
                    sources,
                }
                .fetch_pages(
                    &self.fetcher,
                    depth.unwrap_or(0),
                    FETCH_TIMEOUT,
                    deadline,
                    parallel_search.then_some(&mut identities),
                )
                .await;
                (report, session_id)
            }
            Err(e) if depth.is_some() && e.retryable() => {
                warn!(%provider, error = %e, "search failed; returning degraded report");
                (
                    ResearchReport::search_failed(&query, e.message().to_owned()),
                    None,
                )
            }
            Err(e) => return Err(e),
        };
        if depth.is_some() {
            info!(
                pages = report.fetched_pages.len(),
                failed = report.failed_urls.len(),
                sources = report.search.sources.len(),
                "research complete"
            );

            let (markdown, degradation) = report.render(provider);
            let data = to_data_value(&report, "research report")?;
            return Ok(CommandOutput::with_degradation(markdown, data, degradation));
        }
        let mut results = report.search;
        if let SelectedClient::Parallel(parallel) = client {
            const TARGET: usize = 10;
            if results.sources.len() < TARGET && Instant::now() < deadline {
                let refill = parallel.search(
                    &query,
                    params.lang,
                    Some(SearchRefill {
                        previous: &results.sources,
                        session_id: session_id.as_deref(),
                    }),
                );
                if let Ok(Ok((mut extra, _))) = timeout_at(deadline, refill).await {
                    normalize_sources(&mut extra);
                    // Previously checked aliases (including discarded ones) already
                    // have a representative in the first batch.
                    extra.retain(|source| !identities.contains_key(&source.url));
                    if !extra.is_empty() {
                        results.sources.extend(extra);
                        normalize_sources(&mut results.sources);
                        results = results
                            .fetch_pages(
                                &self.fetcher,
                                0,
                                FETCH_TIMEOUT,
                                deadline,
                                Some(&mut identities),
                            )
                            .await
                            .search;
                    }
                }
            }
            results.sources.truncate(TARGET);
        }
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
            https_only: false,
        };
        let result = self
            .within_fetch_timeout(&url, self.fetcher.page(&url, opts))
            .await?;

        info!(url = %RedactedLogUrl(&url), "fetch complete");
        let markdown = format_fetch_output(&result);
        let data = to_data_value(&result, "fetch result")?;
        let mut degradation = Degradation::default();
        for page_degradation in result.degradations() {
            degradation.push(page_degradation.fetch_note.into(), page_degradation.reason);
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
        let data = serde_json::Value::from_iter([
            ("path", serde_json::Value::String(path)),
            ("url", image.url.into()),
            ("content_type", content_type.into()),
            ("bytes", image.bytes.len().into()),
        ]);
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

    async fn fetch_slack(&self, slack_url: SlackUrl<'_>) -> Result<CommandOutput, ScoutError> {
        info!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), "fetch (slack)");
        let fetch_failed = |error: SlackError| {
            warn!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), %error, "slack fetch failed");
            ScoutError::from(error)
        };
        let fetch = async {
            let client = self.slack().await?;
            client.fetch_message(&slack_url).await.map_err(fetch_failed)
        };
        let budget = self.config.slack_timeout;
        let outcome = timeout(budget, fetch).await.map_err(|_| {
            let seconds = budget.as_secs();
            warn!(
                workspace = %slack_url.workspace(),
                channel = %slack_url.channel(),
                timeout_secs = seconds,
                "slack fetch timed out"
            );
            fetch_failed(SlackError::Timeout(format!(
                "no response within {seconds}s"
            )))
        })??;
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
            "url": slack_url.raw_url,
            "markdown": markdown,
        });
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
