use super::{ImageFormat, MAX_RESPONSE_BYTES, PageFormat};
use crate::classify::{Classification, Classify};
use crate::envelope::ErrorCode;
use std::io;
use std::time::Duration;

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
            Self::Status(429 | 503, _, Some(seconds)) => {
                ErrorCode::TempFailure.with_hint(format!("Retry after {seconds} seconds"))
            }
            Self::Status(code, _, _) => {
                let class = Classification::from_http_status(*code);
                let hint = match class.kind {
                    ErrorCode::UsageError if *code == 403 => {
                        "Access denied. Check the site's access policy or search the title for a public copy from the publisher or another signatory"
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
