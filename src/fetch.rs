mod agent_search;
mod cdp;
pub(crate) mod converter;
mod download;
mod extractor;
mod rendering_heuristics;
mod ssrf;

pub(crate) use cdp::BROWSER_CLOSE_TIMEOUT;
#[cfg(all(test, feature = "js-rendering"))]
pub(crate) use cdp::CDP_TIMEOUT;
use ssrf::ssrf_check;
pub(crate) use ssrf::{
    DnsResolver, EgressMode, RedactedLogUrl, SsrfResolver, TokioDnsResolver, detect_egress_mode,
};
#[cfg(test)]
pub(crate) use ssrf::{FailingDnsResolver, StaticDnsResolver};

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::watch;
use tracing::{debug, info, warn};

use crate::classify::Classification;
use crate::envelope::ErrorCode;

#[cfg(feature = "js-rendering")]
use cdp::fetch_with_cdp;
use converter::{FetchResult, plain_text_result, to_fetch_result};
pub(crate) use download::{DownloadedImage, ImageFormat};
use download::{DownloadedPage, PageFormat, download, download_image};
use extractor::{Extraction, extract_article, extract_raw};

use rendering_heuristics::{is_js_dependent, is_thin_extract};

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PageOptions {
    pub(crate) js: bool,
    pub(crate) raw: bool,
    pub(crate) agent_search: bool,
}

pub(crate) struct Fetcher {
    client: Client,
    dns: Arc<dyn DnsResolver>,
    egress: EgressMode,
    // why-not: a Notify loses a shutdown sent before a fetch subscribes; watch keeps the last value
    cancel: watch::Sender<bool>,
}

const MAX_RESPONSE_BYTES: usize = 10_000_000;

const FETCH_MAX_REDIRECTS: usize = 5;

#[derive(Debug, thiserror::Error)]
pub(crate) enum FetchError {
    #[error("invalid URL: must be HTTP(S)")]
    InvalidScheme,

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
    Status(u16),

    #[error("unsupported content type: {0} (expected text/HTML)")]
    UnsupportedContentType(String),

    #[error("response too large (>{} bytes)", MAX_RESPONSE_BYTES)]
    TooLarge,

    #[error("--output saves PNG, JPEG, GIF, or WebP only; response content type is {0}")]
    NotAnImage(DeclaredType),

    #[error("response body is not {0} data")]
    ImageSignatureMismatch(&'static str),

    #[error("--js does not apply to an image")]
    ImageWithJs,

    #[error("fetch timed out: {0}")]
    Timeout(String),

    #[error("browser not available: {0}")]
    BrowserNotFound(String),

    #[error("browser rendering failed: {0}")]
    BrowserFailed(String),
}

impl FetchError {
    pub(crate) fn no_response_within(budget: Duration) -> Self {
        Self::Timeout(format!("no response within {}s", budget.as_secs()))
    }
}

#[derive(Debug)]
pub(crate) enum DeclaredType {
    Missing,
    NotAscii,
    Media(String),
}

impl fmt::Display for DeclaredType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("missing"),
            Self::NotAscii => f.write_str("not valid ASCII"),
            Self::Media(mime) => f.write_str(mime),
        }
    }
}

impl FetchError {
    pub(crate) fn classify(&self) -> Classification {
        match self {
            Self::BrowserNotFound(_) => Classification::new(ErrorCode::UsageError),
            Self::InvalidScheme => Classification::new(ErrorCode::DataError)
                .with_hint("URL must use http:// or https://"),
            Self::InvalidUrl(_) => Classification::new(ErrorCode::DataError)
                .with_hint("URL must include scheme and host"),
            Self::InternalHost => Classification::new(ErrorCode::DataError)
                .with_hint("URL must point to an external host (private IPs are blocked)"),
            Self::UnsupportedContentType(mime) if ImageFormat::from_mime(mime).is_some() => {
                Classification::new(ErrorCode::DataError)
                    .with_hint("pass --output <path> (without --js) to save this image")
            }
            Self::UnsupportedContentType(_) => Classification::new(ErrorCode::DataError)
                .with_hint("URL must serve HTML or text content"),
            Self::NotAnImage(DeclaredType::Missing | DeclaredType::NotAscii) => {
                Classification::new(ErrorCode::DataError)
                    .with_hint("remove --output to fetch this URL as text")
            }
            Self::NotAnImage(DeclaredType::Media(mime))
                if PageFormat::from_content_type(mime).is_ok() =>
            {
                Classification::new(ErrorCode::DataError)
                    .with_hint("remove --output to fetch this URL as text")
            }
            Self::NotAnImage(_) => Classification::new(ErrorCode::DataError)
                .with_hint("scout fetches text, XML, and PNG, JPEG, GIF or WebP images only"),
            Self::ImageSignatureMismatch(_) => Classification::new(ErrorCode::DataError)
                .with_hint("the server sent content that does not match its Content-Type"),
            Self::ImageWithJs => Classification::new(ErrorCode::DataError)
                .with_hint("remove --js; an image is saved as the server sent it"),
            Self::RedirectMissingLocation => Classification::new(ErrorCode::DataError),
            Self::TooLarge => {
                Classification::new(ErrorCode::DataError).with_hint("fetch a smaller resource")
            }
            Self::TooManyRedirects(_) => Classification::new(ErrorCode::DataError)
                .with_hint("URL has too many redirects; check for a redirect loop"),
            Self::Status(code @ (401 | 403)) => Classification::from_http_status(*code)
                .with_hint("URL requires authentication that scout does not support"),
            Self::Status(code @ 404) => Classification::from_http_status(*code)
                .with_hint("Check that the URL is correct and the resource exists"),
            Self::Status(code) => Classification::from_http_status(*code),
            Self::Timeout(_) => Classification::timeout_retry(),
            Self::DnsResolution(_) => Classification::new(ErrorCode::TempFailure)
                .with_hint("Check the URL's domain name and your DNS resolver"),
            Self::Http(re) => Classification::from_reqwest(re),
            Self::BrowserFailed(_) => Classification::new(ErrorCode::IoError),
        }
    }
}

