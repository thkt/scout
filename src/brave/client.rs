use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::{Client, Url};
use tracing::{info, warn};

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_body_capped, read_error_text};
use crate::classify::Classification;
use crate::clock::{Clock, SystemClock};
use crate::envelope::ErrorCode;
use crate::redacted::Redacted;
#[cfg(test)]
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::retry::{parse_retry_after, retry_with_rate_limit};
use crate::search::Lang;
use crate::secret_source::SecretLookupError;

use super::types::WebSearchResponse;
use crate::search::SearchResult;

const API_BASE: &str = "https://api.search.brave.com/res/v1/web/search";
pub(crate) const API_KEY_VAR: &str = "BRAVE_SEARCH_API_KEY";
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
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

impl From<reqwest::Error> for BraveError {
    fn from(e: reqwest::Error) -> Self {
        Self::Network(e.without_url())
    }
}

impl BraveError {
    pub(crate) fn classify(&self) -> Classification {
        match self {
            Self::CredentialLookup(_) => Classification::new(ErrorCode::IoError),
            Self::ApiKeyNotSet => Classification::new(ErrorCode::UsageError)
                .with_hint(
                "Set the BRAVE_SEARCH_API_KEY environment variable, or on macOS add it to the Keychain: security add-generic-password -s BRAVE_SEARCH_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => Classification::new(ErrorCode::UsageError).with_hint(
                "Verify BRAVE_SEARCH_API_KEY (env var, or the macOS Keychain item of that service name) at https://api-dashboard.search.brave.com/",
            ),
            Self::RateLimited { retry_after } => Classification::transient_retry().with_retry_after(*retry_after),
            Self::Server(code) | Self::Api { code, .. } => Classification::from_http_status(*code),
            Self::Network(re) => Classification::from_reqwest(re),
            Self::ParseJson(_) | Self::ResponseTooLarge => Classification::new(ErrorCode::Internal),
        }
    }
}

pub(crate) struct BraveClient {
    http: Client,
    api_key: Redacted,
    base_url: Url,
    max_retries: u32,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for BraveClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BraveClient")
            .field("base_url", &self.base_url.as_str())
            .field("max_retries", &self.max_retries)
            .field("api_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl BraveClient {
    pub(crate) fn from_secret(
        http: Client,
        max_retries: u32,
        api_key: Option<Redacted>,
    ) -> Result<Self, BraveError> {
        let api_key = api_key.ok_or(BraveError::ApiKeyNotSet)?;
        Ok(Self {
            http,
            api_key,
            base_url: api_base(),
            max_retries,
            clock: Arc::new(SystemClock),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_base_url(http: Client, base_url: &str) -> Self {
        Self {
            http,
            api_key: Redacted::new("test-key").expect("static literal is non-empty"),
            base_url: Url::parse(base_url).expect("test base URL must parse"),
            max_retries: DEFAULT_MAX_RETRIES,
            clock: Arc::new(SystemClock),
        }
    }

    #[cfg(test)]
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.base_url = Url::parse(base_url).expect("test base URL must parse");
        self
    }

    #[cfg(test)]
    pub(crate) fn at_base_url_enforcing_https(self, base_url: &str) -> Option<Self> {
        let client = self.at_base_url(base_url);
        (client.base_url.scheme() == "https").then_some(client)
    }

    pub(crate) fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    async fn send_request(&self, query: &str, lang: Lang) -> Result<WebSearchResponse, BraveError> {
        let url = build_url(&self.base_url, query, lang);
        let query_len = query.len();

        info!(query_len, "Brave search dispatching");
        let started = Instant::now();

        let response = self
            .http
            .get(url)
            .header("X-Subscription-Token", self.api_key.expose())
            .header("Accept", "application/json")
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;

        let response = classify_response(response, self.clock.as_ref()).await?;
        let bytes = read_body_capped(
            response,
            MAX_API_RESPONSE_BYTES,
            || BraveError::ResponseTooLarge,
            BraveError::from,
        )
        .await?;
        let parsed: WebSearchResponse = serde_json::from_slice(&bytes).inspect_err(|e| {
            warn!(query_len, error = %e, "Brave search response parse failed");
        })?;

        info!(
            query_len,
            result_count = parsed.web.as_ref().map_or_default(|w| w.results.len()),
            elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "Brave search complete"
        );
        Ok(parsed)
    }
}

fn api_base() -> Url {
    Url::parse(API_BASE).expect("API_BASE is a valid URL literal")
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

async fn classify_response(
    response: reqwest::Response,
    clock: &dyn Clock,
) -> Result<reqwest::Response, BraveError> {
    let status = response.status();
    let error = match status.as_u16() {
        200..=299 => return Ok(response),
        429 => {
            let retry_after = parse_retry_after(response.headers(), clock);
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
    };
    Err(error)
}

impl BraveClient {
    pub(crate) async fn search(
        &self,
        query: &str,
        lang: Lang,
    ) -> Result<Vec<SearchResult>, BraveError> {
        let response = retry_with_rate_limit(
            || self.send_request(query, lang),
            self.max_retries,
            BraveError::classify,
        )
        .await?;
        Ok(response.into_results())
    }
}

#[cfg(test)]
mod classify_tests;
#[cfg(test)]
mod constructor_tests;
#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod network_error_tests {
    use super::BraveError;
    use crate::test_support::connection_refused_error;

    #[tokio::test]
    async fn reqwest_conversion_drops_the_url_that_carries_the_search_query() {
        let Some(err) = connection_refused_error("brave::url_strip").await else {
            return;
        };
        let with_url = err.to_string();

        let converted = BraveError::from(err).to_string();

        assert!(
            with_url.contains("should-refuse"),
            "the fixture must start out carrying its URL, got: {with_url}"
        );
        assert!(
            !converted.contains("should-refuse"),
            "the converted error must not carry the URL, got: {converted}"
        );
    }
}
