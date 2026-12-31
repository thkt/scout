mod agent_search;
#[cfg(any(test, feature = "js-rendering"))]
mod cdp;
pub(crate) mod converter;
mod download;
mod error;
mod extractor;
mod identity;
mod image_format;
mod ssrf;
mod visibility;

#[cfg(all(test, feature = "js-rendering"))]
pub(crate) use cdp::launch::CDP_TIMEOUT;
pub(crate) use ssrf::{
    DnsResolver, EgressMode, RedactedLogUrl, SsrfResolver, TokioDnsResolver, detect_egress_mode,
};
#[cfg(test)]
pub(crate) use ssrf::{StaticDnsResolver, failing_dns, unexpected_dns};

use std::str::FromStr;
use std::sync::Arc;

use reqwest::Client;
#[cfg(feature = "js-rendering")]
use reqwest::StatusCode;
use tokio::sync::{OnceCell, watch};
use tokio::time::{Instant, timeout_at};
use tracing::debug;

use crate::wayback::Snapshot;
pub(crate) use error::{FetchError, RejectedImageType};
pub(crate) use identity::PageIdentity;
use identity::document_base;

#[cfg(feature = "js-rendering")]
use cdp::launch::fetch_with_cdp;
use converter::evidence::Evidence;
use converter::{FetchResult, pdf_text_result, plain_text_result, to_fetch_result};
pub(crate) use download::DownloadedImage;
use download::{DownloadMode, PageFormat};
pub(crate) use image_format::ImageFormat;

