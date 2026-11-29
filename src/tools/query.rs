//! `Scout` query commands: web search, page fetch (including Slack), research.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use tokio::time::timeout;
use tracing::{info, warn};

use crate::envelope::{CommandOutput, Degradation, DegradedReason};
use crate::fetch::converter::FetchResult;
use crate::fetch::{FetchError, FetchOptions, RedactedLogUrl, fetch_image, fetch_page};
use crate::search::engine;
use crate::slack::{SlackError, SlackUrl, parse_slack_url, truncate_slack_output};
use crate::yaml::write_yaml_str_whole;

use super::params::{FetchParams, ResearchParams, SearchParams};
use super::save::{ensure_new_file_can_be_created, save_new_file};
use super::{MAX_FETCH_OUTPUT_BYTES, Scout, ScoutError, format_fetch_output, resolve_stdin_arg};

impl Scout {
    pub(super) async fn search(&self, params: SearchParams) -> Result<CommandOutput, ScoutError> {
        let query = resolve_stdin_arg(params.query, "query", "<QUERY>").await?;

        info!(query = %query, "search");

        let brave = self.brave().await?;
        let search_lang = params.lang.to_brave_param();
        let sources = brave.search(&query, search_lang).await?;

        info!(sources = sources.len(), "search complete");

        let markdown = sources
            .iter()
            .map(|s| s.url.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let data = serde_json::json!({
            "query": query,
            "sources": sources,
        });
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn fetch(&self, params: FetchParams) -> Result<CommandOutput, ScoutError> {
        let url = resolve_stdin_arg(params.url, "url", "<URL>").await?;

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

        let mut degradation = Degradation::default();
        let mut preamble_notes: Vec<&str> = Vec::new();
        if outcome.thread_truncated {
            let note = "Thread truncated: reply page cap reached, some replies are omitted.";
            preamble_notes.push(note);
            degradation.push(note.to_owned(), DegradedReason::SlackThreadTruncated);
        }
        if outcome.users_capped {
            let note = "User lookups were capped, so some authors and mentions show raw IDs.";
            preamble_notes.push(note);
            degradation.push(note.to_owned(), DegradedReason::SlackUsersCapped);
        }
        if outcome.lookups_failed {
            let note =
                "Some user or channel lookups failed, so those authors and mentions show raw IDs.";
            preamble_notes.push(note);
            degradation.push(note.to_owned(), DegradedReason::SlackLookupFailed);
        }
        if output_truncated {
            degradation.push(
                "Output truncated at the size cap; trailing content is omitted.".to_owned(),
                DegradedReason::SlackOutputTruncated,
            );
        }

        let body = match truncated {
            Cow::Owned(s) => s,
            Cow::Borrowed(_) => outcome.markdown,
        };
        let markdown = insert_preamble_notes(body, &preamble_notes);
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
        let query = resolve_stdin_arg(params.query, "query", "<QUERY>").await?;

        info!(query = %query, depth = params.depth, "research");

        let brave = self.brave().await?;
        let req = engine::ResearchRequest {
            query: &query,
            depth: params.depth,
            lang: params.lang,
            egress: self.egress.clone(),
        };

        let mut degradation = Degradation::default();

        let research_timeout = self.config.research_timeout;
        let report = match timeout(
            research_timeout,
            engine::research(
                brave,
                &self.fetch_http,
                &req,
                self.dns.clone(),
                &self.cancel,
            ),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) if e.is_degradable() => {
                warn!(error = %e, "Brave search failed; returning degraded report");
                degradation.push(
                    format!("Brave search failed: {e}"),
                    DegradedReason::BraveSearchFailed,
                );
                engine::ResearchReport::default()
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {
                warn!(
                    query = %query,
                    depth = params.depth,
                    timeout_secs = research_timeout.as_secs(),
                    "research timed out"
                );
                return Err(ScoutError::timeout(format!(
                    "research timed out after {}s",
                    research_timeout.as_secs()
                )));
            }
        };

        info!(
            pages = report.fetched_pages.len(),
            failed = report.failed_urls.len(),
            sources = report.sources.len(),
            "research complete"
        );

        let markdown = engine::format_report(&report, &query);
        // Only a Brave search failure has populated degradation at this point.
        // Use fixed text so backend error details cannot inject Markdown here.
        let markdown = if degradation.is_empty() {
            markdown
        } else {
            format!(
                "> Warning: Brave search failed; this is a degraded report, not a successful search with no results.\n\n{markdown}"
            )
        };
        #[derive(serde::Serialize)]
        struct ResearchData<'a> {
            query: &'a str,
            #[serde(flatten)]
            report: &'a engine::ResearchReport,
        }
        let data = to_data_value(
            &ResearchData {
                query: &query,
                report: &report,
            },
            "research report",
        )?;
        collect_research_degradations(&report, &mut degradation);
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
pub(super) fn insert_preamble_notes(markdown: String, notes: &[&str]) -> String {
    const FRONTMATTER_END: &str = "---\n\n";
    if notes.is_empty() {
        return markdown;
    }
    let preamble = format!("> Note: {}\n\n", notes.join(" "));
    match markdown.find(FRONTMATTER_END) {
        Some(idx) => {
            let insert_at = idx + FRONTMATTER_END.len();
            let mut out = String::with_capacity(markdown.len() + preamble.len());
            out.push_str(&markdown[..insert_at]);
            out.push_str(&preamble);
            out.push_str(&markdown[insert_at..]);
            out
        }
        None => format!("{preamble}{markdown}"),
    }
}

pub(super) fn collect_research_degradations(
    report: &engine::ResearchReport,
    degradation: &mut Degradation,
) {
    for f in &report.failed_urls {
        degradation.push(
            format!("Failed to fetch {}: {}", f.url, f.reason),
            DegradedReason::UrlFetchFailed,
        );
    }
    let raw_fallback_pages: Vec<&str> = report
        .fetched_pages
        .iter()
        .filter(|p| p.used_raw_fallback())
        .map(FetchResult::url)
        .collect();
    if !raw_fallback_pages.is_empty() {
        degradation.push(
            format!(
                "Readability extraction failed for: {}",
                raw_fallback_pages.join(", ")
            ),
            DegradedReason::ReadabilityFallback,
        );
    }
    let decode_uncertain_pages: Vec<&str> = report
        .fetched_pages
        .iter()
        .filter(|p| p.decode_uncertain())
        .map(FetchResult::url)
        .collect();
    if !decode_uncertain_pages.is_empty() {
        degradation.push(
            format!(
                "Character encoding could not be determined for: {}. The body is a best-effort decode and may be garbled.",
                decode_uncertain_pages.join(", ")
            ),
            DegradedReason::DecodeUncertain,
        );
    }
}
