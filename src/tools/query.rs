use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use futures_util::{FutureExt, TryFutureExt};
use tokio::time::{Instant, timeout, timeout_at};
use tracing::{info, warn};

use crate::brave::client::BraveError;
use crate::envelope::{CommandOutput, DegradedReason};
use crate::fetch::{FetchError, PageOptions, RedactedLogUrl};
use crate::parallel::{ParallelError, SearchRefill};
use crate::search::engine::{FETCH_TIMEOUT, ResearchReport, SearchResults};
use crate::search::{Provider, normalize_sources};
use crate::slack::{SlackError, SlackUrl, parse_slack_url, truncate_slack_output};
use crate::yaml::write_yaml_str_whole;

use super::params::{FetchParams, QUERY, SearchParams, URL};
use super::save::{ensure_new_file_can_be_created, save_new_file};
use super::{MAX_FETCH_OUTPUT_BYTES, Scout, ScoutError, fetch_output, input};

impl Scout {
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
        let parallel = match params.provider {
            Some(Provider::Brave) => None,
            requested => match self.parallel().await {
                Ok(client) => Some(client),
                Err(ParallelError::ApiKeyNotSet) if requested.is_none() => None,
                Err(error) => return Err(error.into()),
            },
        };
        let (provider, lookup) = if let Some(client) = parallel {
            let request = client.search(&query, params.lang, None);
            (
                Provider::Parallel,
                request.err_into::<ScoutError>().left_future(),
            )
        } else {
            let brave = match self.brave().await {
                Err(BraveError::ApiKeyNotSet) if params.provider.is_none() => {
                    return Err(ScoutError::missing_search_keys());
                }
                result => result?,
            };
            let request = brave
                .search(&query, params.lang)
                .map_ok(|sources| (sources, None));
            (Provider::Brave, request.err_into().right_future())
        };
        *selected = Some(provider);
        let mut identities = HashMap::new();
        let collect = async |sources: Vec<_>, cache: Option<&mut HashMap<_, _>>| {
            SearchResults {
                query: &query,
                sources: normalize_sources(sources),
            }
            .fetch_pages(
                &self.fetcher,
                depth.unwrap_or(0),
                FETCH_TIMEOUT,
                deadline,
                cache,
            )
            .await
        };
        let cache = (parallel.is_some() && depth.is_none()).then_some(&mut identities);
        let (report, session_id) = match lookup.await {
            Ok((sources, session_id)) => (collect(sources, cache).await, session_id),
            Err(e) if depth.is_some() && e.error_kind().is_retryable() => {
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
        if let Some(parallel) = parallel {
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
                if let Ok(Ok((extra, _))) = timeout_at(deadline, refill).await {
                    let mut extra = normalize_sources(extra);
                    extra.retain(|source| !identities.contains_key(&source.url));
                    if !extra.is_empty() {
                        results.sources.extend(extra);
                        results = collect(results.sources, Some(&mut identities)).await.search;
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
        fetch_output(&result)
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

        let bytes = image.bytes.len();
        let mut markdown = String::from("---\n");
        let mut data = serde_json::Map::new();
        for (key, value) in [
            ("path", path.display().to_string()),
            ("url", image.url),
            ("content_type", image.format.mime().to_owned()),
        ] {
            write_yaml_str_whole(&mut markdown, key, &value);
            data.insert(key.into(), value.into());
        }
        let _ = writeln!(markdown, "bytes: {bytes}\n---");
        data.insert("bytes".into(), bytes.into());
        Ok(CommandOutput::ok(markdown, data.into()))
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
        let workspace = slack_url.workspace();
        let channel = slack_url.channel();
        info!(%workspace, %channel, "fetch (slack)");
        let fetch_failed = |error: SlackError| {
            warn!(%workspace, %channel, %error, "slack fetch failed");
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
                %workspace,
                %channel,
                timeout_secs = seconds,
                "slack fetch timed out"
            );
            fetch_failed(SlackError::Timeout(format!(
                "no response within {seconds}s"
            )))
        })??;
        info!(%workspace, %channel, "fetch (slack) complete");

        let truncated = truncate_slack_output(&outcome.markdown, MAX_FETCH_OUTPUT_BYTES);
        let output_truncated = truncated.is_some();

        let mut degradation = outcome.degradation;
        let body = truncated.unwrap_or(outcome.markdown);
        let markdown = insert_preamble_notes(body, degradation.notes());

        if output_truncated {
            degradation.push(
                "Output truncated at the size cap; trailing content is omitted.",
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

pub(super) fn insert_preamble_notes(mut markdown: String, notes: &[Cow<'static, str>]) -> String {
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
