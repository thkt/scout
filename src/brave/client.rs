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

use super::types::{SearchResult, WebSearchResponse};

const API_BASE: &str = "https://api.search.brave.com/res/v1/web/search";
/// Env var, and Keychain service on macOS, that holds the Brave API key.
pub(crate) const API_KEY_VAR: &str = "BRAVE_SEARCH_API_KEY";
/// Per-request cap on one Brave call. `pub(crate)` so the config invariant test
/// can assert `research_timeout` covers a search plus a page fetch, the way
/// `HTTP_TIMEOUT` and `CDP_TIMEOUT` are read for their own commands.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const BODY_SNIPPET_BYTES: usize = 200;

#[derive(Debug, thiserror::Error)]
pub(crate) enum BraveError {
    #[error("BRAVE_SEARCH_API_KEY not set. Get one at https://api-dashboard.search.brave.com/")]
    ApiKeyNotSet,

    #[error("API rate limit exceeded. Please retry later.")]
    RateLimited { retry_after: Option<u64> },

    #[error("Unauthorized: check your BRAVE_SEARCH_API_KEY")]
    Unauthorized,

    #[error("Brave API server error (HTTP {0})")]
    Server(u16),

    #[error("Failed to parse Brave API response: {0}")]
    ParseJson(#[from] serde_json::Error),

    #[error("Brave API response too large (>{} bytes)", MAX_API_RESPONSE_BYTES)]
    ResponseTooLarge,

    #[error("API error ({code}): {message}")]
    Api { code: u16, message: String },

    #[error("Network error: {0}")]
    Network(#[source] reqwest::Error),
}

/// Hand-written (not `#[from]`) so the conversion strips the request URL:
/// reqwest's `Display` appends `for url (…)` including the query string, and
/// Brave requests carry the user's search query as a parameter.
impl From<reqwest::Error> for BraveError {
    fn from(e: reqwest::Error) -> Self {
        Self::Network(e.without_url())
    }
}

impl BraveError {
    /// Returns `true` when the error is a transient infrastructure failure that callers
    /// may legitimately surface as a degraded result instead of propagating.
    ///
    /// The `Unknown` escape hatch does not degrade: a non-4xx/5xx `Api` code
    /// surfaces as an error rather than masking an unrecognized status as an
    /// empty result.
    pub(crate) fn is_degradable(&self) -> bool {
        self.classify().kind.is_retryable()
    }

    /// Map each variant to its priority-table [`Classification`].
    ///
    /// `Api` and `Server` delegate HTTP status mapping to the shared
    /// HTTP-status table, including its `Unknown` fallback.
    pub(crate) fn classify(&self) -> Classification {
        match self {
            // Priority 1: USAGE_ERROR / config
            Self::ApiKeyNotSet => Classification::new(ErrorCode::UsageError)
                .with_hint(
                "Set the BRAVE_SEARCH_API_KEY environment variable, or on macOS add it to the Keychain: security add-generic-password -s BRAVE_SEARCH_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => Classification::new(ErrorCode::UsageError).with_hint(
                "Verify BRAVE_SEARCH_API_KEY (env var, or the macOS Keychain item of that service name) at https://api-dashboard.search.brave.com/",
            ),
            // Priority 4: TEMP_FAILURE
            Self::RateLimited { retry_after } => Classification::transient_retry().with_retry_after(*retry_after),
            Self::Server(code) | Self::Api { code, .. } => Classification::from_http_status(*code),
            // Priority 4 (TIMEOUT or TEMP_FAILURE) or the retreat slot, by error kind
            Self::Network(re) => Classification::from_reqwest(re),
            // Priority 5: INTERNAL — schema drift and oversized payloads are terminal.
            Self::ParseJson(_) | Self::ResponseTooLarge => Classification::new(ErrorCode::Internal),
        }
    }
}

pub(crate) struct BraveClient {
    http: Client,
    api_key: Redacted,
    /// Parsed once when the client is built; every request starts from a
    /// clone of it.
    base_url: Url,
    max_retries: u32,
    /// Wall-clock source for Retry-After arithmetic. Set at construction and read on every retry; defaults to
    /// `SystemClock`. Mirrors `GitHubClient`'s injection seam.
    clock: Arc<dyn Clock>,
}

// Keep the key redacted when the client is logged.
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
    /// Builds the client from the key a [`crate::secret_source::SecretSource`]
    /// resolved for [`API_KEY_VAR`]; `None` means neither the env var nor the
    /// Keychain held one.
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

    /// Retargets the client at a test server, whatever its scheme.
    #[cfg(test)]
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.base_url = Url::parse(base_url).expect("test base URL must parse");
        self
    }

    /// Retargets the client like [`Self::at_base_url`], but returns `None`
    /// when the new base is not `https`.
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

        // Log latency at INFO without exposing the search query.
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

/// `API_BASE` parsed. The literal is an `https` URL, which
/// `constructor_tests::production_base_url_is_https` pins.
fn api_base() -> Url {
    Url::parse(API_BASE).expect("API_BASE is a valid URL literal")
}

fn build_url(base_url: &Url, query: &str, lang: Lang) -> Url {
    // Keep Brave defaults (safesearch=moderate, count=20); no caller exposes overrides.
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
            // Lossy UTF-8 conversion can increase the byte length.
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
