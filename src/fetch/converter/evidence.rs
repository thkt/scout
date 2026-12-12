mod citations;
mod signals;

use std::time::SystemTime;

use reqwest::Response;
use ring::digest::{SHA256, digest};
use serde::Serialize;
use url::Url;

use super::{Extraction, FetchResult};
use crate::envelope::{Degradation, DegradedReason};
use crate::openalex::doi_of;
use crate::wayback::Snapshot;
use citations::Citation;

#[derive(Debug, Serialize)]
pub(crate) struct Evidence {
    pub(crate) provenance: Provenance,
    pub(crate) quality: Quality,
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
    modified_at: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Quality {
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
            provenance: Provenance {
                retrieved_url: requested_url.clone(),
                requested_url,
                final_url: String::new(),
                commit_sha: None,
                permalink: None,
                source_kind: "direct",
                doi: doi_of(url),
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
                modified_at: None,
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
        p.doi = doi_of(original);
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
        js_shell: bool,
    ) -> Self {
        let Some(mut e) = evidence else { return self };
        e.provenance.final_url = safe_url(&self.url);
        e.provenance.extraction = match self.html_extraction {
            Some(Extraction::Readability) => "readability",
            Some(Extraction::JsonLd) => "json_ld",
            Some(Extraction::GithubBlob) => "github_blob",
            Some(Extraction::RawRequested) => "raw",
            Some(Extraction::RawFallback) => "raw_fallback",
            None if self.pdf => "pdf_text",
            None => "plain_text",
        };
        let body = self.external_body();
        e.body_start_byte = self.markdown.len() - body.len();
        e.body_sha256 = sha256(body.as_bytes());
        e.quality
            .warnings
            .extend(self.degradations().map(|rule| rule.reason));
        e.inspect(&self, html, js_shell);
        let github = self.html_extraction == Some(Extraction::GithubBlob);
        let (text, start) = if github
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
