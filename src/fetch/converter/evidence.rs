mod citations;
mod javascript;
mod signals;

use std::time::SystemTime;

use reqwest::Response;
use serde::Serialize;
use url::Url;

use super::{Extraction, FetchResult};
use crate::classify::Classify;
use crate::envelope::{Degradation, DegradedReason, ErrorCode};
use crate::fetch::FetchError;
use crate::lookup::LookupError;
use crate::openalex::{doi_of, same_doi};
use crate::wayback::Snapshot;
use citations::Citation;

#[derive(Debug, Serialize)]
pub(crate) struct Evidence {
    #[serde(skip)]
    pub(in crate::fetch) first_page: usize,
    #[serde(skip)]
    partial_range: bool,
    pub(crate) provenance: Provenance,
    pub(crate) quality: Quality,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) attempts: Vec<Attempt>,
    body_start_byte: usize,
    citations: Vec<Citation>,
    citations_truncated: bool,
    #[serde(skip)]
    extra: Vec<(DegradedReason, &'static str)>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Provenance {
    pub(crate) requested_url: String,
    retrieved_url: String,
    pub(crate) final_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    permalink: Option<String>,
    pub(crate) source_kind: &'static str,
    pub(crate) doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    declared_doi: Option<String>,
    pub(crate) openalex_version: Option<String>,
    pub(crate) archive_timestamp: Option<String>,
    extraction: Extraction,
    pub(in crate::fetch) rendered: bool,
    pub(in crate::fetch) render_attempted: bool,
    fetched_at: String,
    http_status: u16,
    content_type: Option<String>,
    etag: Option<String>,
    last_modified: Option<String>,
    published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    published_at_source: Option<String>,
    modified_at: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    language_alternates: Vec<LanguageAlternate>,
}

