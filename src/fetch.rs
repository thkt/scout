//! Web page fetching with SSRF defense-in-depth.
//!
//! URL validation → DNS pre-check → download → post-redirect recheck → content extraction.

mod agent_search;
mod cdp;
pub(crate) mod converter;
mod download;
mod extractor;
mod rendering_heuristics;
mod ssrf;

/// Test-only re-export for the `tools::config` timeout invariant.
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

/// Per-request options for [`Fetcher::page`] that control rendering and output.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PageOptions {
    /// Force JS rendering via CDP (skip auto-detection). Requires `js-rendering` feature.
    pub(crate) js: bool,
    /// Skip Readability extraction; return full HTML converted to Markdown.
    pub(crate) raw: bool,
    pub(crate) agent_search: bool,
}

/// The process-wide fetch dependencies: the redirect-free client, the DNS
/// resolver the SSRF pre-check consults, the egress mode, and the shutdown
/// flag CDP watches. Built once by `ScoutBuilder::build`.
pub(crate) struct Fetcher {
    /// HTTP client with redirect following disabled; redirects are followed
    /// manually with a per-hop SSRF check.
    client: Client,
    /// Consulted by the SSRF pre-check only. The connect-time guard is part of
    /// `client` and resolves separately.
    dns: Arc<dyn DnsResolver>,
    /// `Direct` runs scout's DNS pre-check and dials the host directly;
    /// `Proxied` skips the pre-check and routes via the HTTP proxy that
    /// `client` was built with (which resolves and dials instead).
    egress: EgressMode,
    /// Sticky shutdown flag delivered even to fetches queued after SIGINT/SIGTERM.
    /// Each CDP invocation subscribes afresh; a Notify would lose earlier wakeups.
    cancel: watch::Sender<bool>,
}

const MAX_RESPONSE_BYTES: usize = 10_000_000;

/// Manual redirect hop limit; every hop repeats the SSRF check.
/// The service clients use their own independent reqwest redirect policy.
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

    /// `--output` met a response outside the four raster types. The payload is
    /// what the response's Content-Type header said.
    #[error("--output saves PNG, JPEG, GIF, or WebP only; response content type is {0}")]
    NotAnImage(DeclaredType),

    /// The body does not start with the signature of the declared media type.
    #[error("response body is not {0} data")]
    ImageSignatureMismatch(&'static str),

    #[error("--js does not apply to an image")]
    ImageWithJs,

    /// Payload names the operation and budget without repeating this error prefix.
    /// `proxy_response_slower_than_fetch_timeout_exits_124_timeout` and
    /// `source_fetch_timeout_states_the_timeout_once` cover the fetch and research call sites.
    #[error("fetch timed out: {0}")]
    Timeout(String),

    #[error("browser not available: {0}")]
    BrowserNotFound(String),

    #[error("browser rendering failed: {0}")]
    BrowserFailed(String),
}

impl FetchError {
    /// The `Timeout` a caller reports when a fetch gave no response within
    /// `budget`.
    pub(crate) fn no_response_within(budget: Duration) -> Self {
        Self::Timeout(format!("no response within {}s", budget.as_secs()))
    }
}

/// What a response's Content-Type header said about its media type.
#[derive(Debug)]
pub(crate) enum DeclaredType {
    /// No header, or one whose media type is empty.
    Missing,
    /// A header whose value is not ASCII, so its media type cannot be read.
    NotAscii,
    /// The media type without parameters, in the header's own spelling.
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
    /// Map variants to the classification priority table.
    /// Specific status hints must precede the generic `Status` delegation.
    pub(crate) fn classify(&self) -> Classification {
        match self {
            // Priority 1: USAGE_ERROR
            Self::BrowserNotFound(_) => Classification::new(ErrorCode::UsageError),
            // Priority 2: DATA_ERROR (non-Status variants)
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
            // Without a readable media type the text fetch takes the HTML path,
            // so dropping `--output` lets the fetch succeed.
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
            // The text fetch rejects this type too, so dropping `--output`
            // would only repeat the failure.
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
            // Redirect loops and caller URL mistakes are terminal DataError.
            Self::TooManyRedirects(_) => Classification::new(ErrorCode::DataError)
                .with_hint("URL has too many redirects; check for a redirect loop"),
            // Specific status arms add fetch hints; classification stays in the shared HTTP-status table.
            Self::Status(code @ (401 | 403)) => Classification::from_http_status(*code)
                .with_hint("URL requires authentication that scout does not support"),
            Self::Status(code @ 404) => Classification::from_http_status(*code)
                .with_hint("Check that the URL is correct and the resource exists"),
            Self::Status(code) => Classification::from_http_status(*code),
            // Priority 4: TIMEOUT (transport timeout — long-backoff retry advised)
            Self::Timeout(_) => Classification::timeout_retry(),
            // Priority 4: TEMP_FAILURE (non-Status variants)
            Self::DnsResolution(_) => Classification::new(ErrorCode::TempFailure)
                .with_hint("Check the URL's domain name and your DNS resolver"),
            // Priority 4 (TIMEOUT or TEMP_FAILURE) or the retreat slot, by error kind
            Self::Http(re) => Classification::from_reqwest(re),
            // Priority 5 sibling: IO_ERROR — external tool failure (browser)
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

    /// Share the shutdown flag with the interrupt handler.
    pub(crate) fn cancel_handle(&self) -> watch::Sender<bool> {
        self.cancel.clone()
    }

    /// Download `url` as one of the four raster types without decoding the body.
    /// SSRF validation and redirect handling are the ones [`Fetcher::page`] uses.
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

        // SECURITY: Defense in depth. `ssrf_check` is a pre-flight that
        // resolves the host and blocks private IPs, but reqwest re-resolves at
        // connect time, leaving a DNS-rebind TOCTOU gap. The `client` is
        // built with `SsrfResolver` (ClientBuilder::dns_resolver), which re-applies
        // the private-IP block to the addresses reqwest actually dials and closes
        // that gap.
        //
        // The returned `ValidatedUrl` is the only constructor for SSRF-checked URLs;
        // `download` requires `&ValidatedUrl` so the redirect loop cannot bypass it.
        // `self.egress` selects the mode: `Direct` runs the DNS pre-check because
        // scout resolves and dials the host itself; `Proxied` skips the pre-check
        // (the proxy resolves and dials) while `ssrf_check` still rejects literal
        // private/loopback hosts. `download` re-checks every redirect hop under the
        // same mode.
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
        // CDP replaces the decoded body and clears its original decoding uncertainty.
        #[cfg(feature = "js-rendering")]
        let (mut html, mut decode_uncertain) = (html, decode_uncertain);

        // An explicit --js still requests browser output. Otherwise accepted non-HTML
        // text is source content, even when it contains HTML-looking bytes.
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
                    // CDP re-decoded the page from its own response handling, so the
                    // original label/detection uncertainty no longer applies.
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

/// Byte offset of the first case-insensitive (ASCII) match of `needle` in `haystack`,
/// or `None`. Offsets index into the original bytes, so slicing the source `&str` at
/// the returned position stays on a char boundary (`needle` is ASCII).
fn find_ascii_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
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
