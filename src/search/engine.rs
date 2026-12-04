use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::mem;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use tokio::time::{Instant, timeout, timeout_at};
use tracing::warn;
use url::Url;

use crate::envelope::{Degradation, DegradedReason};
use crate::fetch::converter::{FetchResult, PAGE_DEGRADATIONS};
use crate::fetch::{FetchError, Fetcher, PageOptions};
use crate::markdown::{escape_md_inline, md_link, truncate_with_note};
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

// A shared title or path identifies candidates only. The GET response supplies
// the evidence that determines whether a later rank is actually removed.
fn comparison_candidates(sources: &[SearchResult]) -> Vec<bool> {
    let mut titles = HashMap::<_, Vec<usize>>::new();
    let mut paths = HashMap::<_, (bool, Vec<usize>)>::new();
    for (rank, source) in sources.iter().enumerate() {
        let Ok(url) = Url::parse(&source.url) else {
            continue;
        };
        let title = source.title.trim();
        if !title.is_empty() {
            titles.entry((url.origin(), title)).or_default().push(rank);
        }
        let (has_query, ranks) = paths
            .entry((url.origin(), url.path().to_owned()))
            .or_default();
        *has_query |= url.query().is_some();
        ranks.push(rank);
    }
    let mut candidates = vec![false; sources.len()];
    for ranks in titles.into_values().chain(
        paths
            .into_values()
            .filter_map(|(has_query, ranks)| has_query.then_some(ranks)),
    ) {
        if ranks.len() > 1 {
            for rank in ranks {
                candidates[rank] = true;
            }
        }
    }
    candidates
}

impl<'q> SearchResults<'q> {
    pub(crate) async fn fetch_pages(
        self,
        fetcher: &Fetcher,
        depth: u8,
        source_timeout: Duration,
        command_deadline: Instant,
    ) -> ResearchReport<'q> {
        let mut report = ResearchReport {
            search: self,
            ..Default::default()
        };
        let candidates = comparison_candidates(&report.search.sources);
        let mut sources = mem::take(&mut report.search.sources)
            .into_iter()
            .zip(candidates);
        let mut remaining = usize::from(depth);
        let mut final_urls = HashSet::new();
        let mut canonicals = HashSet::new();
        while sources.len() > 0 {
            // Fill depth in rank order. When a duplicate frees a slot, fetch the
            // next source. After depth is full only comparison candidates need I/O.
            let fetch_body = remaining > 0;
            let count = if fetch_body { remaining } else { sources.len() };
            let deadline = command_deadline.min(Instant::now() + COMPARISON_TIMEOUT);
            let mut slots: Vec<_> = sources
                .by_ref()
                .take(count)
                .map(|(source, compare)| (source, compare, None, None))
                .collect();
            stream::iter(&mut slots)
                .for_each_concurrent(
                    MAX_CONCURRENT_PAGE_FETCHES,
                    |(source, compare, identity, page)| async move {
                        if fetch_body {
                            let result = timeout(
                                source_timeout,
                                fetcher.page_with_identity(
                                    &source.url,
                                    PageOptions {
                                        https_only: true,
                                        ..PageOptions::default()
                                    },
                                    *compare,
                                ),
                            )
                            .await
                            .unwrap_or_else(|_| {
                                Err(FetchError::no_response_within(source_timeout))
                            });
                            *page = Some(result.map(|(body, evidence)| {
                                *identity = evidence;
                                body
                            }));
                        } else if *compare && Instant::now() < deadline {
                            *identity = timeout_at(deadline, fetcher.page_identity(&source.url))
                                .await
                                .ok()
                                .and_then(Result::ok);
                        }
                    },
                )
                .await;
            for (source, _, identity, page) in slots {
                if let Some(identity) = identity {
                    let origin = Url::parse(&source.url)
                        .expect("validated search URL")
                        .origin();
                    let same_final = !final_urls.insert((origin.clone(), identity.final_url));
                    let same_canonical = identity
                        .canonical
                        .is_some_and(|url| !canonicals.insert((origin, url)));
                    if same_final || same_canonical {
                        continue;
                    }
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
