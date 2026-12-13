use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use tokio::time::{Instant, timeout, timeout_at};
use tracing::{info, warn};

use crate::brave::client::{BraveClient, BraveError};
use crate::envelope::{CommandOutput, DegradedReason};
use crate::fetch::PageRequest::{Archive, Direct};
use crate::fetch::converter::FetchResult;
use crate::fetch::converter::evidence::{Attempt, AttemptOutcome, AttemptSource};
use crate::fetch::{FetchError, PageOptions, PdfInputLimit, RedactedLogUrl};
use crate::openalex;
use crate::parallel::{ParallelClient, ParallelError, SearchRequest};
use crate::redacted::Redacted;
use crate::search::engine::{FETCH_TIMEOUT, ResearchReport, SearchResults};
use crate::search::{Provider, normalize_sources};
use crate::secret_source::Credential;
use crate::wayback::Snapshot;
use crate::yaml::write_yaml_str_whole;

use super::params::{FetchParams, QUERY, SearchParams, URL};
use super::save::{ensure_new_file_can_be_created, save_new_file};
use super::{Scout, ScoutError, fetch_output, input};

const MAX_OBJECTIVE_CHARS: usize = 4_000;

fn with_history(error: FetchError, attempts: Vec<Attempt>) -> ScoutError {
    let mut err = ScoutError::from(error);
    err.attempts = attempts;
    err
}

fn version_note(version: Option<&str>) -> &'static str {
    match version {
        Some("submittedVersion") => " (submitted manuscript / preprint)",
        Some("acceptedVersion") => " (accepted manuscript)",
        Some("publishedVersion") => " (published version)",
        _ => "",
    }
}

impl Scout {
    async fn search_key(
        &self,
        requested: Option<Provider>,
    ) -> Result<(Provider, Redacted), ScoutError> {
        if requested != Some(Provider::Brave)
            && let Some(key) = self.secrets.fetch(Credential::Parallel).await?
        {
            return Ok((Provider::Parallel, key));
        }
        if requested != Some(Provider::Parallel)
            && let Some(key) = self.secrets.fetch(Credential::Brave).await?
        {
            return Ok((Provider::Brave, key));
        }
        Err(match requested {
            Some(Provider::Parallel) => ParallelError::ApiKeyNotSet.into(),
            Some(Provider::Brave) => BraveError::ApiKeyNotSet.into(),
            None => ScoutError::missing_search_keys(),
        })
    }

