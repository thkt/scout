mod agent_search;
#[cfg(any(test, feature = "js-rendering"))]
mod cdp;
pub(crate) mod converter;
mod download;
mod extractor;
mod image_format;
mod rendering_heuristics;
mod ssrf;
mod visibility;

#[cfg(all(test, feature = "js-rendering"))]
pub(crate) use cdp::launch::CDP_TIMEOUT;
pub(crate) use ssrf::{
    DnsResolver, EgressMode, RedactedLogUrl, SsrfResolver, TokioDnsResolver, detect_egress_mode,
};
#[cfg(test)]
pub(crate) use ssrf::{StaticDnsResolver, failing_dns, unexpected_dns};

use std::io;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::watch;
use tracing::{debug, info, warn};

use crate::classify::{Classification, Classify};
use crate::envelope::ErrorCode;

#[cfg(feature = "js-rendering")]
use cdp::launch::fetch_with_cdp;
use converter::evidence::Evidence;
use converter::{FetchResult, pdf_text_result, plain_text_result, to_fetch_result};
pub(crate) use download::DownloadedImage;
use download::PageFormat;
use extractor::extract_article;
pub(crate) use image_format::ImageFormat;

use rendering_heuristics::{is_js_dependent, is_thin_extract};

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PageOptions {
    pub(crate) inspect_doi_html: bool,
    pub(crate) pages: Option<PdfPages>,
    pub(crate) pdf_limit: PdfInputLimit,
    pub(crate) https_only: bool,
    pub(crate) js: bool,
    pub(crate) raw: bool,
    pub(crate) agent_search: bool,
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
    client: Client,
    dns: Arc<dyn DnsResolver>,
    egress: EgressMode,
    cancel: watch::Sender<bool>,
}

const MAX_RESPONSE_BYTES: usize = 10_000_000;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum PdfInputLimit {
    #[default]
    Standard,
    SingleFetch,
}

impl PdfInputLimit {
    fn bytes(self) -> usize {
        match self {
            Self::Standard => MAX_RESPONSE_BYTES,
            Self::SingleFetch => 64_000_000,
        }
    }
}

