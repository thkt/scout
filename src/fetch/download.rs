use reqwest::Response;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue, LOCATION, ToStrError};
use tracing::{debug, warn};

use super::image_format::{ImageFormat, LONGEST_SIGNATURE_BYTES};
use super::ssrf::{RedactedLogUrl, ValidatedUrl, ssrf_check};
use super::{FETCH_MAX_REDIRECTS, FetchError, Fetcher, MAX_RESPONSE_BYTES, RejectedImageType};
use super::{PageIdentity, PageOptions};
use crate::body_limit::{read_body_capped, read_rest_capped};
use crate::charset::{decode_clean, detect};
use crate::retry::retry_hint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageFormat {
    Html,
    SourceText,
    Pdf,
}

impl PageFormat {
    pub(super) fn from_content_type(content_type: &str) -> Result<Self, &str> {
        let declared = essence(content_type);
        match declared.to_ascii_lowercase().as_str() {
            "" | "text/html" | "application/xhtml+xml" => Ok(Self::Html),
            "application/pdf" => Ok(Self::Pdf),
            mime if mime.starts_with("text/")
                || mime == "application/xml"
                || (mime.starts_with("application/") && mime.ends_with("+xml")) =>
            {
                Ok(Self::SourceText)
            }
            _ => Err(declared),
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
    pub(super) response: Response,
}

#[derive(Clone, Copy)]
pub(super) enum DownloadMode {
    Standard,
    HttpsOnly,
    Render,
}

impl Fetcher {
    async fn request(
        &self,
        url: &ValidatedUrl,
        mode: DownloadMode,
    ) -> reqwest::Result<reqwest::RequestBuilder> {
        let request = self.client().await?.get(url.as_url().clone());
        Ok(match mode {
            DownloadMode::Render => {
                request.header(ACCEPT, "text/html,application/xhtml+xml,*/*;q=0.8")
            }
            DownloadMode::Standard | DownloadMode::HttpsOnly => request,
        })
    }

    pub(super) async fn download(
        &self,
        url: &str,
        mode: DownloadMode,
    ) -> Result<FinalResponse, FetchError> {
        let url = ssrf_check(url, self.dns.as_ref(), &self.egress).await?;
        self.follow_redirects(url, FETCH_MAX_REDIRECTS, mode).await
    }

    pub(super) async fn download_once(
        &self,
        target: &str,
        mode: DownloadMode,
    ) -> Option<FinalResponse> {
        let url = ssrf_check(target, self.dns.as_ref(), &self.egress)
            .await
            .ok()?;
        let response = self.request(&url, mode).await.ok()?.send().await.ok()?;
        response
            .status()
            .is_success()
            .then_some(FinalResponse { url, response })
    }

    pub(crate) async fn page_identity(
        &self,
        url: &str,
        read_canonical: bool,
    ) -> Result<PageIdentity, FetchError> {
        let download = self.download(url, DownloadMode::HttpsOnly).await?;
        if !read_canonical {
            return Ok(PageIdentity::new(download.url.as_url(), None));
        }
        let mime = content_type(&download.response)
            .ok()
            .flatten()
            .unwrap_or_default();
        if PageFormat::from_content_type(mime) != Ok(PageFormat::Html) {
            return Ok(PageIdentity::new(download.url.as_url(), None));
        }
        let (url, format, body) = download.page().await?;
        Ok(body.identity(&url, format))
    }

    async fn follow_redirects(
        &self,
        mut current_url: ValidatedUrl,
        max_redirects: usize,
        mode: DownloadMode,
    ) -> Result<FinalResponse, FetchError> {
        let mut https_only = matches!(mode, DownloadMode::HttpsOnly);
        for hop in 0..=max_redirects {
            if https_only && current_url.as_url().scheme() != "https" {
                return Err(FetchError::HttpsRequired);
            }
            let mut response = self.request(&current_url, mode).await?.send().await?;
            if hop == 0
                && current_url.as_url().scheme() == "http"
                && response.status() == reqwest::StatusCode::INTERNAL_SERVER_ERROR
            {
                drop(response);
                let mut upgraded = current_url.as_url().clone();
                upgraded
                    .set_scheme("https")
                    .expect("HTTP can upgrade to HTTPS");
                current_url =
                    ssrf_check(upgraded.as_str(), self.dns.as_ref(), &self.egress).await?;
                https_only = true;
                response = self.request(&current_url, mode).await?.send().await?;
            }

            let status = response.status();
            if status.is_success() {
                return Ok(FinalResponse {
                    url: current_url,
                    response,
                });
            }
            if !status.is_redirection() {
                return Err(FetchError::Status(
                    status.as_u16(),
                    current_url.as_str().to_owned(),
                    retry_hint(&response),
                ));
            }

            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(FetchError::RedirectMissingLocation)?;

            let next_url = current_url.as_url().join(location)?;

            let next_validated =
                ssrf_check(next_url.as_str(), self.dns.as_ref(), &self.egress).await?;

            debug!(
                from = %RedactedLogUrl(current_url.as_str()),
                to = %RedactedLogUrl(next_validated.as_str()),
                "following redirect"
            );
            current_url = next_validated;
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
    pub(super) async fn page(self) -> Result<(ValidatedUrl, PageFormat, DecodedBody), FetchError> {
        self.page_with_options(PageOptions::default()).await
    }

    pub(super) async fn page_with_options(
        self,
        opts: PageOptions,
    ) -> Result<(ValidatedUrl, PageFormat, DecodedBody), FetchError> {
        let Self { url, response } = self;
        let header = match content_type(&response) {
            Ok(Some(header)) => header,
            Ok(None) => {
                debug!(url = %RedactedLogUrl(url.as_str()), "no Content-Type header, proceeding as text");
                ""
            }
            Err(_) => {
                warn!(url = %RedactedLogUrl(url.as_str()), "Content-Type header is not valid ASCII, proceeding as text");
                ""
            }
        };
        let format = PageFormat::from_content_type(header)
            .map_err(|mime| FetchError::UnsupportedContentType(mime.to_owned()))?;
        let charset = extract_charset(header);

        let decoded = if format == PageFormat::Pdf {
            let cap = 64_000_000;
            let body =
                read_body_capped(response, cap, || FetchError::PdfInputTooLarge(cap)).await?;
            pdf_text(&body, opts).await?
        } else if opts.pages.is_some() && !(opts.inspect_doi_html && format == PageFormat::Html) {
            return Err(FetchError::NotPdf);
        } else {
            let body =
                read_body_capped(response, MAX_RESPONSE_BYTES, || FetchError::TooLarge).await?;
            decode_body(body, charset.as_deref())
        };
        Ok((url, format, decoded))
    }

    pub(super) async fn image(self, js: bool) -> Result<DownloadedImage, FetchError> {
        let Self { url, mut response } = self;
        let content_length = response.content_length();
        let header = content_type(&response)
            .map_err(|_| FetchError::NotAnImage(RejectedImageType::NotAscii))?
            .unwrap_or_default();
        let mime = essence(header);

        let mut head = Vec::new();
        let declared_format = ImageFormat::from_mime(mime);
        let format = if let Some(format) = declared_format {
            format
        } else {
            let declared = if mime.is_empty() {
                RejectedImageType::Missing
            } else {
                RejectedImageType::Media(mime.to_owned())
            };
            if !mime.is_empty() && !mime.eq_ignore_ascii_case("application/octet-stream") {
                return Err(FetchError::NotAnImage(declared));
            }
            while head.len() < LONGEST_SIGNATURE_BYTES
                && let Some(chunk) = response.chunk().await?
            {
                head.extend_from_slice(&chunk);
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
            url: url.into_string(),
            format,
            bytes,
        })
    }
}

fn content_type(response: &Response) -> Result<Option<&str>, ToStrError> {
    response
        .headers()
        .get(CONTENT_TYPE)
        .map(HeaderValue::to_str)
        .transpose()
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

#[derive(Debug)]
pub(super) struct DecodedBody {
    pub(super) text: String,
    pub(super) uncertain: bool,
}

impl DecodedBody {
    pub(super) fn identity(&self, url: &ValidatedUrl, format: PageFormat) -> PageIdentity {
        let html = (format == PageFormat::Html && !self.uncertain).then_some(self.text.as_str());
        PageIdentity::new(url.as_url(), html)
    }
}

async fn pdf_text(bytes: &[u8], opts: PageOptions) -> Result<DecodedBody, FetchError> {
    use std::io::{Error, ErrorKind};
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, copy, sink};
    use tokio::process::Command;

    let mut cmd = Command::new("pdftotext");
    if let Some(range) = opts.pages {
        cmd.arg("-f")
            .arg(range.first.to_string())
            .arg("-l")
            .arg(range.last.to_string());
    }
    let mut child = cmd
        .args(["-enc", "UTF-8"])
        .args(opts.raw.then_some("-layout"))
        .args((!opts.evidence && opts.pages.is_none()).then_some("-nopgbrk"))
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .spawn()
        .map_err(FetchError::PdfTool)?;
    let mut stdin = child.stdin.take().expect("piped PDF input");
    let mut stdout = child
        .stdout
        .take()
        .expect("piped PDF output")
        .take(MAX_RESPONSE_BYTES as u64 + 1);
    let mut stderr = child.stderr.take().expect("piped PDF diagnostics");
    let mut diagnostics = Vec::new();
    let mut text = Vec::new();
    tokio::try_join!(
        async {
            (&mut stderr)
                .take(8192)
                .read_to_end(&mut diagnostics)
                .await
                .map_err(FetchError::PdfTool)?;
            copy(&mut stderr, &mut sink())
                .await
                .map_err(FetchError::PdfTool)?;
            Ok(())
        },
        async move {
            match stdin.write_all(bytes).await {
                Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
                written => written.map_err(FetchError::PdfTool),
            }
        },
        async {
            stdout
                .read_to_end(&mut text)
                .await
                .map_err(FetchError::PdfTool)?;
            if text.len() > MAX_RESPONSE_BYTES {
                return Err(FetchError::PdfTextTooLarge);
            }
            Ok(())
        }
    )?;
    let text = String::from_utf8(text).map_err(|error| {
        FetchError::PdfTool(Error::new(ErrorKind::InvalidData, error.utf8_error()))
    })?;
    let success = child.wait().await.map_err(FetchError::PdfTool)?.success();
    if !success
        && let Some(range) = opts.pages
        && String::from_utf8_lossy(&diagnostics)
            .lines()
            .any(|line| line.starts_with("Command Line Error: Wrong page range given:"))
    {
        return Err(FetchError::PdfStartOutOfRange(range.first));
    }
    if !success || text.trim().is_empty() {
        return Err(if pdftotext_disowns_poppler().await {
            FetchError::NotPopplerPdftotext
        } else {
            FetchError::UnreadablePdf
        });
    }
    Ok(DecodedBody {
        text,
        uncertain: false,
    })
}

async fn pdftotext_disowns_poppler() -> bool {
    use std::process::Stdio;
    use tokio::process::Command;

    Command::new("pdftotext")
        .arg("-v")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .is_ok_and(|version| {
            [version.stdout, version.stderr]
                .iter()
                .all(|stream| super::find_ascii_ci(stream, b"poppler").is_none())
        })
}

fn decode_body(mut bytes: Vec<u8>, charset: Option<&str>) -> DecodedBody {
    let label = charset.unwrap_or("utf-8");
    let labeled = encoding_rs::Encoding::for_label(label.as_bytes());
    let text = labeled
        .and_then(|encoding| decode_clean(encoding, &mut bytes))
        .or_else(|| {
            if labeled.is_some() {
                debug!(
                    charset = label,
                    "labeled decode produced replacement characters, trying detection"
                );
            } else {
                warn!(
                    charset = label,
                    "unknown charset label, trying detection then UTF-8"
                );
            }
            detect(&mut bytes)
        });
    let uncertain = text.is_none();
    let text = text.unwrap_or_else(|| {
        warn!(
            charset = label,
            "decode uncertain: returning best-effort lossy body (DECODE_UNCERTAIN)"
        );
        String::from_utf8_lossy(&bytes).into_owned()
    });
    DecodedBody { text, uncertain }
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
