use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use reqwest::Client;
use tokio::sync::watch;
use tokio::time::timeout;
use tracing::warn;

use crate::brave::client::{BraveClient, BraveError};
use crate::brave::types::SearchResult;
use crate::envelope::{Degradation, DegradedReason};
use crate::fetch;
use crate::fetch::converter::FetchResult;
use crate::fetch::{DnsResolver, EgressMode};
use crate::markdown::{escape_md_inline, md_link, sanitize_heading, truncate_with_note};
use crate::search::Lang;
use crate::yaml::{ReportBody, finish_report_body};

/// `pub(crate)` because `yaml::MAX_FIELD_BYTES` derives the per-field
/// frontmatter cap from this same page budget.
pub(crate) const MAX_PAGE_BYTES: usize = 4_500;
/// Per-source timeout; exposed for the config invariant test.
pub(crate) const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct SearchResults<'q> {
    pub(crate) query: &'q str,
    pub(crate) sources: Vec<SearchResult>,
}

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct ResearchReport<'q> {
    #[serde(flatten)]
    pub(crate) search: SearchResults<'q>,
    pub(crate) fetched_pages: Vec<FetchResult>,
    pub(crate) failed_urls: Vec<FailedUrl>,
    #[serde(skip)]
    search_failure: Option<BraveError>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct FailedUrl {
    pub(crate) url: String,
    pub(crate) reason: String,
}

impl<'q> SearchResults<'q> {
    pub(crate) async fn lookup(
        brave: &BraveClient,
        query: &'q str,
        lang: Lang,
    ) -> Result<Self, BraveError> {
        let sources = brave.search(query, lang).await?;
        Ok(Self { query, sources })
    }

    pub(crate) async fn fetch_pages(
        self,
        http: &Client,
        depth: u8,
        egress: &EgressMode,
        resolver: Arc<dyn DnsResolver>,
        cancel: &watch::Sender<bool>,
        source_timeout: Duration,
    ) -> ResearchReport<'q> {
        let mut fetch_outcomes: Vec<_> =
            stream::iter(self.sources.iter().take(usize::from(depth)).enumerate())
                .map(|(idx, source)| {
                    let resolver = Arc::clone(&resolver);
                    let opts = fetch::FetchOptions {
                        egress: egress.clone(),
                        ..Default::default()
                    };
                    async move {
                        let url = source.url.as_str();
                        let result = timeout(
                            source_timeout,
                            fetch::fetch_page(http, url, opts, resolver, cancel),
                        )
                        .await;
                        let result = match result {
                            Ok(inner) => inner,
                            Err(_) => Err(fetch::FetchError::Timeout(format!(
                                "no response within {}s",
                                source_timeout.as_secs()
                            ))),
                        };
                        (idx, url, result)
                    }
                })
                // Bound concurrency because several results may share an origin.
                .buffer_unordered(5)
                .collect()
                .await;

        fetch_outcomes.sort_unstable_by_key(|(rank, _, _)| *rank);
        let mut pages = Vec::new();
        let mut failures = Vec::new();

        for (_, url, outcome) in fetch_outcomes {
            match outcome {
                Ok(page) => pages.push(page),
                Err(e) => {
                    warn!(url = %url, error = %e, "page fetch failed");
                    failures.push(FailedUrl {
                        url: url.to_owned(),
                        reason: e.to_string(),
                    });
                }
            }
        }

        if !failures.is_empty() && pages.is_empty() {
            warn!(failed = failures.len(), "all page fetches failed");
        }
        ResearchReport {
            search: self,
            fetched_pages: pages,
            failed_urls: failures,
            search_failure: None,
        }
    }
}

impl<'q> ResearchReport<'q> {
    pub(crate) fn search_failed(query: &'q str, error: BraveError) -> Self {
        Self {
            search: SearchResults {
                query,
                sources: Vec::new(),
            },
            search_failure: Some(error),
            ..Default::default()
        }
    }

    pub(crate) fn render(&self) -> (String, Degradation) {
        let mut out = String::new();
        let mut degradation = Degradation::default();
        if let Some(error) = &self.search_failure {
            out.push_str("> Warning: Brave search failed; this is a degraded report, not a successful search with no results.\n\n");
            degradation.push(
                format!("Brave search failed: {error}"),
                DegradedReason::BraveSearchFailed,
            );
        }
        let _ = writeln!(out, "# Research: {}\n", sanitize_heading(self.search.query));

        let mut raw_fallback = Vec::new();
        let mut decode_uncertain = Vec::new();
        if !self.fetched_pages.is_empty() {
            out.push_str("***\n\n## Fetched Pages\n\n");
        }
        for page in &self.fetched_pages {
            if page.used_raw_fallback() {
                raw_fallback.push(page.url());
            }
            if page.decode_uncertain() {
                decode_uncertain.push(page.url());
            }
            let _ = writeln!(out, "### {}\n", sanitize_heading(page.url()));
            page.push_markdown_notes(&mut out);
            let content = page.with_heading_offset(3);
            let body = truncate_with_note(&content, MAX_PAGE_BYTES);
            out.push_str(&finish_report_body(&body, ReportBody::Fetched));
            out.push_str("\n\n");
        }

        if !self.failed_urls.is_empty() {
            out.push_str("## Failed URLs\n\n");
            for f in &self.failed_urls {
                let _ = writeln!(
                    out,
                    "- {} ({})",
                    escape_md_inline(&f.url),
                    escape_md_inline(&f.reason)
                );
                degradation.push(
                    format!("Failed to fetch {}: {}", f.url, f.reason),
                    DegradedReason::UrlFetchFailed,
                );
            }
            out.push('\n');
        }
        if !raw_fallback.is_empty() {
            degradation.push(
                format!(
                    "Readability extraction failed for: {}",
                    raw_fallback.join(", ")
                ),
                DegradedReason::ReadabilityFallback,
            );
        }
        if !decode_uncertain.is_empty() {
            degradation.push(
                format!(
                    "Character encoding could not be determined for: {}. The body is a best-effort decode and may be garbled.",
                    decode_uncertain.join(", ")
                ),
                DegradedReason::DecodeUncertain,
            );
        }

        out.push_str("## Sources\n\n");
        if self.search.sources.is_empty() {
            out.push_str("(no results)\n");
        }
        for source in &self.search.sources {
            let _ = writeln!(out, "- {}", md_link(&source.title, &source.url));
        }
        (out, degradation)
    }
}

#[cfg(test)]
mod tests;
