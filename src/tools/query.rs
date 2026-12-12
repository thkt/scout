use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;

use futures_util::{FutureExt, TryFutureExt};
use tokio::time::{Instant, timeout, timeout_at};
use tracing::{info, warn};

use crate::brave::client::BraveError;
use crate::envelope::{CommandOutput, DegradedReason};
use crate::fetch::converter::FetchResult;
use crate::fetch::converter::evidence::{Attempt, AttemptSource};
use crate::fetch::{FetchError, PageOptions, PdfInputLimit, RedactedLogUrl};
use crate::openalex;
use crate::parallel::{ParallelError, SearchRequest};
use crate::search::engine::{FETCH_TIMEOUT, ResearchReport, SearchResults};
use crate::search::{Provider, normalize_sources};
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
        let parallel = match params.provider {
            Some(Provider::Brave) => None,
            requested => match self.parallel().await {
                Ok(client) => Some(client),
                Err(ParallelError::ApiKeyNotSet) if requested.is_none() => None,
                Err(error) => return Err(error.into()),
            },
        };
        let (provider, lookup) = if let Some(client) = parallel {
            let request = client.search(&request);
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
            if objective.is_some() || queries.len() > 1 {
                warn!("Brave ignores --objective and searches only the first query");
            }
            (
                Provider::Brave,
                brave.search(query, params.lang).err_into().right_future(),
            )
        };
        *selected = Some(provider);
        let mut results = SearchResults {
            query,
            queries: &queries,
            objective,
            sources: Vec::new(),
        };
        let report = match lookup.await {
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

            let (markdown, mut degradation) = report.render(provider);
            for page in &report.fetched_pages {
                page.evidence_notes(&mut degradation);
            }
            let data = to_data_value(&report, "research report")?;
            return Ok(CommandOutput::with_degradation(markdown, data, degradation));
        }
        let results = report.search;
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

        info!(url = %RedactedLogUrl(&url), js = params.js, raw = params.raw, "fetch");

        if let Some(path) = params.output {
            return self.fetch_image_to(&url, params.js, Path::new(&path)).await;
        }
        let opts = PageOptions {
            inspect_doi_html: false,
            pages: params.pages,
            pdf_limit: PdfInputLimit::SingleFetch,
            js: params.js,
            raw: params.raw,
            agent_search: true,
            evidence: params.evidence,
            https_only: false,
        };
        let deadline = Instant::now() + self.config.fetch_timeout;
        let doi = params.oa.then(|| openalex::doi_of(&url)).flatten();
        let mut attempts = Vec::new();
        let first = Attempt::record(
            &mut attempts,
            opts.evidence,
            AttemptSource::Original,
            self.within_fetch_timeout(
                &url,
                self.fetcher.page(
                    &url,
                    PageOptions {
                        inspect_doi_html: doi.is_some() && opts.pages.is_some(),
                        ..opts
                    },
                ),
            ),
        )
        .await;
        let (mut result, copy_note) = match (first, doi.as_deref()) {
            (Err(error @ FetchError::Status(status @ (404 | 410), _, _)), _) if params.wayback => {
                let copy =
                    timeout_at(deadline, self.archived_copy(&url, opts, &mut attempts)).await;
                let Ok(Some(result)) = copy else {
                    return Err(with_history(error, attempts));
                };
                let time = Snapshot::capture_time(result.url()).map_or_else(
                    || "(capture time unknown)".to_owned(),
                    |stamp| format!("captured at {stamp}"),
                );
                let note = format!(
                    "The page returned {status}. This is the Internet Archive copy {time}: {}",
                    result.url()
                );
                (result, Some((note, DegradedReason::ArchivedCopy)))
            }
            (Err(FetchError::Status(status @ (401 | 403), last_url, delay)), Some(doi)) => {
                let copy = self
                    .open_access_copy(doi, &url, &last_url, opts, deadline, &mut attempts)
                    .await;
                let Some(copy) = copy else {
                    return Err(with_history(
                        FetchError::Status(status, last_url, delay),
                        attempts,
                    ));
                };
                copy
            }
            (Ok(page), Some(doi)) if page.needs_open_access_copy() => {
                let copy = self
                    .open_access_copy(doi, &url, page.url(), opts, deadline, &mut attempts)
                    .await;
                copy.unwrap_or((page, None))
            }
            (Ok(page), _) => (page, None),
            (Err(error), _) => return Err(with_history(error, attempts)),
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
        fetch_output(&result, copy_note)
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
        match Attempt::record(
            attempts,
            opts.evidence,
            AttemptSource::Wayback,
            self.fetcher.archived_page(&snapshot.url, url, opts),
        )
        .await
        {
            Ok(result) => Some(result),
            Err(error) => {
                warn!(url = %RedactedLogUrl(&snapshot.url), %error, "Wayback copy fetch failed");
                None
            }
        }
    }

    async fn open_access_copy(
        &self,
        doi: &str,
        url: &str,
        last_url: &str,
        opts: PageOptions,
        deadline: Instant,
        attempts: &mut Vec<Attempt>,
    ) -> Option<(FetchResult, Option<(String, DegradedReason)>)> {
        let search = async {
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
                    self.fetcher.page(&copy_url, opts),
                )
                .await
                {
                    Ok(result) if candidate.pdf && !result.pdf() => {
                        warn!(url = %RedactedLogUrl(&copy_url), "open-access PDF candidate is not a PDF");
                    }
                    Ok(mut result)
                        if !result.needs_open_access_copy()
                            && !result.external_body().trim().is_empty() =>
                    {
                        let version = if let Some(e) = &mut result.evidence {
                            e.provenance.openalex_version = candidate.version;
                            version_note(e.provenance.openalex_version.as_deref())
                        } else {
                            ""
                        };
                        let note = format!(
                            "The publisher page was not readable. This is an open-access copy found through OpenAlex{version}: {copy_url}"
                        );
                        return Some((result, Some((note, DegradedReason::OpenAccessCopy))));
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
        };
        timeout_at(deadline, search).await.ok().flatten()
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
}

pub(super) fn to_data_value<T: serde::Serialize>(
    value: &T,
    what: &str,
) -> Result<serde_json::Value, ScoutError> {
    serde_json::to_value(value)
        .map_err(|e| ScoutError::internal_bug(format!("failed to serialize {what}: {e}")))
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
