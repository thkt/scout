use std::fmt;
use std::time::Instant;

use reqwest::{Client, Url};
use tracing::{info, warn};

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_error_text, read_json_capped};
use crate::classify::{Classification, Classify};
use crate::envelope::ErrorCode;
use crate::redacted::Redacted;
use crate::retry::RetryPolicy;
use crate::search::{Lang, REQUEST_TIMEOUT, SearchResult};
use crate::secret_source::SecretLookupError;

use super::types::WebSearchResponse;

const API_BASE: &str = "https://api.search.brave.com/res/v1/web/search";
const BODY_SNIPPET_BYTES: usize = 200;

#[derive(Debug, thiserror::Error)]
pub(crate) enum BraveError {
    #[error(transparent)]
    CredentialLookup(#[from] SecretLookupError),
    #[error("BRAVE_SEARCH_API_KEY not set. Get one at https://api-dashboard.search.brave.com/")]
    ApiKeyNotSet,

    #[error("Brave API rate limit exceeded. Please retry later.")]
    RateLimited { retry_after: Option<u64> },

    #[error("Brave unauthorized: check your BRAVE_SEARCH_API_KEY")]
    Unauthorized,

    #[error("Brave API server error (HTTP {0})")]
    Server(u16),

    #[error("Failed to parse Brave API response: {0}")]
    ParseJson(#[from] serde_json::Error),

    #[error("Brave API response too large (>{} bytes)", MAX_API_RESPONSE_BYTES)]
    ResponseTooLarge,

    #[error("Brave API error ({code}): {message}")]
    Api { code: u16, message: String },

    #[error("Brave network error: {0}")]
    Network(#[source] reqwest::Error),
}

crate::redacted::redact_request_url!(BraveError);

impl Classify for BraveError {
    fn classify(&self) -> Classification {
        match self {
            Self::CredentialLookup(_) => ErrorCode::IoError.into(),
            Self::ApiKeyNotSet => ErrorCode::UsageError.with_hint(
                "Set the BRAVE_SEARCH_API_KEY environment variable, or on macOS add it to the Keychain: security add-generic-password -s BRAVE_SEARCH_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => ErrorCode::UsageError.with_hint(
                "Verify BRAVE_SEARCH_API_KEY (env var, or the macOS Keychain item of that service name) at https://api-dashboard.search.brave.com/",
            ),
            Self::RateLimited { retry_after } => Classification::rate_limited(*retry_after),
            Self::Server(code) | Self::Api { code, .. } => Classification::from_http_status(*code),
            Self::Network(re) => Classification::from_reqwest(re),
            Self::ParseJson(_) | Self::ResponseTooLarge => ErrorCode::Internal.into(),
        }
    }
}

pub(crate) struct BraveClient {
    http: Client,
    api_key: Redacted,
    base_url: Url,
    retry: RetryPolicy,
}

impl fmt::Debug for BraveClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BraveClient")
            .field("base_url", &self.base_url.as_str())
            .field("max_retries", &self.retry.max_retries)
            .field("api_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl BraveClient {
    pub(crate) fn new(http: Client, api_key: Redacted, retry: RetryPolicy) -> Self {
        Self {
            http,
            api_key,
            base_url: Url::parse(API_BASE).expect("API_BASE is a valid URL literal"),
            retry,
        }
    }

    #[cfg(test)]
    crate::test_support::fixture_endpoint!(base_url, "test base URL must parse");

    pub(crate) async fn search(
        &self,
        query: &str,
        lang: Lang,
    ) -> Result<Vec<SearchResult>, BraveError> {
        let query_len = query.len();
        self.retry
            .run(async || {
                info!(query_len, "Brave search dispatching");
                let started = Instant::now();

                let response = self
                    .http
                    .get(build_url(&self.base_url, query, lang))
                    .header("X-Subscription-Token", self.api_key.expose())
                    .header("Accept", "application/json")
                    .timeout(REQUEST_TIMEOUT)
                    .send()
                    .await?;

                if !response.status().is_success() {
                    return Err(response_error(response, self.retry).await);
                }
                let parsed: WebSearchResponse = read_json_capped(
                    response,
                    MAX_API_RESPONSE_BYTES,
                    || BraveError::ResponseTooLarge,
                    |e| {
                        warn!(query_len, error = %e, "Brave search response parse failed");
                        BraveError::ParseJson(e)
                    },
                )
                .await?;

                info!(
                    query_len,
                    result_count = parsed.web.as_ref().map_or_default(|w| w.results.len()),
                    elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    "Brave search complete"
                );
                Ok(parsed.into_results())
            })
            .await
    }
}

fn build_url(base_url: &Url, query: &str, lang: Lang) -> Url {
    let mut url = base_url.clone();
    url.query_pairs_mut().append_pair("q", query);
    let code = match lang {
        Lang::Ja => "ja",
        Lang::En => "en",
        Lang::Auto => return url,
    };
    url.query_pairs_mut().append_pair("search_lang", code);
    url
}

async fn response_error(response: reqwest::Response, retry: RetryPolicy) -> BraveError {
    let status = response.status();
    match status.as_u16() {
        429 => {
            let retry_after = retry.retry_after(response.headers());
            warn!(retry_after_secs = retry_after, "Brave API rate limited");
            BraveError::RateLimited { retry_after }
        }
        401 | 403 => {
            warn!(status = %status, "Brave API unauthorized");
            BraveError::Unauthorized
        }
        code @ 500..=599 => {
            warn!(status = %status, "Brave API server error");
            BraveError::Server(code)
        }
        code => {
            let mut message = read_error_text(response).await.unwrap_or_else(|e| {
                warn!(status = %status, error = %e, "Brave API error; body unreadable");
                "(body unreadable)".to_owned()
            });
            message.truncate(message.floor_char_boundary(BODY_SNIPPET_BYTES));
            warn!(status = %status, "Brave API error");
            BraveError::Api { code, message }
        }
    }
}

#[cfg(test)]
mod http_tests;