const FETCH_MAX_REDIRECTS: usize = 5;

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchError {
    #[error("invalid URL: must be HTTP(S)")]
    InvalidScheme,

    #[error("HTTPS is required for this request and its redirects")]
    HttpsRequired,

    #[error("invalid URL: {0}")]
    InvalidUrl(#[from] url::ParseError),

    #[error("blocked: internal/private host not allowed")]
    InternalHost,

    #[error("fetch failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("too many redirects (>{0})")]
    TooManyRedirects(usize),

    #[error("redirect without Location header")]
    RedirectMissingLocation,

    #[error("DNS resolution failed: {0}")]
    DnsResolution(String),

    #[error("fetch failed: status {0}")]
    Status(u16, String, Option<u64>),

    #[error("{1}")]
    Response(u16, Box<FetchError>),

    #[error("unsupported content type: {0} (expected text, HTML or PDF)")]
    UnsupportedContentType(String),

    #[error("--pages requires a PDF response")]
    NotPdf,
    #[error("PDF extraction requires Poppler pdftotext: {0}")]
    PdfTool(io::Error),

    #[error("requested start page {0} exceeds the PDF page count")]
    PdfStartOutOfRange(usize),

    #[error("PDF has no extractable text or could not be decoded")]
    UnreadablePdf,

    #[error("PDF extraction requires Poppler pdftotext; the pdftotext on PATH is not Poppler")]
    NotPopplerPdftotext,

    #[error("X requires login to read this page")]
    LoginRequired,

    #[error("response too large (>{} bytes)", MAX_RESPONSE_BYTES)]
    TooLarge,

    #[error("PDF input too large (>{0} bytes)")]
    PdfInputTooLarge(usize),

    #[error("extracted PDF text too large (>{MAX_RESPONSE_BYTES} bytes)")]
    PdfTextTooLarge,

    #[error("--output saves PNG, JPEG, GIF, or WebP only; response content type is {0}")]
    NotAnImage(RejectedImageType),

    #[error("response body is not {0} data")]
    ImageSignatureMismatch(&'static str),

    #[error("--js does not apply to an image")]
    ImageWithJs,

    #[error("fetch timed out: {0}")]
    Timeout(String),

    #[error("browser not available: {0}")]
    BrowserNotFound(String),

    #[cfg(any(test, feature = "js-rendering"))]
    #[error("browser rendering failed: {0}")]
    BrowserFailed(String),
}

impl FetchError {
    pub(crate) fn retry_after_secs(&self) -> Option<u64> {
        if let Self::Status(_, _, delay) = self {
            *delay
        } else {
            None
        }
    }

    pub(crate) fn http_status(&self) -> Option<u16> {
        match self {
            Self::Status(code, _, _) | Self::Response(code, _) => Some(*code),
            Self::Http(e) => e.status().map(|s| s.as_u16()),
            _ => None,
        }
    }

    pub(crate) fn no_response_within(budget: Duration) -> Self {
        Self::Timeout(format!("no response within {}s", budget.as_secs()))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RejectedImageType {
    #[error("missing")]
    Missing,
    #[error("not valid ASCII")]
    NotAscii,
    #[error("{0}")]
    Media(String),
}

impl Classify for FetchError {
    fn classify(&self) -> Classification {
        let data_error = |hint| ErrorCode::DataError.with_hint(hint);
        match self {
            Self::PdfTool(_) | Self::NotPopplerPdftotext => ErrorCode::IoError.into(),
            Self::PdfStartOutOfRange(_)
            | Self::UnreadablePdf
            | Self::HttpsRequired
            | Self::RedirectMissingLocation => ErrorCode::DataError.into(),
            Self::LoginRequired | Self::BrowserNotFound(_) => ErrorCode::UsageError.into(),
            Self::InvalidScheme => data_error("URL must use http:// or https://"),
            Self::InvalidUrl(_) => data_error("URL must include scheme and host"),
            Self::InternalHost => {
                data_error("URL must point to an external host (private IPs are blocked)")
            }
            Self::UnsupportedContentType(mime) if ImageFormat::from_mime(mime).is_some() => {
                data_error("pass --output <path> (without --js) to save this image")
            }
            Self::UnsupportedContentType(_) => {
                data_error("URL must serve HTML, text or PDF content")
            }
            Self::NotAnImage(RejectedImageType::Media(mime))
                if PageFormat::from_content_type(mime).is_err() =>
            {
                data_error("scout fetches text, XML, PDF, and PNG, JPEG, GIF or WebP images only")
            }
            Self::NotPdf => data_error("remove --pages or use a direct PDF URL"),
            Self::NotAnImage(_) => data_error("remove --output to fetch this URL as text"),
            Self::ImageSignatureMismatch(_) => {
                data_error("the server sent content that does not match its Content-Type")
            }
            Self::ImageWithJs => data_error("remove --js; an image is saved as the server sent it"),
            Self::TooLarge => data_error("fetch a smaller resource"),
            Self::PdfInputTooLarge(_) | Self::PdfTextTooLarge => {
                data_error("fetch a smaller PDF or a single chapter")
            }
            Self::TooManyRedirects(_) => {
                data_error("URL has too many redirects; check for a redirect loop")
            }
            Self::Response(_, error) => error.classify(),
            Self::Status(code, _, _) => {
                let class = Classification::from_http_status(*code);
                let hint = match class.kind {
                    ErrorCode::UsageError if *code == 403 => {
                        "Access denied; check the site's access policy or try a public copy"
                    }
                    ErrorCode::UsageError => {
                        "URL requires authentication that scout does not support"
                    }
                    ErrorCode::NotFound => "Check that the URL is correct and the resource exists",
                    _ => return class,
                };
                class.kind.with_hint(hint)
            }
            Self::Timeout(_) => Classification::timeout_retry(),
            Self::DnsResolution(_) => ErrorCode::TempFailure
                .with_hint("Check the URL's domain name and your DNS resolver"),
            Self::Http(re) => Classification::from_reqwest(re),
            #[cfg(any(test, feature = "js-rendering"))]
            Self::BrowserFailed(_) => ErrorCode::IoError.into(),
        }
    }
}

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
            self.client = client;
        }
    }

    #[cfg(test)]
    pub(crate) fn test_client(&self) -> &Client {
        &self.client
    }

    pub(crate) fn new(client: Client, dns: Arc<dyn DnsResolver>, egress: EgressMode) -> Self {
        Self {
            client,
            dns,
            egress,
            cancel: watch::channel(false).0,
        }
    }

    pub(crate) fn cancel_handle(&self) -> &watch::Sender<bool> {
        &self.cancel
    }

    pub(crate) async fn image(&self, url: &str, js: bool) -> Result<DownloadedImage, FetchError> {
        self.download(url, false).await?.image(js).await
    }

    pub(crate) async fn page(
        &self,
        url: &str,
        opts: PageOptions,
    ) -> Result<FetchResult, FetchError> {
        self.page_with_identity(url, opts, false)
            .await
            .map(|(page, _)| page)
    }

    pub(crate) async fn archived_page(
        &self,
        url: &str,
        original: &str,
        opts: PageOptions,
    ) -> Result<FetchResult, FetchError> {
        self.fetch_page(url, Some(original), opts, false)
            .await
            .map(|(page, _)| page)
    }

    pub(crate) async fn page_with_identity(
        &self,
        url: &str,
        opts: PageOptions,
        compare: bool,
    ) -> Result<(FetchResult, Option<PageIdentity>), FetchError> {
        self.fetch_page(url, None, opts, compare).await
    }

    async fn fetch_page(
        &self,
        url: &str,
        link_base: Option<&str>,
        opts: PageOptions,
        compare: bool,
    ) -> Result<(FetchResult, Option<PageIdentity>), FetchError> {
        #[cfg(not(feature = "js-rendering"))]
        if opts.js {
            return Err(FetchError::BrowserNotFound(
                "js-rendering feature required — rebuild with `--features js-rendering`".into(),
            ));
        }

        let response = self.download(url, opts.https_only).await?;
        let status = response.response.status().as_u16();
        self.process_response(url, link_base, opts, compare, response)
            .await
            .map_err(|error| {
                if opts.evidence {
                    FetchError::Response(status, Box::new(error))
                } else {
                    error
                }
            })
    }

    async fn process_response(
        &self,
        url: &str,
        link_base: Option<&str>,
        opts: PageOptions,
        compare: bool,
        response: download::FinalResponse,
    ) -> Result<(FetchResult, Option<PageIdentity>), FetchError> {
        let mut evidence = opts
            .evidence
            .then(|| Evidence::start(url, &response.response));
        let (final_url, format, body) = response.page_with_options(opts).await?;
        let identity = compare.then(|| body.identity(&final_url, format));
        let html = body.text;
        let decode_uncertain = body.uncertain;
        if format == PageFormat::Pdf {
            let mut html = html;
            let mut incomplete = false;
            if let Some(pages) = opts.pages {
                let count = html.split_terminator('\u{c}').count();
                incomplete = count < pages.last - pages.first + 1;
                if let Some(e) = &mut evidence {
                    e.first_page = pages.first;
                } else {
                    html.retain(|ch| ch != '\u{c}');
                }
            }
            let mut result = pdf_text_result(&html, final_url.into_string());
            result.incomplete_range = incomplete;
            return Ok((result.attach(evidence, None, false), identity));
        }
        if format == PageFormat::SourceText && !opts.js {
            return Ok((
                plain_text_result(&html, final_url.into_string(), decode_uncertain)
                    .attach(evidence, None, false),
                identity,
            ));
        }
        let html = x_page_content(final_url.as_url(), html)?;
        let link_base = link_base.unwrap_or(final_url.as_str());
        let extract = |html: &str| extract_article(html, link_base, opts.raw);
        let recover = |html: &str| {
            if opts.raw || format != PageFormat::Html {
                return None;
            }
            converter::structured::recover(html, final_url.as_url())
        };
        let js_shell = is_js_dependent(&html);
        let article = if opts.js {
            info!("--js flag set, requesting JS rendering");
            None
        } else if let Some(recovered) = recover(&html) {
            Some(recovered)
        } else if js_shell {
            warn!("JS-dependent page detected, trying JS rendering fallback");
            None
        } else {
            Some(extract(&html))
        };

        #[cfg(feature = "js-rendering")]
        let (mut html, mut article, mut decode_uncertain) = (html, article, decode_uncertain);

        if article
            .as_ref()
            .is_none_or(|a| !opts.raw && is_thin_extract(a))
        {
            if let Some(e) = &mut evidence {
                e.provenance.render_attempted = cfg!(feature = "js-rendering");
            }
            if article.is_some() {
                warn!(
                    js_rendering_enabled = cfg!(feature = "js-rendering"),
                    "extraction yielded too little content for the downloaded page"
                );
            }
            #[cfg(feature = "js-rendering")]
            match fetch_with_cdp(
                &final_url,
                opts.https_only,
                Arc::clone(&self.dns),
                &self.cancel,
            )
            .await
            {
                Ok(rendered) => {
                    info!("JS rendering succeeded via CDP");
                    html = x_page_content(final_url.as_url(), rendered)?;
                    if let Some(e) = &mut evidence {
                        e.provenance.rendered = true;
                    }
                    decode_uncertain = false;
                    article = recover(&html);
                }
                Err(e) if opts.js => return Err(FetchError::from(e)),
                Err(e) if article.is_some() => {
                    warn!(error = %e, "JS rendering fallback failed, using original extraction");
                }
                Err(e) => warn!(error = %e, "JS rendering failed, using original HTML"),
            }
            #[cfg(not(feature = "js-rendering"))]
            if article.is_none() {
                warn!(
                    "JS rendering unavailable (js-rendering feature not enabled), using original HTML"
                );
            }
        }
        let article = article.unwrap_or_else(|| extract(&html));

        debug!(url = %RedactedLogUrl(final_url.as_str()), bytes = html.len(), "page fetched");
        let endpoint = if opts.agent_search {
            agent_search::endpoint(&html, final_url.as_url())
        } else {
            None
        };
        let page = to_fetch_result(
            &article,
            endpoint.as_deref(),
            final_url.into_string(),
            decode_uncertain,
            format == PageFormat::Html,
        );
        if opts.pages.is_some() && !page.needs_open_access_copy() {
            return Err(FetchError::NotPdf);
        }
        Ok((
            page.attach(
                evidence,
                (format == PageFormat::Html).then_some(html.as_str()),
                js_shell,
            ),
            identity,
        ))
    }
}

#[derive(Clone)]
pub(crate) struct PageIdentity {
    pub(crate) final_url: url::Url,
    pub(crate) canonical: Option<url::Url>,
}

impl PageIdentity {
    fn new(final_url: &url::Url, html: Option<&str>) -> Self {
        let canonical = html.and_then(|html| {
            let doc = dom_query::Document::from(html);
            let base = doc
                .select("head base[href]")
                .attr("href")
                .and_then(|href| final_url.join(&href).ok());
            let base = base.as_ref().unwrap_or(final_url);
            let unanimous = |nodes: dom_query::Selection, attr: &str| {
                let mut targets = nodes.nodes().iter().map(|node| {
                    let value = node.attr(attr)?;
                    let value = value.trim();
                    if value.is_empty() {
                        None
                    } else {
                        base.join(value).ok()
                    }
                });
                let first = targets.next()??;
                (matches!(first.scheme(), "http" | "https")
                    && targets.all(|url| url.as_ref() == Some(&first)))
                .then_some(first)
            };
            let links = doc.select("head link[rel~=canonical i][href]");
            if links.exists() {
                return unanimous(links, "href");
            }
            unanimous(
                doc.select("head meta[property='og:url' i][content]"),
                "content",
            )
            .filter(|og_url| {
                og_url.origin() == final_url.origin() && og_url.path() == final_url.path()
            })
        });
        Self {
            final_url: final_url.clone(),
            canonical,
        }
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
                return Ok(article.html().to_string());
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
mod js_fallback_tests;

#[cfg(test)]
mod page_identity_tests {
    use super::PageIdentity;
    use url::Url;

    #[test]
    fn canonical_rel_matches_whole_ascii_whitespace_delimited_tokens() {
        let base = Url::parse("https://pages.example/start").unwrap();
        for sep in [' ', '\t', '\n', '\r', '\x0c', '\x0b', '\u{a0}', '-'] {
            for rel in [
                format!("alternate{sep}CANONICAL"),
                format!("canonical{sep}next"),
            ] {
                let head = format!("<link rel='{rel}' href='/article'>");
                let expected = sep
                    .is_ascii_whitespace()
                    .then(|| base.join("/article").unwrap());
                let canonical = |html: &str| PageIdentity::new(&base, Some(html)).canonical;
                assert_eq!(canonical(&head), expected, "{rel:?}");
                let repeated = format!("{head}<link rel='{rel}' href=' ./article '>");
                assert_eq!(canonical(&repeated), expected, "{rel:?}");
            }
        }
    }

    #[test]
    fn ambiguous_or_unusable_canonical_links_supply_no_identity_beyond_the_final_url() {
        let final_url = Url::parse("https://pages.example/article").unwrap();
        for head in [
            "<link rel='canonical' href='/one'><link rel='canonical' href='/two'>",
            "<link rel='canonical' href=' '>",
            "<link rel='canonical' href='mailto:editor@example.com'>",
            "<link rel='alternate' href='/one'>",
        ] {
            let identity = PageIdentity::new(&final_url, Some(head));
            assert_eq!(identity.final_url, final_url);
            assert_eq!(identity.canonical, None);
        }
    }

    #[test]
    fn og_url_identifies_a_page_without_canonical_when_only_the_query_differs() {
        let final_url = Url::parse("https://pages.example/repo?from=x").unwrap();
        let og = |content: &str| format!("<meta property='og:url' content='{content}'>");
        let bare = Url::parse("https://pages.example/repo").unwrap();
        let tagged = Url::parse("https://pages.example/repo?tab=readme").unwrap();
        for (head, expected) in [
            (og("https://pages.example/repo"), Some(&bare)),
            (og(" https://pages.example/repo?tab=readme "), Some(&tagged)),
            (og("https://pages.example/repo?from=x"), Some(&final_url)),
            (
                format!("<base href='/repo/'>{}", og("../repo")),
                Some(&bare),
            ),
            (
                format!("{0}{0}", og("https://pages.example/repo")),
                Some(&bare),
            ),
            (og("https://pages.example/"), None),
            (og("https://pages.example/repo/"), None),
            (og("http://pages.example/repo"), None),
            (og("https://www.pages.example/repo"), None),
            (og(" "), None),
            (og("ftp://pages.example/repo"), None),
            (
                format!(
                    "{}{}",
                    og("https://pages.example/repo"),
                    og("/repo?tab=readme")
                ),
                None,
            ),
            (
                "<meta name='og:url' content='https://pages.example/repo'>".into(),
                None,
            ),
            (String::new(), None),
        ] {
            let identity = PageIdentity::new(&final_url, Some(&format!("<head>{head}</head>")));
            assert_eq!(identity.canonical.as_ref(), expected, "{head}");
        }
    }

    #[test]
    fn a_canonical_link_decides_identity_without_consulting_og_url() {
        let final_url = Url::parse("https://pages.example/repo?from=x").unwrap();
        let og = "<meta property='og:url' content='https://pages.example/repo'>";
        for (canonical, expected) in [
            (
                "<link rel='canonical' href='/repo?from=x'>",
                Some(&final_url),
            ),
            (
                "<link rel='canonical' href='/one'><link rel='canonical' href='/two'>",
                None,
            ),
            ("<link rel='canonical' href=' '>", None),
        ] {
            for head in [format!("{canonical}{og}"), format!("{og}{canonical}")] {
                let identity = PageIdentity::new(&final_url, Some(&head));
                assert_eq!(identity.canonical.as_ref(), expected, "{head}");
            }
        }
    }
}