    pub(super) async fn search(
        &self,
        mut params: SearchParams,
        depth: Option<u8>,
        evidence: bool,
        selected: &mut Option<Provider>,
        deadline: Instant,
    ) -> Result<CommandOutput, ScoutError> {
        let queries = if params.query.len() > 1 {
            if params.query.iter().any(|query| query == "-") {
                return Err(ScoutError::user_error(
                    "`-` reads a single query from stdin and cannot be combined with other queries",
                ));
            }
            params.query
        } else {
            let [query] = input::resolve([(params.query.pop(), "query", QUERY)]).await?;
            vec![query]
        };
        if queries.iter().any(|query| query.trim().is_empty()) {
            return Err(ScoutError::user_error("no query provided"));
        }
        let objective = params.objective.as_deref().map(str::trim);
        match objective {
            Some("") => return Err(ScoutError::user_error("--objective is empty")),
            Some(text) if text.chars().count() > MAX_OBJECTIVE_CHARS => {
                return Err(ScoutError::user_error(format!(
                    "--objective exceeds {MAX_OBJECTIVE_CHARS} characters"
                )));
            }
            _ => {}
        }
        let query = &queries[0];
        let request = SearchRequest {
            queries: &queries,
            objective,
            lang: params.lang,
        };

        if let Some(depth) = depth {
            info!(?queries, ?objective, depth, "research");
        } else {
            info!(?queries, ?objective, "search");
        }
        let (provider, key) = self.search_key(params.provider).await?;
        *selected = Some(provider);
        let http = self.search_http.clone();
        let retry = self.config.retry;
        let lookup = match provider {
            Provider::Parallel => {
                let client = ParallelClient::new(http, key, retry);
                #[cfg(test)]
                let client = client.with_test_endpoint(self.parallel_endpoint.as_deref());
                client.search(&request).await.map_err(ScoutError::from)
            }
            Provider::Brave => {
                if objective.is_some() || queries.len() > 1 {
                    warn!("Brave ignores --objective and searches only the first query");
                }
                let client = BraveClient::new(http, key, retry);
                #[cfg(test)]
                let client = client.with_test_endpoint(self.brave_endpoint.as_deref());
                client
                    .search(query, params.lang)
                    .await
                    .map_err(ScoutError::from)
            }
        };
        let mut results = SearchResults {
            query,
            queries: &queries,
            objective,
            sources: Vec::new(),
        };
        let mut report = match lookup {
            Ok(sources) => {
                results.sources = normalize_sources(sources);
                results
                    .fetch_pages(
                        &self.fetcher,
                        depth.unwrap_or(0),
                        evidence,
                        FETCH_TIMEOUT,
                        deadline,
                    )
                    .await
            }
            Err(e) if depth.is_some() && e.error_kind().is_retryable() => {
                warn!(%provider, error = %e, "search failed; returning degraded report");
                ResearchReport::search_failed(results, e.message().to_owned())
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

            let (markdown, degradation) = report.render(provider, self.format);
            let data = self.format.data(&report, "research report")?;
            return Ok(CommandOutput::with_degradation(markdown, data, degradation));
        }
        let results = report.search;
        info!(sources = results.sources.len(), "search complete");

        let markdown = self.format.markdown(|| {
            results
                .sources
                .iter()
                .map(|s| s.url.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });

        let data = self.format.data(&results, "search results")?;
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn fetch(&self, params: FetchParams) -> Result<CommandOutput, ScoutError> {
        let [url] = input::resolve([(params.url, "url", URL)]).await?;

        info!(url = %RedactedLogUrl(&url), js = params.js, raw = params.raw, "fetch");

        if let Some(path) = params.output {
            return self.fetch_image_to(&url, params.js, Path::new(&path)).await;
        }
        let deadline = Instant::now() + self.config.fetch_timeout;
        let opts = PageOptions {
            deadline: Some(deadline),
            inspect_doi_html: false,
            pages: params.pages,
            pdf_limit: PdfInputLimit::SingleFetch,
            js: params.js,
            raw: params.raw,
            agent_search: true,
            evidence: params.evidence,
            https_only: false,
        };
        let doi = params.oa.then(|| openalex::doi_of(&url)).flatten();
        let original = PageOptions {
            inspect_doi_html: doi.is_some() && opts.pages.is_some(),
            ..opts
        };
        let mut attempts = Vec::new();
        let first = Attempt::record(
            &mut attempts,
            opts.evidence,
            AttemptSource::Original,
            self.within_fetch_timeout(&url, self.fetcher.page(Direct(&url), original)),
        )
        .await;
        let fallback = async {
            let last_url = match &first {
                Err(FetchError::Status(status @ (404 | 410), _, _)) if params.wayback => {
                    let result = self.archived_copy(&url, opts, &mut attempts).await?;
                    let time = Snapshot::capture_time(result.url()).map_or_else(
                        || "(capture time unknown)".to_owned(),
                        |stamp| format!("captured at {stamp}"),
                    );
                    let note = format!(
                        "The page returned {status}. This is the Internet Archive copy {time}: {}",
                        result.url()
                    );
                    return Some((result, note, DegradedReason::ArchivedCopy));
                }
                Err(FetchError::Status(401 | 403, last_url, _)) => last_url,
                Ok((page, AttemptOutcome::AccessWall | AttemptOutcome::RedirectNotice)) => {
                    page.url()
                }
                _ => return None,
            };
            self.open_access_copy(doi.as_deref()?, &url, last_url, opts, &mut attempts)
                .await
        };
        let copy = timeout_at(deadline, fallback).await.ok().flatten();
        let (mut result, copy_note) = match (copy, first) {
            (Some((page, note, reason)), _) => (page, Some((note, reason))),
            (None, Ok((page, _))) => (page, None),
            (None, Err(error)) => return Err(with_history(error, attempts)),
        };

        if opts.pages.is_some() && !result.pdf() {
            return Err(with_history(FetchError::NotPdf, attempts));
        }
        info!(url = %RedactedLogUrl(&url), "fetch complete");
        if let Some(e) = &mut result.evidence {
            e.attempts = attempts;
            if let Some((_, reason)) = &copy_note {
                e.copy_from(&url, *reason);
            }
        }
        fetch_output(result, copy_note, self.format)
    }

    async fn archived_copy(
        &self,
        url: &str,
        opts: PageOptions,
        attempts: &mut Vec<Attempt>,
    ) -> Option<FetchResult> {
        let snapshot = Attempt::lookup(
            attempts,
            opts.evidence,
            AttemptSource::WaybackLookup,
            self.wayback.closest(url),
        )
        .await?;
        Attempt::record(
            attempts,
            opts.evidence,
            AttemptSource::Wayback,
            self.fetcher.page(Archive(&snapshot, url), opts),
        )
        .await
        .map(|(page, _)| page)
        .inspect_err(|error| {
            warn!(url = %RedactedLogUrl(&snapshot.url), %error, "Wayback copy fetch failed");
        })
        .ok()
    }

    async fn open_access_copy(
        &self,
        doi: &str,
        url: &str,
        last_url: &str,
        opts: PageOptions,
        attempts: &mut Vec<Attempt>,
    ) -> Option<(FetchResult, String, DegradedReason)> {
        let candidates = Attempt::lookup(
            attempts,
            opts.evidence,
            AttemptSource::OpenalexLookup,
            self.openalex.open_access_urls(doi, &[url, last_url]),
        )
        .await?;
        for candidate in candidates {
            let copy_url = candidate.url;
            match Attempt::record(
                attempts,
                opts.evidence,
                if candidate.pdf {
                    AttemptSource::OpenalexPdf
                } else {
                    AttemptSource::OpenalexLanding
                },
                self.fetcher.page(Direct(&copy_url), opts),
            )
            .await
            {
                Ok((_, AttemptOutcome::ContentMismatch)) => {
                    warn!(url = %RedactedLogUrl(&copy_url), "open-access PDF candidate is not a PDF");
                }
                Ok((mut result, AttemptOutcome::Selected)) => {
                    let version = if let Some(e) = &mut result.evidence {
                        e.provenance.openalex_version = candidate.version;
                        version_note(e.provenance.openalex_version.as_deref())
                    } else {
                        ""
                    };
                    let note = format!(
                        "The publisher page was not readable. This is an open-access copy found through OpenAlex{version}: {copy_url}"
                    );
                    return Some((result, note, DegradedReason::OpenAccessCopy));
                }
                Ok(_) => {
                    warn!(url = %RedactedLogUrl(&copy_url), "open-access copy is empty, blocked or a redirect notice");
                }
                Err(error) => {
                    warn!(url = %RedactedLogUrl(&copy_url), %error, "open-access copy fetch failed");
                }
            }
        }
        None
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
        let fields = [
            ("path", path.display().to_string()),
            ("url", image.url),
            ("content_type", image.format.mime().to_owned()),
        ];
        let markdown = self.format.markdown(|| {
            let mut out = String::from("---\n");
            for (key, value) in &fields {
                write_yaml_str_whole(&mut out, key, value);
            }
            let _ = writeln!(out, "bytes: {bytes}\n---");
            out
        });
        let data = self.format.json(|| {
            let mut data = serde_json::Value::from_iter(fields);
            data["bytes"] = bytes.into();
            data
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
}

#[cfg(test)]
#[test]
fn version_labels_require_an_explicit_known_value() {
    assert_eq!(
        version_note(Some("acceptedVersion")),
        " (accepted manuscript)"
    );
    assert_eq!(
        version_note(Some("publishedVersion")),
        " (published version)"
    );
    assert_eq!(version_note(Some("unrecognized")), "");
    assert_eq!(version_note(None), "");
}
