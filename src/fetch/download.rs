//! HTTP download with per-hop SSRF re-validation and charset-aware decoding.

use reqwest::Client;
use reqwest::header::{CONTENT_TYPE, HeaderValue, LOCATION};
use tracing::{debug, warn};

use super::ssrf::{DnsResolver, EgressMode, RedactedLogUrl, ValidatedUrl, ssrf_check};
use super::{DeclaredType, FETCH_MAX_REDIRECTS, FetchError, FetchOptions, MAX_RESPONSE_BYTES};
use crate::body_limit::{read_body_capped, read_rest_capped};
use crate::charset::{Detection, detect};

/// Decoded final response. Every redirect hop passed `ssrf_check`; `url` is
/// the base for relative links. Decoding uncertainty travels with the body.
#[derive(Debug)]
pub(super) struct DownloadedPage {
    pub(super) url: ValidatedUrl,
    pub(super) text: String,
    pub(super) decode_uncertain: bool,
    pub(super) format: PageFormat,
}

/// Missing or unreadable media types use the same extraction path as HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageFormat {
    Html,
    SourceText,
}

impl PageFormat {
    pub(super) fn from_content_type(content_type: &str) -> Result<Self, FetchError> {
        let declared = essence(content_type);
        match declared.to_ascii_lowercase().as_str() {
            "" | "text/html" | "application/xhtml+xml" => Ok(Self::Html),
            mime if mime.starts_with("text/")
                || mime == "application/xml"
                || (mime.starts_with("application/") && mime.ends_with("+xml")) =>
            {
                Ok(Self::SourceText)
            }
            _ => Err(FetchError::UnsupportedContentType(declared.to_owned())),
        }
    }
}

/// Raster formats `fetch --output` saves. SVG is markup that an image reader
/// does not rasterize, so `image/svg+xml` is not one of them.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageFormat {
    pub(super) fn from_mime(mime: &str) -> Option<Self> {
        match mime.to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/gif" => Some(Self::Gif),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }

    /// Canonical media type. Output uses this rather than the server's header
    /// text, so no response bytes reach the frontmatter through it.
    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }

    /// The format whose signature `head` starts with. No two signatures share
    /// a first byte, so at most one format matches.
    fn from_signature(head: &[u8]) -> Option<Self> {
        [Self::Png, Self::Jpeg, Self::Gif, Self::Webp]
            .into_iter()
            .find(|format| format.matches_signature(head))
    }

    /// Whether `body` starts with this format's file signature.
    fn matches_signature(self, body: &[u8]) -> bool {
        match self {
            Self::Png => body.starts_with(b"\x89PNG\r\n\x1a\n"),
            Self::Jpeg => body.starts_with(b"\xff\xd8\xff"),
            Self::Gif => body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a"),
            // RIFF container: bytes 4..8 hold the chunk size.
            Self::Webp => body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP"),
        }
    }
}

/// Image bytes exactly as the final response sent them, with the URL they
/// came from. Every redirect hop passed `ssrf_check`, and the body starts with
/// `format`'s signature.
#[derive(Debug)]
pub(crate) struct DownloadedImage {
    pub(crate) url: String,
    pub(crate) format: ImageFormat,
    pub(crate) bytes: Vec<u8>,
}

/// Requires a client with [`reqwest::redirect::Policy::none()`]: automatic
/// redirects would bypass per-hop SSRF validation (ADR-0001). The starting URL
/// must also be validated. Production clients supply scout's User-Agent.
pub(super) async fn download(
    client: &Client,
    url: &ValidatedUrl,
    max_redirects: usize,
    resolver: &dyn DnsResolver,
    mode: &EgressMode,
) -> Result<DownloadedPage, FetchError> {
    let (current_url, response) =
        final_response(client, url, max_redirects, resolver, mode).await?;

    let mut charset = None;
    let mut format = PageFormat::Html;
    match response.headers().get(CONTENT_TYPE) {
        None => {
            debug!(url = %RedactedLogUrl(current_url.as_str()), "no Content-Type header, proceeding as text")
        }
        Some(ct) => match ct.to_str() {
            Ok(ct_str) => {
                format = PageFormat::from_content_type(ct_str)?;
                charset = extract_charset(ct_str);
            }
            Err(_) => {
                warn!(url = %RedactedLogUrl(current_url.as_str()), "Content-Type header is not valid ASCII, proceeding as text")
            }
        },
    }

    let body = read_body_capped(
        response,
        MAX_RESPONSE_BYTES,
        || FetchError::TooLarge,
        FetchError::from,
    )
    .await?;
    let decoded = decode_body(&body, charset.as_deref());
    Ok(DownloadedPage {
        url: current_url,
        text: decoded.text,
        decode_uncertain: decoded.uncertain,
        format,
    })
}

/// Longest of the four signatures: WebP's `RIFF`, a 4-byte size, then `WEBP`.
const SIGNATURE_PREFIX_BYTES: usize = 12;

