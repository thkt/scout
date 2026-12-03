use reqwest::Response;
use reqwest::header::{CONTENT_TYPE, HeaderValue, LOCATION};
use tracing::{debug, warn};

use super::image_format::{ImageFormat, LONGEST_SIGNATURE_BYTES};
use super::ssrf::{RedactedLogUrl, ValidatedUrl, ssrf_check};
use super::{DeclaredType, FETCH_MAX_REDIRECTS, FetchError, Fetcher, MAX_RESPONSE_BYTES};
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

#[derive(Debug)]
pub(crate) struct DownloadedImage {
    pub(crate) url: String,
    pub(crate) format: ImageFormat,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Debug)]
pub(super) struct FinalResponse {
    url: ValidatedUrl,
    response: Response,
}

impl Fetcher {
    pub(super) async fn download(&self, url: &str) -> Result<FinalResponse, FetchError> {
        let url = ssrf_check(url, self.dns.as_ref(), &self.egress).await?;
        self.follow_redirects(url, FETCH_MAX_REDIRECTS).await
    }

    async fn follow_redirects(
        &self,
        mut current_url: ValidatedUrl,
        max_redirects: usize,
    ) -> Result<FinalResponse, FetchError> {
        for _hop in 0..=max_redirects {
            let response = self.client.get(current_url.as_str()).send().await?;

            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or(FetchError::RedirectMissingLocation)?;

                let next_url = current_url.join(location)?.to_string();

                let next_validated = ssrf_check(&next_url, self.dns.as_ref(), &self.egress).await?;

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
            return Ok(FinalResponse {
                url: current_url,
                response,
            });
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
}

impl FinalResponse {
    pub(super) async fn page(self) -> Result<DownloadedPage, FetchError> {
        let Self { url, response } = self;
        let mut charset = None;
        let mut format = PageFormat::Html;
        match response.headers().get(CONTENT_TYPE) {
            None => {
                debug!(url = %RedactedLogUrl(url.as_str()), "no Content-Type header, proceeding as text")
            }
            Some(ct) => match ct.to_str() {
                Ok(ct_str) => {
                    format = PageFormat::from_content_type(ct_str)?;
                    charset = extract_charset(ct_str);
                }
                Err(_) => {
                    warn!(url = %RedactedLogUrl(url.as_str()), "Content-Type header is not valid ASCII, proceeding as text")
                }
            },
        }

        let body = read_body_capped(response, MAX_RESPONSE_BYTES, || FetchError::TooLarge).await?;
        let decoded = decode_body(&body, charset.as_deref());
        Ok(DownloadedPage {
            url,
            text: decoded.text,
            decode_uncertain: decoded.uncertain,
            format,
        })
    }

    pub(super) async fn image(self, js: bool) -> Result<DownloadedImage, FetchError> {
        let Self { url, mut response } = self;
        let content_length = response.content_length();
        let header = response
            .headers()
            .get(CONTENT_TYPE)
            .map_or(Ok(""), HeaderValue::to_str)
            .map_err(|_| FetchError::NotAnImage(DeclaredType::NotAscii))?;
        let mime = essence(header);

        let mut head = Vec::new();
        let declared_format = ImageFormat::from_mime(mime);
        let format = if let Some(format) = declared_format {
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

        let bytes = read_rest_capped(response, head, content_length, MAX_RESPONSE_BYTES, || {
            FetchError::TooLarge
        })
        .await?;
        if declared_format.is_some() && ImageFormat::from_signature(&bytes) != declared_format {
            return Err(FetchError::ImageSignatureMismatch(format.mime()));
        }
        Ok(DownloadedImage {
            url: url.as_str().to_owned(),
            format,
            bytes,
        })
    }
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
