use std::fmt::Write;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use tokio::time::timeout;
use tracing::warn;

use crate::envelope::{Degradation, DegradedReason};
use crate::fetch::converter::{FetchResult, PAGE_DEGRADATIONS};
use crate::fetch::{FetchError, Fetcher, PageOptions};
use crate::markdown::{escape_md_inline, md_link, truncate_with_note};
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
        let mut report = ResearchReport {
            search: self,
            ..Default::default()
        };
        let mut slots: Vec<_> = report
            .search
            .sources
            .iter()
            .take(usize::from(depth))
            .map(|source| (source.url.as_str(), None))
            .collect();
        stream::iter(&mut slots)
            .for_each_concurrent(MAX_CONCURRENT_PAGE_FETCHES, |(url, slot)| async move {
                *slot = Some(
                    timeout(
                        source_timeout,
                        fetcher.page(
                            url,
                            PageOptions {
                                https_only: true,
                                ..PageOptions::default()
                            },
                        ),
                    )
                    .await
                    .unwrap_or_else(|_| Err(FetchError::no_response_within(source_timeout))),
                );
            })
            .await;

        for (url, slot) in slots {
            match slot.expect("each selected fetch completed") {
                Ok(page) => report.fetched_pages.push(page),
                Err(e) => {
                    warn!(url = %url, error = %e, "page fetch failed");
                    report.failed_urls.push(FailedUrl {
                        url: url.to_owned(),
                        reason: e.to_string(),
                    });
                }
            }
        }
        if report.fetched_pages.is_empty() && !report.failed_urls.is_empty() {
            warn!(failed = report.failed_urls.len(), "all page fetches failed");
        }
        report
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
        let source = format_args!("Search provider: {provider}");
        let groups = PAGE_DEGRADATIONS.each_ref().map(|rule| {
            let mut pages = self
                .fetched_pages
                .iter()
                .filter(move |page| (rule.applies_to)(page));
            Some((rule, pages.next()?, pages))
        });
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
        } else if !self.failed_urls.is_empty() || groups.iter().any(Option::is_some) {
            let _ = writeln!(out, "> {source}\n");
        }
        let _ = writeln!(out, "# Research: {}\n", escape_md_inline(self.search.query));

        if !self.fetched_pages.is_empty() {
            out.push_str("***\n\n## Fetched Pages\n\n");
        }
        for page in &self.fetched_pages {
            let _ = writeln!(out, "### {}\n", escape_md_inline(page.url()));
            page.push_markdown_notes(&mut out);
            let content = page.with_heading_offset(3);
            let body = truncate_with_note(&content, MAX_PAGE_BYTES);
            out.push_str(&finish_report_body(&body, ReportBody::Fetched));
            out.push_str("\n\n");
        }

        if !self.failed_urls.is_empty() {
            let fetched = self.fetched_pages.len();
            let attempted = fetched + self.failed_urls.len();
            let _ = writeln!(
                out,
                "## Failed URLs\n\nFetched {fetched} of {attempted} pages. Retry the URLs below with `scout fetch`.\n"
            );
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
        for (page_degradation, first, pages) in groups.into_iter().flatten() {
            let mut note = format!("{}{}", page_degradation.research_url_prefix, first.url());
            for page in pages {
                let _ = write!(note, ", {}", page.url());
            }
            let _ = write!(note, "{} ({source})", page_degradation.research_url_suffix);
            degradation.push(note, page_degradation.reason);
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
