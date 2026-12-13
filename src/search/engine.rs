mod candidates;
mod excerpt;
mod overlap;
use candidates::{comparison_groups, is_duplicate};
use std::fmt::Write;
use std::iter::once;
use std::mem;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use tokio::time::{Instant, timeout, timeout_at};
use tracing::{debug, warn};
use url::Url;

use crate::classify::Classify;
use crate::envelope::{Degradation, DegradedReason, ErrorCode, Format};
use crate::fetch::converter::{FetchResult, PAGE_DEGRADATIONS};
use crate::fetch::{FetchError, Fetcher, PageOptions, PageRequest};
use crate::markdown::{escape_md_inline, md_link};
use crate::search::Provider;
use crate::search::SearchResult;
use crate::yaml::{ReportBody, finish_report_body};

pub(crate) const MAX_PAGE_BYTES: usize = 4_500;
pub(crate) const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const COMPARISON_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CONCURRENT_PAGE_FETCHES: usize = 5;

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct SearchResults<'q> {
    pub(crate) query: &'q str,
    pub(crate) queries: &'q [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) objective: Option<&'q str>,
    pub(crate) sources: Vec<SearchResult>,
}

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct ResearchReport<'q> {
    pub(crate) fetched_pages: Vec<FetchResult>,
    pub(crate) failed_urls: Vec<FailedUrl>,
    #[serde(flatten)]
    pub(crate) search: SearchResults<'q>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_overlaps: Option<Vec<overlap::Overlap>>,
    #[serde(skip)]
    search_failure: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct FailedUrl {
    pub(crate) url: String,
    pub(crate) reason: String,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    failure: Option<Failure>,
}

#[derive(Debug, serde::Serialize)]
struct Failure {
    code: ErrorCode,
    retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_secs: Option<u64>,
}

impl Failure {
    fn new(error: &FetchError) -> Self {
        let code = error.classify().kind;
        Self {
            code,
            retryable: code.is_retryable(),
            http_status: error.http_status(),
            retry_after_secs: error.retry_after_secs(),
        }
    }
}

fn readable_page_key(page: &FetchResult) -> Option<(&str, &str)> {
    if page.needs_open_access_copy() || page.has_no_body() {
        return None;
    }
    let url = page.url();
    let path = url.split_once('?').map_or(url, |(path, _)| path);
    Some((path, page.external_body()))
}

impl<'q> SearchResults<'q> {
    pub(crate) async fn fetch_pages(
        self,
        fetcher: &Fetcher,
        depth: u8,
        evidence: bool,
        source_timeout: Duration,
        command_deadline: Instant,
    ) -> ResearchReport<'q> {
        let mut report = ResearchReport {
            search: self,
            ..Default::default()
        };
        let (memberships, mut groups) = comparison_groups(&report.search.sources);
        let mut sources = mem::take(&mut report.search.sources)
            .into_iter()
            .zip(memberships);
        let opts = PageOptions {
            https_only: true,
            evidence,
            ..PageOptions::default()
        };
        let mut remaining = usize::from(depth);
        while sources.len() > 0 {
            let fetch_body = remaining > 0;
            let count = if fetch_body { remaining } else { sources.len() };
            let deadline = command_deadline.min(Instant::now() + COMPARISON_TIMEOUT);
            let mut slots: Vec<_> = sources
                .by_ref()
                .take(count)
                .map(|(source, memberships)| (source, memberships, None, None))
                .collect();
            stream::iter(&mut slots)
                .for_each_concurrent(
                    MAX_CONCURRENT_PAGE_FETCHES,
                    |(source, memberships, identity, page)| async move {
                        if fetch_body {
                            let request = if memberships.is_empty() {
                                PageRequest::Direct(&source.url)
                            } else {
                                PageRequest::Compare(&source.url)
                            };
                            let opts = PageOptions {
                                deadline: Some(Instant::now() + source_timeout),
                                ..opts
                            };
                            let result = timeout(source_timeout, fetcher.page(request, opts))
                                .await
                                .unwrap_or_else(|_| {
                                    Err(FetchError::no_response_within(source_timeout))
                                });
                            *page = Some(result.map(|(body, evidence)| {
                                *identity = evidence;
                                body
                            }));
                        } else if !memberships.is_empty() {
                            let url = &source.url;
                            if Instant::now() >= deadline {
                                debug!(%url, "duplicate check skipped: comparison deadline passed");
                                return;
                            }
                            match timeout_at(deadline, fetcher.page_identity(url)).await {
                                Ok(Ok(evidence)) => *identity = Some(evidence),
                                Ok(Err(error)) => {
                                    debug!(%url, %error, "duplicate check failed");
                                }
                                Err(_) => debug!(%url, "duplicate check timed out"),
                            }
                        }
                    },
                )
                .await;
            for (source, memberships, identity, page) in slots {
                if let Some(Ok(candidate)) = &page
                    && let Some(key) = readable_page_key(candidate)
                    && report
                        .fetched_pages
                        .iter()
                        .any(|prior| readable_page_key(prior) == Some(key))
                {
                    continue;
                }
                let duplicate = identity.as_ref().is_some_and(|evidence| {
                    let original = Url::parse(&source.url).expect("validated search URL");
                    is_duplicate(&mut groups, &memberships, &original, evidence)
                });
                if duplicate {
                    continue;
                }
                if let Some(page) = page {
                    remaining -= 1;
                    match page {
                        Ok(page) => report.fetched_pages.push(page),
                        Err(e) => {
                            warn!(url = %source.url, error = %e, "page fetch failed");
                            report.failed_urls.push(FailedUrl {
                                url: source.url.clone(),
                                reason: e.to_string(),
                                failure: evidence.then(|| Failure::new(&e)),
                            });
                        }
                    }
                }
                report.search.sources.push(source);
            }
        }
        if report.fetched_pages.is_empty() && !report.failed_urls.is_empty() {
            warn!(failed = report.failed_urls.len(), "all page fetches failed");
        }
        if evidence {
            report.source_overlaps = Some(overlap::find(&report.fetched_pages));
        }
        report
    }
}

