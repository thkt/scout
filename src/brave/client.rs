use std::time::Instant;

use tracing::{info, warn};

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_error_text, read_json_capped};
use crate::classify::{Classification, Classify};
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::retry::parse_retry_after;
use crate::search::{Lang, SearchClient, SearchResult};

use super::types::WebSearchResponse;

pub(crate) const API_BASE: &str = "https://api.search.brave.com/res/v1/web/search";
pub(crate) const API_KEY_VAR: &str = "BRAVE_SEARCH_API_KEY";
const BODY_SNIPPET_BYTES: usize = 200;

#[derive(Debug, thiserror::Error)]
pub(crate) enum BraveError {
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
            Self::ApiKeyNotSet => Classification::from(ErrorCode::UsageError)
                .with_hint(
                "Set the BRAVE_SEARCH_API_KEY environment variable, or on macOS add it to the Keychain: security add-generic-password -s BRAVE_SEARCH_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => Classification::from(ErrorCode::UsageError).with_hint(
                "Verify BRAVE_SEARCH_API_KEY (env var, or the macOS Keychain item of that service name) at https://api-dashboard.search.brave.com/",
            ),
            Self::RateLimited { retry_after } => Classification::rate_limited(*retry_after),
            Self::Server(code) | Self::Api { code, .. } => Classification::from_http_status(*code),
            Self::Network(re) => Classification::from_reqwest(re),
            Self::ParseJson(_) | Self::ResponseTooLarge => Classification::from(ErrorCode::Internal),
        }
    }
}

impl SearchClient {
    pub(crate) async fn search_brave(
        &self,
        query: &str,
        lang: Lang,
    ) -> Result<Vec<SearchResult>, BraveError> {
        let query_len = query.len();
        self.retry
            .run(async || {
                info!(query_len, "Brave search dispatching");
                let started = Instant::now();

                let response = self.brave_request(query, lang).send().await?;
                let response = classify_response(response, self.retry.clock).await?;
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
    fn brave_request(&self, query: &str, lang: Lang) -> reqwest::RequestBuilder {
        let lang = match lang {
            Lang::Ja => Some(("search_lang", "ja")),
            Lang::En => Some(("search_lang", "en")),
            Lang::Auto => None,
        };
        self.request([("q", query)].into_iter().chain(lang))
    }
}

async fn classify_response(
    response: reqwest::Response,
    clock: Clock,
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

#[cfg(test)]
mod http_tests;