pub(crate) enum PageRequest<'a> {
    Direct(&'a str),
    OpenAccess(&'a str, &'a str),
    Archive(&'a Snapshot, &'a str),
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PageOptions {
    pub(crate) deadline: Option<Instant>,
    pub(crate) inspect_doi_html: bool,
    pub(crate) pages: Option<PdfPages>,
    pub(crate) js: bool,
    pub(crate) raw: bool,
    pub(crate) evidence: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PdfPages {
    pub(crate) first: usize,
    pub(crate) last: usize,
}

impl FromStr for PdfPages {
    type Err = &'static str;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let (first, last) = input.split_once('-').unwrap_or((input, input));
        let parse = |s: &str| {
            s.parse::<usize>()
                .ok()
                .filter(|&n| {
                    n > 0 && i32::try_from(n).is_ok() && s.bytes().all(|b| b.is_ascii_digit())
                })
                .ok_or("expected a positive PDF page number (1..2147483647)")
        };
        let pages = Self {
            first: parse(first)?,
            last: parse(last)?,
        };
        if pages.first > pages.last {
            return Err("last PDF page precedes the first");
        }
        Ok(pages)
    }
}

pub(crate) struct Fetcher {
    client: OnceCell<Client>,
    build_client: Box<dyn Fn() -> reqwest::Result<Client> + Send + Sync>,
    dns: Arc<dyn DnsResolver>,
    egress: EgressMode,
    cancel: watch::Sender<bool>,
}

const MAX_RESPONSE_BYTES: usize = 10_000_000;

const FETCH_MAX_REDIRECTS: usize = 5;

impl Fetcher {
    #[cfg(test)]
    pub(crate) fn set_test_overrides(
        &mut self,
        dns: Option<Arc<dyn DnsResolver>>,
        client: Option<Client>,
    ) {
        if let Some(dns) = dns {
            self.dns = dns;
        }
        if let Some(client) = client {
            self.client = OnceCell::new_with(Some(client));
        }
    }

    // Redirects and concurrent identity checks share one connection pool.
    pub(crate) async fn client(&self) -> reqwest::Result<&Client> {
        self.client
            .get_or_try_init(|| async { (self.build_client)() })
            .await
    }

    pub(crate) fn new(client: Client, dns: Arc<dyn DnsResolver>, egress: EgressMode) -> Self {
        Self::with_client_factory(move || Ok(client.clone()), dns, egress)
    }

    pub(crate) fn with_client_factory(
        build: impl Fn() -> reqwest::Result<Client> + Send + Sync + 'static,
        dns: Arc<dyn DnsResolver>,
        egress: EgressMode,
    ) -> Self {
        Self {
            client: OnceCell::new(),
            build_client: Box::new(build),
            dns,
            egress,
            cancel: watch::channel(false).0,
        }
    }

    pub(crate) fn cancel_handle(&self) -> &watch::Sender<bool> {
        &self.cancel
    }

    pub(crate) async fn image(&self, url: &str, js: bool) -> Result<DownloadedImage, FetchError> {
        self.download(url, DownloadMode::Standard)
            .await?
            .image(js)
            .await
    }

    pub(crate) async fn page(
        &self,
        request: PageRequest<'_>,
        opts: PageOptions,
    ) -> Result<FetchResult, FetchError> {
        let (url, link_base, copy_doi) = match request {
            PageRequest::Direct(url) => (url, None, None),
            PageRequest::OpenAccess(url, doi) => (url, None, Some(doi)),
            PageRequest::Archive(copy, base) => (copy.url.as_str(), Some(base), None),
        };
        #[cfg(not(feature = "js-rendering"))]
        if opts.js {
            return Err(FetchError::BrowserNotFound(
                "js-rendering feature required — rebuild with `--features js-rendering`".into(),
            ));
        }

        let mode = if opts.js {
            DownloadMode::Render
        } else {
            DownloadMode::Standard
        };
        let response = self.download(url, mode).await?;
        let status = response.response.status().as_u16();
        let original = self
            .process_response(url, link_base, copy_doi, opts, response)
            .await
            .map_err(|error| {
                if opts.evidence {
                    FetchError::Response(status, Box::new(error))
                } else {
                    error
                }
            })?;
        if link_base.is_some() {
            return Ok(original);
        }
        let Some(target) = original.immediate_refresh() else {
            return Ok(original);
        };
        let follow = async {
            let response = self.download_once(target, mode).await?;
            let next = self
                .process_response(url, None, copy_doi, opts, response)
                .await
                .ok()?;
            (!next.has_no_body() && !next.needs_open_access_copy()).then_some(next)
        };
        let replacement = match opts.deadline {
            Some(deadline) => timeout_at(deadline, follow).await.ok().flatten(),
            None => follow.await,
        };
        Ok(replacement.unwrap_or(original))
    }

    async fn process_response(
        &self,
        url: &str,
        link_base: Option<&str>,
        copy_doi: Option<&str>,
        opts: PageOptions,
        response: download::FinalResponse,
    ) -> Result<FetchResult, FetchError> {
        let mut evidence = opts
            .evidence
            .then(|| Evidence::start(url, &response.response));
        #[cfg(feature = "js-rendering")]
        let headers = (opts.js
            && matches!(self.egress, EgressMode::Direct)
            && response.response.status() == StatusCode::OK)
            .then(|| response.response.headers().clone());
        let (final_url, format, body) = response.page_with_options(opts).await?;
        let download::DecodedBody {
            text,
            uncertain: decode_uncertain,
        } = body;
        match format {
            PageFormat::Pdf => {
                return Ok(pdf_text_result(
                    text,
                    final_url.into_string(),
                    opts.pages,
                    evidence,
                ));
            }
            PageFormat::SourceText if !opts.js => {
                let mut page = plain_text_result(&text, final_url.into_string(), decode_uncertain);
                page.source = opts.raw.then_some(text);
                return Ok(page.attach(evidence, None));
            }
            PageFormat::Html | PageFormat::SourceText => {}
        }
        let html = x_page_content(final_url.as_url(), text)?;
        #[cfg(feature = "js-rendering")]
        let (html, decode_uncertain) = if opts.js {
            let document = headers
                .filter(|_| format == PageFormat::Html && !decode_uncertain)
                .and_then(|headers| cdp::InitialDocument::new(final_url.as_url(), &headers, html));
            let rendered = fetch_with_cdp(
                &final_url,
                document,
                false,
                Arc::clone(&self.dns),
                &self.cancel,
                opts.deadline,
            )
            .await?;
            if let Some(e) = &mut evidence {
                e.provenance.render_attempted = true;
                e.provenance.rendered = true;
            }
            (x_page_content(final_url.as_url(), rendered)?, false)
        } else {
            (html, decode_uncertain)
        };

        let html_source = format == PageFormat::Html;
        let document = converter::html::parse_page(&html, opts.js);
        let doi_warning = if html_source && (evidence.is_some() || copy_doi.is_some()) {
            converter::evidence::inspect_doi(&document, copy_doi, evidence.as_mut())
        } else {
            None
        };
        let mut publication = if opts.raw && evidence.is_none() {
            Default::default()
        } else {
            converter::structured::publication(&document, final_url.as_url())
        };
        let base = link_base.and_then(|base| url::Url::parse(base).ok());
        let mut article = extractor::extract_document(
            document,
            base.as_ref().unwrap_or(final_url.as_url()),
            opts.raw,
            &publication,
        );
        if !opts.raw
            && html_source
            && let Some(kind) =
                converter::structured::recover(&mut article, &mut publication, final_url.as_url())
        {
            article.extraction = kind;
        }
        let metadata = ((evidence.is_some() && html_source) || agent_search::may_announce(&html))
            .then(|| dom_query::Document::from(html.as_str()));
        let endpoint = metadata
            .as_ref()
            .and_then(|doc| agent_search::endpoint(doc, final_url.as_url()));
        debug!(url = %RedactedLogUrl(final_url.as_str()), bytes = html.len(), "page fetched");
        let mut page = to_fetch_result(
            &article,
            endpoint.as_deref(),
            final_url.into_string(),
            decode_uncertain,
            html_source,
        );

        if opts.pages.is_some() && !page.needs_open_access_copy() {
            return Err(FetchError::NotPdf);
        }
        page.doi_warning = doi_warning;
        let mut page = page.attach(
            evidence,
            metadata
                .filter(|_| html_source)
                .map(|doc| (doc, publication)),
        );
        page.source = opts.raw.then_some(html);
        Ok(page)
    }
}

fn x_page_content(url: &url::Url, html: String) -> Result<String, FetchError> {
    if !matches!(
        url.host_str(),
        Some("x.com" | "www.x.com" | "twitter.com" | "www.twitter.com" | "mobile.twitter.com")
    ) {
        return Ok(html);
    }
    if matches!(url.path().trim_end_matches('/'), "/login" | "/i/flow/login") {
        return Err(FetchError::LoginRequired);
    }
    let document = dom_query::Document::from(html.as_str());
    let title = document.select("title").text();
    if matches!(
        title.trim().to_ascii_lowercase().as_str(),
        "log in to x / x" | "log in to x" | "sign in to x" | "xにログイン / x"
    ) || document
        .select("[data-testid='LoginForm_Login_Button']")
        .exists()
    {
        return Err(FetchError::LoginRequired);
    }
    if document
        .select("h1,h2,[role=heading]")
        .iter()
        .any(|heading| {
            heading
                .text()
                .trim()
                .eq_ignore_ascii_case("Log in or sign up for X")
        })
    {
        for article in document.select("article").iter() {
            if article.select("a[href]").iter().any(|link| {
                link.attr("href")
                    .is_some_and(|href| href.as_ref() == url.path())
            }) {
                return Ok(html);
            }
        }
        return Err(FetchError::LoginRequired);
    }
    Ok(html)
}

fn find_ascii_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    debug_assert!(
        needle.is_ascii(),
        "an ASCII needle keeps the returned offset on a char boundary"
    );
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod classify_tests;
#[cfg(test)]
mod fetch_page_tests;
#[cfg(all(test, feature = "js-rendering"))]
mod js_tests;
