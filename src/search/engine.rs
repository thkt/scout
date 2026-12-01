use std::fmt::Write;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use tokio::time::timeout;
use tracing::warn;

use crate::envelope::{Degradation, DegradedReason};
use crate::fetch::converter::{FetchResult, PageDegradation};
use crate::fetch::{FetchError, Fetcher, PageOptions};
use crate::markdown::{escape_md_inline, md_link, sanitize_heading, truncate_with_note};
use crate::search::Provider;
use crate::search::SearchResult;
use crate::yaml::{ReportBody, finish_report_body};

pub(crate) const MAX_PAGE_BYTES: usize = 4_500;
pub(crate) const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONCURRENT_PAGE_FETCHES: usize = 5;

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
    search_failure: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct FailedUrl {
    pub(crate) url: String,
    pub(crate) reason: String,
}

impl<'q> SearchResults<'q> {
    pub(crate) async fn fetch_pages(
        self,
        fetcher: &Fetcher,
        depth: u8,
        source_timeout: Duration,
    ) -> ResearchReport<'q> {
        let mut fetch_outcomes: Vec<_> =
            stream::iter(self.sources.iter().take(usize::from(depth)).enumerate())
                .map(|(idx, source)| async move {
                    let url = source.url.as_str();
                    let result =
                        timeout(source_timeout, fetcher.page(url, PageOptions::default())).await;
                    let result = match result {
                        Ok(inner) => inner,
                        Err(_) => Err(FetchError::no_response_within(source_timeout)),
                    };
                    (idx, url, result)
                })
                .buffer_unordered(MAX_CONCURRENT_PAGE_FETCHES)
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
    pub(crate) fn search_failed(query: &'q str, error: String) -> Self {
        Self {
            search: SearchResults {
                query,
                sources: Vec::new(),
            },
            search_failure: Some(error),
            ..Default::default()
        }
    }

    pub(crate) fn render(&self, provider: Provider) -> (String, Degradation) {
        let mut out = String::new();
        let mut degradation = Degradation::default();
        if let Some(error) = &self.search_failure {
            let _ = writeln!(
                out,
                "> Warning: {provider} search failed; this is a degraded report, not a successful search with no results.\n"
            );
            degradation.push(
                format!("{provider} search failed: {error}"),
                match provider {
                    Provider::Brave => DegradedReason::BraveSearchFailed,
                    Provider::Parallel => DegradedReason::ParallelSearchFailed,
                },
            );
        }
        let _ = writeln!(out, "# Research: {}\n", sanitize_heading(self.search.query));

        if !self.fetched_pages.is_empty() {
            out.push_str("***\n\n## Fetched Pages\n\n");
        }
        for page in &self.fetched_pages {
            let _ = writeln!(out, "### {}\n", sanitize_heading(page.url()));
            page.push_markdown_notes(&mut out);
            let content = page.with_heading_offset(3);
            let body = truncate_with_note(&content, MAX_PAGE_BYTES);
            out.push_str(&finish_report_body(&body, ReportBody::Fetched));
            out.push_str("\n\n");
        }

        let source = format_args!("Search provider: {provider}");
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
                    format!("Failed to fetch {}: {} ({source})", f.url, f.reason),
                    DegradedReason::UrlFetchFailed,
                );
            }
            out.push('\n');
        }
        for page_degradation in PageDegradation::ORDER {
            let urls: Vec<&str> = self
                .fetched_pages
                .iter()
                .filter(|page| page.degradations().any(|d| d == page_degradation))
                .map(FetchResult::url)
                .collect();
            if urls.is_empty() {
                continue;
            }
            let urls = urls.join(", ");
            let note = match page_degradation {
                PageDegradation::RawFallback => {
                    format!("Readability extraction failed for: {urls} ({source})")
                }
                PageDegradation::DecodeUncertain => format!(
                    "Character encoding could not be determined for: {urls}. The body is a best-effort decode and may be garbled. ({source})"
                ),
            };
            degradation.push(note, page_degradation.reason());
        }

        if self.search_failure.is_none() && !degradation.is_empty() {
            out.insert_str(0, &format!("> {source}\n\n"));
        }

        out.push_str("## Sources\n\n");
        if self.search.sources.is_empty() {
            out.push_str("(no results)\n");
        }
        for source in &self.search.sources {
            let label = if source.title.trim().is_empty() {
                &source.url
            } else {
                &source.title
            };
            let _ = writeln!(out, "- {}", md_link(label, &source.url));
        }
        (out, degradation)
    }
}

#[cfg(test)]
mod tests;
