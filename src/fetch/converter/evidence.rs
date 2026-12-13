mod citations;
mod javascript;
mod signals;

use std::time::SystemTime;

use reqwest::Response;
use ring::digest::{SHA256, digest};
use serde::Serialize;
use url::Url;

use super::{Extraction, FetchResult};
use crate::classify::Classify;
use crate::envelope::{Degradation, DegradedReason, ErrorCode};
use crate::fetch::{FetchError, PageIdentity};
use crate::lookup::LookupError;
use crate::openalex::doi_of;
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
    pub(crate) body_sha256: String,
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
    pub(crate) extraction: &'static str,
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
    pub(crate) markdown_truncated: bool,
    hidden_elements_removed: usize,
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in digest(&SHA256, bytes).as_ref() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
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
            Self::OpenalexPdf if !page.pdf => AttemptOutcome::ContentMismatch,
            _ if page.access_wall => AttemptOutcome::AccessWall,
            _ if page.redirect_notice.is_some() => AttemptOutcome::RedirectNotice,
            Self::OpenalexPdf | Self::OpenalexLanding if page.has_no_body() => {
                AttemptOutcome::EmptyContent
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
        fetch: impl Future<Output = Result<(FetchResult, Option<PageIdentity>), FetchError>>,
    ) -> Result<(FetchResult, AttemptOutcome), FetchError> {
        let attempt = enabled.then(|| Self::start(attempts, source));
        let result = fetch.await.map(|(page, _)| {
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
                extraction: "plain_text",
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
            body_sha256: String::new(),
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
        self.check_doi();
    }

    fn check_doi(&mut self) {
        let p = &self.provenance;
        if let (Some(requested), Some(declared)) = (&p.doi, &p.declared_doi)
            && requested.to_lowercase() != declared.to_lowercase()
            && !self
                .quality
                .warnings
                .iter()
                .any(|r| matches!(r, DegradedReason::DoiMismatch))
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
    pub(crate) fn external_body(&self) -> &str {
        self.markdown
            .split_once("\n---\n\n")
            .map_or(&self.markdown, |(_, body)| body)
    }

    pub(in crate::fetch) fn attach(
        mut self,
        evidence: Option<Evidence>,
        html: Option<&str>,
    ) -> Self {
        let Some(mut e) = evidence else { return self };
        e.provenance.final_url = safe_url(&self.url);
        e.provenance.extraction = match self.html_extraction {
            Some(Extraction::Readability) => "readability",
            Some(Extraction::JsonLd) => "json_ld",
            Some(Extraction::GithubBlob) => "github_blob",
            Some(Extraction::GithubIssue) => "github_issue",
            Some(Extraction::RawRequested | Extraction::EmptyMain) => "raw",
            Some(Extraction::RawFallback) => "raw_fallback",
            None if self.pdf => "pdf_text",
            None => "plain_text",
        };
        if self.pdf {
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
        e.body_start_byte = self.markdown.len() - body.len();
        e.body_sha256 = sha256(body.as_bytes());
        e.quality
            .warnings
            .extend(self.degradations().map(|rule| rule.reason));
        e.inspect(&self, html);
        e.check_doi();
        let github = self.html_extraction == Some(Extraction::GithubBlob);
        let (text, start) = if self.html_extraction == Some(Extraction::EmptyMain) {
            ("", e.body_start_byte)
        } else if github
            && let Some((fence, rest)) = body.split_once('\n')
            && let Some((code, closing)) = rest.rsplit_once('\n')
            && fence == closing
        {
            (code, e.body_start_byte + fence.len() + 1)
        } else {
            (body, e.body_start_byte)
        };
        (e.citations, e.citations_truncated) = citations::locations(
            text,
            start,
            self.pdf,
            self.html_extraction.is_some() && !github,
        );
        if self.pdf {
            for citation in &mut e.citations {
                citation.number += e.first_page - 1;
            }
        }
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