impl<'q> ResearchReport<'q> {
    pub(crate) fn search_failed(search: SearchResults<'q>, error: String) -> Self {
        Self {
            search,
            search_failure: Some(error),
            ..Default::default()
        }
    }

    pub(crate) fn render(&mut self, provider: Provider, format: Format) -> (String, Degradation) {
        let mut degradation = Degradation::default();
        let source = format_args!("Search provider: {provider}");
        if let Some(error) = &self.search_failure {
            degradation.push(
                format!("{provider} search failed: {error}"),
                match provider {
                    Provider::Brave => DegradedReason::BraveSearchFailed,
                    Provider::Parallel => DegradedReason::ParallelSearchFailed,
                },
            );
        }
        for f in &self.failed_urls {
            degradation.push(
                format!("Failed to fetch {}: {} ({source})", f.url, f.reason),
                DegradedReason::UrlFetchFailed,
            );
        }
        for rule in &PAGE_DEGRADATIONS {
            let mut pages = self
                .fetched_pages
                .iter()
                .filter(|page| (rule.applies_to)(page));
            let Some(first) = pages.next() else { continue };
            let mut note = format!("{}{}", rule.research_url_prefix, first.url());
            for page in pages {
                let _ = write!(note, ", {}", page.url());
            }
            let _ = write!(note, "{} ({source})", rule.research_url_suffix);
            degradation.push(note, rule.reason);
        }
        let markdown = format.markdown(|| self.markdown(provider, !degradation.is_empty()));
        for page in &mut self.fetched_pages {
            page.record_display_limit(3, 0, MAX_PAGE_BYTES);
            page.evidence_notes(&mut degradation);
        }
        (markdown, degradation)
    }

    fn markdown(&self, provider: Provider, degraded: bool) -> String {
        let mut out = String::new();
        if self.search_failure.is_some() {
            let _ = writeln!(
                out,
                "> Warning: {provider} search failed; this is a degraded report, not a successful search with no results.\n"
            );
        } else if degraded {
            let _ = writeln!(out, "> Search provider: {provider}\n");
        }
        let _ = writeln!(out, "# Research: {}\n", escape_md_inline(self.search.query));

        if !self.fetched_pages.is_empty() {
            out.push_str("***\n\n## Fetched Pages\n\n");
        }
        let queries = once(self.search.query).chain(
            self.search
                .queries
                .iter()
                .skip(1)
                .filter(|_| provider == Provider::Parallel)
                .map(String::as_str),
        );
        for page in &self.fetched_pages {
            let _ = writeln!(out, "### {}\n", escape_md_inline(page.url()));
            for rule in page.degradations() {
                out.push_str(rule.markdown);
            }
            let content = page.with_heading_offset(3);
            let body = excerpt::excerpt(&content, queries.clone());
            out.push_str(&finish_report_body(&body, ReportBody::Fetched));
            out.push_str("\n\n");
        }

        if !self.failed_urls.is_empty() {
            let fetched = self.fetched_pages.len();
            let attempted = fetched + self.failed_urls.len();
            let _ = writeln!(
                out,
                "## Failed URLs\n\nFetched {fetched} of {attempted} pages. Check Sources for another URL to read with `scout fetch`. If access is denied, search the title for a public copy from the publisher or another signatory.\n"
            );
            for f in &self.failed_urls {
                let _ = writeln!(
                    out,
                    "- {} ({})",
                    escape_md_inline(&f.url),
                    escape_md_inline(&f.reason)
                );
            }
            out.push('\n');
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
        out
    }
}

#[cfg(test)]
mod tests;