#[derive(Debug, Serialize)]
struct LanguageAlternate {
    hreflang: String,
    url: String,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Quality {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    garbled_pages: Vec<usize>,
    pub(crate) warnings: Vec<DegradedReason>,
    hidden_elements_removed: usize,
}

pub(crate) fn fetched_at() -> String {
    httpdate::fmt_http_date(SystemTime::now())
}

fn safe_url(input: &str) -> String {
    let Ok(mut url) = Url::parse(input) else {
        return String::new();
    };
    let _ = url.set_password(None);
    let _ = url.set_username("");
    url.into()
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttemptSource {
    Original,
    OpenalexLookup,
    WaybackLookup,
    OpenalexPdf,
    OpenalexLanding,
    Wayback,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttemptOutcome {
    Selected,
    DoiMismatch,
    ContentMismatch,
    AccessWall,
    RedirectNotice,
    EmptyContent,
    NoCandidates,
    HttpError,
    NetworkError,
    InvalidResponse,
    Timeout,
    FetchError,
}

impl AttemptSource {
    fn outcome(self, page: &FetchResult) -> AttemptOutcome {
        match self {
            Self::OpenalexPdf if !page.pdf() => AttemptOutcome::ContentMismatch,
            _ if page.access_wall == super::WallSignal::Blocked => AttemptOutcome::AccessWall,
            _ if page.redirect_notice.is_some() => AttemptOutcome::RedirectNotice,
            Self::OpenalexPdf | Self::OpenalexLanding if page.has_no_body() => {
                AttemptOutcome::EmptyContent
            }
            _ if matches!(page.doi_warning, Some(DegradedReason::DoiMismatch)) => {
                AttemptOutcome::DoiMismatch
            }
            _ => AttemptOutcome::Selected,
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Attempt {
    source: AttemptSource,
    status: Option<u16>,
    outcome: AttemptOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_secs: Option<u64>,
}

impl Attempt {
    pub(crate) fn select(&mut self) {
        self.outcome = AttemptOutcome::Selected;
    }

    fn start(attempts: &mut Vec<Self>, source: AttemptSource) -> &mut Self {
        attempts.push_mut(Self {
            source,
            status: None,
            outcome: AttemptOutcome::Timeout,
            retry_after_secs: None,
        })
    }

    pub(crate) async fn lookup<T>(
        attempts: &mut Vec<Self>,
        enabled: bool,
        source: AttemptSource,
        lookup: impl Future<Output = Result<Option<T>, LookupError>>,
    ) -> Option<T> {
        if !enabled {
            return lookup.await.ok().flatten();
        }
        let event = Self::start(attempts, source);
        event.outcome = match lookup.await {
            Ok(Some(value)) => {
                attempts.pop();
                return Some(value);
            }
            Ok(None) => AttemptOutcome::NoCandidates,
            Err(LookupError::Http(status, delay)) => {
                event.retry_after_secs = delay;
                event.status = Some(status);
                AttemptOutcome::HttpError
            }
            Err(LookupError::Network(e)) if e.is_timeout() => AttemptOutcome::Timeout,
            Err(LookupError::Network(_)) => AttemptOutcome::NetworkError,
            Err(LookupError::TooLarge | LookupError::Json(_)) => AttemptOutcome::InvalidResponse,
        };
        None
    }

    pub(crate) async fn record(
        attempts: &mut Vec<Self>,
        enabled: bool,
        source: AttemptSource,
        fetch: impl Future<Output = Result<FetchResult, FetchError>>,
    ) -> Result<(FetchResult, AttemptOutcome), FetchError> {
        let attempt = enabled.then(|| Self::start(attempts, source));
        let result = fetch.await.map(|page| {
            let outcome = source.outcome(&page);
            (page, outcome)
        });
        let Some(attempt) = attempt else {
            return result;
        };
        match &result {
            Ok((page, outcome)) => {
                attempt.status = page.evidence.as_ref().map(|e| e.provenance.http_status);
                attempt.outcome = *outcome;
            }
            Err(error) => {
                attempt.status = error.http_status();
                attempt.retry_after_secs = error.retry_after_secs();
                attempt.outcome = match error {
                    FetchError::Response(_, cause) if matches!(**cause, FetchError::NotPdf) => {
                        AttemptOutcome::ContentMismatch
                    }
                    FetchError::Status(..) => AttemptOutcome::HttpError,
                    _ if matches!(error.classify().kind, ErrorCode::Timeout) => {
                        AttemptOutcome::Timeout
                    }
                    _ => AttemptOutcome::FetchError,
                };
            }
        }
        result
    }
}

fn doi_mismatch(requested: Option<&str>, declared: &str) -> bool {
    requested.is_some_and(|doi| !same_doi(doi, declared))
}

pub(in crate::fetch) fn inspect_doi(
    doc: &dom_query::Document,
    requested: Option<&str>,
    evidence: Option<&mut Evidence>,
) -> Option<DegradedReason> {
    let declared = match super::structured::declared_doi(doc) {
        Ok(doi) => doi?,
        Err(reason) => return Some(reason),
    };
    let mismatch = doi_mismatch(requested, &declared);
    if let Some(e) = evidence {
        let p = &mut e.provenance;
        p.doi.get_or_insert_with(|| declared.clone());
        p.declared_doi = Some(declared);
    }
    mismatch.then_some(DegradedReason::DoiMismatch)
}

impl Evidence {
    pub(in crate::fetch) fn start(url: &str, response: &Response) -> Self {
        let header = |name: &str| {
            response
                .headers()
                .get(name)?
                .to_str()
                .ok()
                .map(str::to_owned)
        };
        let requested_url = safe_url(url);
        Self {
            first_page: 1,
            partial_range: header("content-range").is_some_and(|h| signals::partial_range(&h)),
            attempts: Vec::new(),
            provenance: Provenance {
                retrieved_url: requested_url.clone(),
                requested_url,
                final_url: String::new(),
                commit_sha: None,
                permalink: None,
                source_kind: "direct",
                doi: doi_of(url),
                declared_doi: None,
                openalex_version: None,
                archive_timestamp: None,
                extraction: Extraction::PlainText,
                rendered: false,
                render_attempted: false,
                fetched_at: fetched_at(),
                http_status: response.status().as_u16(),
                content_type: header("content-type"),
                etag: header("etag"),
                last_modified: header("last-modified"),
                published_at: None,
                published_at_source: None,
                modified_at: None,
                language_alternates: Vec::new(),
            },
            quality: Quality::default(),
            body_start_byte: 0,
            citations: Vec::new(),
            citations_truncated: false,
            extra: Vec::new(),
        }
    }

    pub(crate) fn copy_from(&mut self, original: &str, reason: DegradedReason) {
        let p = &mut self.provenance;
        p.requested_url = safe_url(original);
        p.doi = doi_of(original).or_else(|| p.declared_doi.clone());
        p.source_kind = match reason {
            DegradedReason::ArchivedCopy => {
                p.archive_timestamp = Snapshot::capture_time(&p.final_url).map(str::to_owned);
                "archived_copy"
            }
            DegradedReason::OpenAccessCopy => "open_access_copy",
            _ => return,
        };
        self.quality.warnings.insert(0, reason);
    }

    pub(crate) fn check_doi(&mut self) {
        let p = &self.provenance;
        if let Some(declared) = &p.declared_doi
            && doi_mismatch(p.doi.as_deref(), declared)
        {
            self.warn(
                DegradedReason::DoiMismatch,
                "The page declares a different DOI from the requested work. Verify the citation",
            );
        }
    }

    fn warn(&mut self, reason: DegradedReason, message: &'static str) {
        self.quality.warnings.push(reason);
        self.extra.push((reason, message));
    }
}

impl FetchResult {
    pub(in crate::fetch) fn attach(
        mut self,
        evidence: Option<Evidence>,
        html: Option<(dom_query::Document, super::structured::Publication)>,
    ) -> Self {
        let Some(mut e) = evidence else { return self };
        e.provenance.final_url = safe_url(&self.url);
        e.provenance.extraction = self.extraction;
        if self.pdf() {
            e.quality.garbled_pages = self
                .external_body()
                .split_terminator('\u{c}')
                .enumerate()
                .filter(|(_, page)| !page.trim().is_empty() && super::garble::looks_garbled(page))
                .map(|(i, _)| i + e.first_page)
                .take(citations::MAX_LOCATIONS)
                .collect();
            self.pdf_garbled |= !e.quality.garbled_pages.is_empty();
        }
        let body = self.external_body();
        e.body_start_byte = self.body_start_byte;
        e.quality
            .warnings
            .extend(self.degradations().map(|rule| rule.reason));
        e.inspect(&self, html);
        (e.citations, e.citations_truncated) =
            citations::locations(body, self.body_start_byte, self.extraction, e.first_page);
        self.evidence = Some(Box::new(e));
        self
    }

    pub(crate) fn evidence_notes(&self, degradation: &mut Degradation) {
        if let Some(e) = &self.evidence {
            for (reason, message) in &e.extra {
                degradation.push(format!("{message} ({})", e.provenance.final_url), *reason);
            }
        }
    }
}