/// A declared image needs no body read before rejecting `--js`. With a missing
/// or octet-stream media type, read through the chunk containing the longest
/// signature first. Keep the entire chunk for the body's size check and output.
pub(super) async fn download_image(
    client: &Client,
    url: &ValidatedUrl,
    resolver: &dyn DnsResolver,
    opts: &FetchOptions,
) -> Result<DownloadedImage, FetchError> {
    let (url, mut response) =
        final_response(client, url, FETCH_MAX_REDIRECTS, resolver, &opts.egress).await?;
    let content_length = response.content_length();
    let header = response
        .headers()
        .get(CONTENT_TYPE)
        .map_or(Ok(""), HeaderValue::to_str)
        .map_err(|_| FetchError::NotAnImage(DeclaredType::NotAscii))?;
    let mime = essence(header);

    let mut head = Vec::new();
    let format = if let Some(format) = ImageFormat::from_mime(mime) {
        format
    } else {
        let declared = if mime.is_empty() {
            DeclaredType::Missing
        } else {
            DeclaredType::Media(mime.to_owned())
        };
        if !mime.is_empty() && !mime.eq_ignore_ascii_case("application/octet-stream") {
            return Err(FetchError::NotAnImage(declared));
        }
        while head.len() < SIGNATURE_PREFIX_BYTES {
            match response.chunk().await? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => break,
            }
        }
        ImageFormat::from_signature(&head).ok_or(FetchError::NotAnImage(declared))?
    };
    if opts.js {
        return Err(FetchError::ImageWithJs);
    }

    let bytes = read_rest_capped(
        response,
        head,
        content_length,
        MAX_RESPONSE_BYTES,
        || FetchError::TooLarge,
        FetchError::from,
    )
    .await?;
    if !format.matches_signature(&bytes) {
        return Err(FetchError::ImageSignatureMismatch(format.mime()));
    }
    Ok(DownloadedImage {
        url: url.as_str().to_owned(),
        format,
        bytes,
    })
}

/// Follow redirects to the first non-redirect response, re-running
/// `ssrf_check` on every hop, and require a success status.
async fn final_response(
    client: &Client,
    url: &ValidatedUrl,
    max_redirects: usize,
    resolver: &dyn DnsResolver,
    mode: &EgressMode,
) -> Result<(ValidatedUrl, reqwest::Response), FetchError> {
    let mut current_url = url.clone();

    for _hop in 0..=max_redirects {
        let response = client.get(current_url.as_str()).send().await?;

        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(FetchError::RedirectMissingLocation)?;

            let next_url = current_url.join(location)?.to_string();

            let next_validated = ssrf_check(&next_url, resolver, mode).await?;

            debug!(
                from = %RedactedLogUrl(current_url.as_str()),
                to = %RedactedLogUrl(next_validated.as_str()),
                "following redirect"
            );
            current_url = next_validated;
            continue;
        }

        let status = response.status();
        if !status.is_success() {
            return Err(FetchError::Status(status.as_u16()));
        }
        return Ok((current_url, response));
    }

    // Redirect cap breaches are terminal DataError: retrying a loop or incorrect
    // URL does not fix it. Log the chain length for diagnosis.
    let chain_length = max_redirects + 1;
    warn!(
        redirect_chain_length = chain_length,
        max_redirects,
        final_url = %RedactedLogUrl(current_url.as_str()),
        "redirect cap exceeded"
    );
    Err(FetchError::TooManyRedirects(max_redirects))
}

fn extract_charset(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|param| {
        let param = param.trim();
        let lower = param.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("charset=") {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
        None
    })
}

/// Outcome of decoding a response body. `uncertain` is true when neither the
/// server-labeled encoding nor reliability-gated detection produced a clean
/// decode, so `text` is a best-effort lossy rendering the caller surfaces via
/// `DegradedReason::DecodeUncertain`. The body is still returned at
/// exit 0; the AI caller decides whether to trust it.
struct DecodedBody {
    text: String,
    uncertain: bool,
}

/// Decode a response body label-first, recovering mislabeled multi-byte content
/// via chardetng before giving up. Detection-recovered text is
/// returned as trusted, not uncertain.
fn decode_body(bytes: &[u8], charset: Option<&str>) -> DecodedBody {
    let label = charset.unwrap_or("utf-8");
    match encoding_rs::Encoding::for_label(label.as_bytes()) {
        Some(encoding) => {
            let (decoded, _, had_errors) = encoding.decode(bytes);
            if !had_errors {
                return DecodedBody {
                    text: decoded.into_owned(),
                    uncertain: false,
                };
            }
            debug!(
                charset = label,
                "labeled decode produced replacement characters, trying detection"
            );
        }
        None => warn!(
            charset = label,
            "unknown charset label, trying detection then UTF-8"
        ),
    }

    if let Detection::Decoded(_, text) = detect(bytes) {
        return DecodedBody {
            text,
            uncertain: false,
        };
    }

    warn!(
        charset = label,
        "decode uncertain: returning best-effort lossy body (DECODE_UNCERTAIN)"
    );
    DecodedBody {
        text: String::from_utf8_lossy(bytes).into_owned(),
        uncertain: true,
    }
}

/// Media type without parameters, in the header's own spelling.
fn essence(content_type: &str) -> &str {
    content_type
        .split_once(';')
        .map_or(content_type, |(mime, _params)| mime)
        .trim()
}

#[cfg(test)]
mod charset_tests;
#[cfg(test)]
mod content_type_tests;
#[cfg(test)]
mod download_tests;
