//! `Scout` query commands: web search, page fetch (including Slack), research.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use tokio::time::timeout;
use tracing::{info, warn};

use crate::brave::client::BraveError;
use crate::envelope::{CommandOutput, Degradation, DegradedReason};
use crate::fetch::{FetchError, FetchOptions, RedactedLogUrl, fetch_image, fetch_page};
use crate::search::engine::{FETCH_TIMEOUT, ResearchReport, SearchResults};
use crate::slack::{SlackError, SlackUrl, parse_slack_url, truncate_slack_output};
use crate::yaml::write_yaml_str_whole;

use super::params::{FetchParams, ResearchParams, SearchParams};
use super::save::{ensure_new_file_can_be_created, save_new_file};
use super::{MAX_FETCH_OUTPUT_BYTES, Scout, ScoutError, format_fetch_output, input};

impl Scout {
    pub(super) async fn search(&self, params: SearchParams) -> Result<CommandOutput, ScoutError> {
        let [query] = input::resolve([(params.query, "query", "<QUERY>")]).await?;

        info!(query = %query, "search");

        let brave = self.brave().await?;
        let results = SearchResults::lookup(brave, &query, params.lang).await?;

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
        let [url] = input::resolve([(params.url, "url", "<URL>")]).await?;

        if let Some(slack_url) = parse_slack_url(&url) {
            // A Slack permalink is read through the Slack API, so there is no
            // page for these flags to render.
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

        let opts = FetchOptions {
            js: params.js,
            raw: params.raw,
            egress: self.egress.clone(),
            agent_search: true,
        };
        if let Some(path) = params.output {
            return self.fetch_image_to(&url, &opts, Path::new(&path)).await;
        }
        let result = self
            .within_fetch_timeout(
                &url,
                fetch_page(&self.fetch_http, &url, opts, self.dns.clone(), &self.cancel),
            )
            .await?;

        info!(url = %RedactedLogUrl(&url), "fetch complete");
        let markdown = format_fetch_output(&result);
        let data = to_data_value(&result, "fetch result")?;
        let mut degradation = Degradation::default();
        if result.used_raw_fallback() {
            degradation.push(
                String::from(
                    "Readability extraction failed; raw page conversion was used instead.",
                ),
                DegradedReason::ReadabilityFallback,
            );
        }
        if result.decode_uncertain() {
            degradation.push(
                String::from(
                    "Character encoding could not be determined; the body is a best-effort decode and may be garbled. Do not trust it as a faithful primary source.",
                ),
                DegradedReason::DecodeUncertain,
            );
        }
        Ok(CommandOutput::with_degradation(markdown, data, degradation))
    }

    /// Save an image response to `path` and report where it went. The body
    /// never reaches stdout: a caller reads the pixels from the file.
    async fn fetch_image_to(
        &self,
        url: &str,
        opts: &FetchOptions,
        path: &Path,
    ) -> Result<CommandOutput, ScoutError> {
        // Subscribed across the download: the interrupt handler signals with
        // `send`, which stores the flag only while a receiver exists.
        let interrupted = self.cancel.subscribe();
        ensure_new_file_can_be_created(path)?;
        let image = self
            .within_fetch_timeout(
                url,
                fetch_image(&self.fetch_http, url, opts, self.dns.clone()),
            )
            .await?;
        // An interrupt lets this command run on through the shutdown drain.
        // Its result is discarded, so a file written now would be reported
        // nowhere and would block the retry on the same path.
        if *interrupted.borrow() {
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

    /// Bound one fetch by `SCOUT_FETCH_TIMEOUT_SECS`, mapping expiry to
    /// `FetchError::Timeout`.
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
            Err(FetchError::Timeout(format!(
                "no response within {}s",
                fetch_timeout.as_secs()
            )))
        })
    }

    async fn fetch_slack(&self, slack_url: SlackUrl) -> Result<CommandOutput, ScoutError> {
        info!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), "fetch (slack)");
        let client = self.slack().await?;
        let slack_timeout = self.config.slack_timeout;
        let outcome = timeout(slack_timeout, client.fetch_message(&slack_url))
            .await
            .unwrap_or_else(|_| {
                warn!(
                    workspace = %slack_url.workspace(),
                    channel = %slack_url.channel(),
                    timeout_secs = slack_timeout.as_secs(),
                    "slack fetch timed out"
                );
                Err(SlackError::Timeout(format!(
                    "no response within {}s",
                    slack_timeout.as_secs()
                )))
            })
            .inspect_err(|e| {
                warn!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), error = %e, "slack fetch failed");
            })?;
        info!(workspace = %slack_url.workspace(), channel = %slack_url.channel(), "fetch (slack) complete");

        // Add the preamble after truncation so it survives the body cap.
        let truncated = truncate_slack_output(&outcome.markdown, MAX_FETCH_OUTPUT_BYTES);
        let output_truncated = matches!(truncated, Cow::Owned(_));

        let mut degradation = outcome.degradation;
        let body = match truncated {
            Cow::Owned(s) => s,
            Cow::Borrowed(_) => outcome.markdown,
        };
        let markdown = insert_preamble_notes(body, degradation.notes());

        // Truncation already has a marker at the end of the Markdown body.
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
    ) -> Result<CommandOutput, ScoutError> {
        let [query] = input::resolve([(params.query, "query", "<QUERY>")]).await?;

        info!(query = %query, depth = params.depth, "research");

        let brave = self.brave().await?;
        let research = async {
            let results = SearchResults::lookup(brave, &query, params.lang).await?;
            let report = results
                .fetch_pages(
                    &self.fetch_http,
                    params.depth,
                    &self.egress,
                    self.dns.clone(),
                    &self.cancel,
                    FETCH_TIMEOUT,
                )
                .await;
            Ok(report)
        };
        let research_timeout = self.config.research_timeout;
        let result: Result<_, BraveError> =
            timeout(research_timeout, research).await.map_err(|_| {
                warn!(
                    query = %query,
                    depth = params.depth,
                    timeout_secs = research_timeout.as_secs(),
                    "research timed out"
                );
                ScoutError::timeout(format!(
                    "research timed out after {}s",
                    research_timeout.as_secs()
                ))
            })?;
        let report = match result {
            Ok(report) => report,
            Err(e) if e.is_degradable() => {
                warn!(error = %e, "Brave search failed; returning degraded report");
                ResearchReport::search_failed(&query, e)
            }
            Err(e) => return Err(e.into()),
        };

        info!(
            pages = report.fetched_pages.len(),
            failed = report.failed_urls.len(),
            sources = report.search.sources.len(),
            "research complete"
        );

        let (markdown, degradation) = report.render();
        let data = to_data_value(&report, "research report")?;
        Ok(CommandOutput::with_degradation(markdown, data, degradation))
    }
}

/// Map serialization failure to Internal (exit 70) rather than panicking
/// outside the error-envelope path. `what` identifies the failed value.
pub(super) fn to_data_value<T: serde::Serialize>(
    value: &T,
    what: &str,
) -> Result<serde_json::Value, ScoutError> {
    serde_json::to_value(value)
        .map_err(|e| ScoutError::internal_bug(format!("failed to serialize {what}: {e}")))
}

/// Place Slack cap notes after frontmatter. Its first `---\n\n` terminates
/// frontmatter; later occurrences are reply separators. Call after truncation
/// so notes survive the cap.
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