impl Fetcher {
    pub(crate) fn new(
        client: Client,
        dns: Arc<dyn DnsResolver>,
        egress: EgressMode,
        cancel: watch::Sender<bool>,
    ) -> Self {
        Self {
            client,
            dns,
            egress,
            cancel,
        }
    }

    pub(crate) fn cancel_handle(&self) -> watch::Sender<bool> {
        self.cancel.clone()
    }

    pub(crate) async fn image(&self, url: &str, js: bool) -> Result<DownloadedImage, FetchError> {
        let validated = ssrf_check(url, self.dns.as_ref(), &self.egress).await?;
        download_image(
            &self.client,
            &validated,
            self.dns.as_ref(),
            &self.egress,
            js,
        )
        .await
    }

    pub(crate) async fn page(
        &self,
        url: &str,
        opts: PageOptions,
    ) -> Result<FetchResult, FetchError> {
        #[cfg(not(feature = "js-rendering"))]
        if opts.js {
            return Err(FetchError::BrowserNotFound(
                "js-rendering feature required — rebuild with `--features js-rendering`".into(),
            ));
        }

        let egress = &self.egress;
        let validated = ssrf_check(url, self.dns.as_ref(), egress).await?;

        let DownloadedPage {
            url: final_url,
            text: html,
            decode_uncertain,
            format,
        } = download(
            &self.client,
            &validated,
            FETCH_MAX_REDIRECTS,
            self.dns.as_ref(),
            egress,
        )
        .await?;
        #[cfg(feature = "js-rendering")]
        let (mut html, mut decode_uncertain) = (html, decode_uncertain);

        if format == PageFormat::SourceText && !opts.js {
            return Ok(plain_text_result(
                &html,
                final_url.as_str().to_owned(),
                decode_uncertain,
            ));
        }
        let need_js = if opts.js {
            info!("--js flag set, requesting JS rendering");
            true
        } else if is_js_dependent(&html) {
            warn!("JS-dependent page detected, trying JS rendering fallback");
            true
        } else {
            false
        };

        if need_js {
            #[cfg(feature = "js-rendering")]
            {
                match fetch_with_cdp(&final_url, Arc::clone(&self.dns), &self.cancel).await {
                    Ok(js_html) => {
                        info!("JS rendering succeeded via CDP");
                        html = js_html;
                        decode_uncertain = false;
                    }
                    Err(e) if opts.js => {
                        return Err(FetchError::from(e));
                    }
                    Err(e) => {
                        warn!(error = %e, "JS rendering failed, using original HTML");
                    }
                }
            }
            #[cfg(not(feature = "js-rendering"))]
            {
                warn!(
                    "JS rendering unavailable (js-rendering feature not enabled), using original HTML"
                );
            }
        }

        let article = if opts.raw {
            extract_raw(&html)
        } else {
            extract_article(&html, final_url.as_str())
        };

        let need_thin_fallback =
            article.extraction != Extraction::RawRequested && !need_js && is_thin_extract(&article);
        #[cfg(feature = "js-rendering")]
        let article = if need_thin_fallback {
            warn!(url = %RedactedLogUrl(final_url.as_str()), "extraction yielded too little content, trying JS rendering fallback");
            match fetch_with_cdp(&final_url, Arc::clone(&self.dns), &self.cancel).await {
                Ok(js_html) => {
                    let re_extracted = extract_article(&js_html, final_url.as_str());
                    decode_uncertain = false;
                    if is_thin_extract(&re_extracted) {
                        debug!(url = %RedactedLogUrl(final_url.as_str()), "JS re-extraction still thin, returning best-effort result");
                    } else {
                        debug!(url = %RedactedLogUrl(final_url.as_str()), "JS rendering fallback succeeded (post-extraction)");
                    }
                    re_extracted
                }
                Err(e) => {
                    warn!(url = %RedactedLogUrl(final_url.as_str()), error = %e, "JS rendering fallback failed, using original extraction");
                    article
                }
            }
        } else {
            article
        };
        #[cfg(not(feature = "js-rendering"))]
        if need_thin_fallback {
            warn!(url = %RedactedLogUrl(final_url.as_str()), "extraction yielded too little content but JS rendering unavailable");
        }

        debug!(url = %RedactedLogUrl(final_url.as_str()), bytes = html.len(), "page fetched");
        let endpoint = if opts.agent_search {
            agent_search::endpoint(&html, final_url.as_url())
        } else {
            None
        };
        Ok(to_fetch_result(
            &article,
            endpoint.as_deref(),
            final_url.as_str().to_owned(),
            decode_uncertain,
        ))
    }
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
