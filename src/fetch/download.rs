use std::ops::Range;

use reqwest::Client;
use reqwest::header::{CONTENT_TYPE, HeaderValue, LOCATION};
use tracing::{debug, warn};

use super::ssrf::{DnsResolver, EgressMode, RedactedLogUrl, ValidatedUrl, ssrf_check};
use super::{DeclaredType, FETCH_MAX_REDIRECTS, FetchError, MAX_RESPONSE_BYTES};
use crate::body_limit::{read_body_capped, read_rest_capped};
use crate::charset::{Detection, detect};

#[derive(Debug)]
pub(super) struct DownloadedPage {
    pub(super) url: ValidatedUrl,
    pub(super) text: String,
    pub(super) decode_uncertain: bool,
    pub(super) format: PageFormat,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }

    fn from_signature(head: &[u8]) -> Option<Self> {
        match head.first()? {
            0x89 if head.starts_with(b"\x89PNG\r\n\x1a\n") => Some(Self::Png),
            0xff if head.starts_with(b"\xff\xd8\xff") => Some(Self::Jpeg),
            b'G' if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") => Some(Self::Gif),
            b'R' if head.starts_with(b"RIFF") && head.get(RIFF_FORM_TYPE) == Some(b"WEBP") => {
                Some(Self::Webp)
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct DownloadedImage {
    pub(crate) url: String,
    pub(crate) format: ImageFormat,
    pub(crate) bytes: Vec<u8>,
}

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

const RIFF_FORM_TYPE: Range<usize> = 8..12;
const LONGEST_SIGNATURE_BYTES: usize = RIFF_FORM_TYPE.end;

pub(super) async fn download_image(
    client: &Client,
    url: &ValidatedUrl,
    resolver: &dyn DnsResolver,
    mode: &EgressMode,
    js: bool,
) -> Result<DownloadedImage, FetchError> {
    let (url, mut response) =
        final_response(client, url, FETCH_MAX_REDIRECTS, resolver, mode).await?;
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
        while head.len() < LONGEST_SIGNATURE_BYTES {
            match response.chunk().await? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => break,
            }
        }
        ImageFormat::from_signature(&head).ok_or(FetchError::NotAnImage(declared))?
    };
    if js {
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
    if ImageFormat::from_signature(&bytes) != Some(format) {
        return Err(FetchError::ImageSignatureMismatch(format.mime()));
    }
    Ok(DownloadedImage {
        url: url.as_str().to_owned(),
        format,
        bytes,
    })
}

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
    enum State {
        Outside,
        Quoted,
        Escaped,
    }
    use State::{Escaped, Outside, Quoted};

    let (_, parameters) = content_type.split_once(';')?;
    let mut state = Outside;
    let separator = |ch| {
        state = match (&state, ch) {
            (Outside, ';') => return true,
            (Outside, '"') | (Escaped, _) => Quoted,
            (Quoted, '"') => Outside,
            (Quoted, '\\') => Escaped,
            _ => return false,
        };
        false
    };
    parameters.split(separator).find_map(|param| {
        let (name, value) = param.trim().split_once('=')?;
        let value = value.trim().trim_matches('"');
        (name.eq_ignore_ascii_case("charset") && !value.is_empty())
            .then(|| value.to_ascii_lowercase())
    })
}

struct DecodedBody {
    text: String,
    uncertain: bool,
}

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
#[cfg(test)]
mod image_format_tests;
