use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::json;

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_body_capped};
use crate::classify::Classification;
use crate::clock::{Clock, SystemClock};
use crate::envelope::ErrorCode;
use crate::redacted::Redacted;
use crate::retry::{parse_retry_after, retry_with_rate_limit};
use crate::search::Lang;
use crate::search::{SearchResult, is_search_url_line};
use crate::secret_source::SecretLookupError;

const SEARCH_URL: &str = "https://api.parallel.ai/v1/search";

#[derive(Debug, thiserror::Error)]
pub(crate) enum ParallelError {
    #[error(transparent)]
    CredentialLookup(#[from] SecretLookupError),
    #[error("PARALLEL_API_KEY not set. Get one at https://platform.parallel.ai/")]
    ApiKeyNotSet,
    #[error("Parallel API unauthorized: check your PARALLEL_API_KEY")]
    Unauthorized,
    #[error("Parallel API rate limit exceeded")]
    RateLimited { retry_after: Option<u64> },
    #[error("Parallel API error (HTTP {0})")]
    Http(u16),
    #[error("Parallel search network error: {0}")]
    Network(#[source] reqwest::Error),
    #[error("Parallel API response too large (>{MAX_API_RESPONSE_BYTES} bytes)")]
    ResponseTooLarge,
    #[error("Failed to parse Parallel API response: {0}")]
    ParseJson(#[from] serde_json::Error),
}

impl From<reqwest::Error> for ParallelError {
    fn from(error: reqwest::Error) -> Self {
        Self::Network(error.without_url())
    }
}

impl ParallelError {
    pub(crate) fn classify(&self) -> Classification {
        match self {
            Self::CredentialLookup(_) => Classification::new(ErrorCode::IoError),
            Self::ApiKeyNotSet => Classification::new(ErrorCode::UsageError).with_hint(
                "Set PARALLEL_API_KEY, or on macOS add it to the Keychain: security add-generic-password -s PARALLEL_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => Classification::new(ErrorCode::UsageError).with_hint(
                "Verify PARALLEL_API_KEY (environment variable or macOS Keychain item) at https://platform.parallel.ai/",
            ),
            Self::RateLimited { retry_after } => Classification::transient_retry().with_retry_after(*retry_after),
            Self::Http(status) => Classification::from_http_status(*status),
            Self::Network(error) => Classification::from_reqwest(error),
            Self::ResponseTooLarge | Self::ParseJson(_) => Classification::new(ErrorCode::Internal),
        }
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    results: Vec<WebResult>,
}

#[derive(Deserialize)]
struct WebResult {
    url: String,
    title: Option<String>,
    excerpts: Vec<String>,
}

pub(crate) struct ParallelClient {
    http: Client,
    api_key: Redacted,
    endpoint: Url,
    max_retries: u32,
    clock: Arc<dyn Clock>,
}

impl ParallelClient {
    pub(crate) fn from_secret(
        http: Client,
        max_retries: u32,
        api_key: Option<Redacted>,
    ) -> Result<Self, ParallelError> {
        Ok(Self {
            http,
            api_key: api_key.ok_or(ParallelError::ApiKeyNotSet)?,
            endpoint: Url::parse(SEARCH_URL).expect("valid Parallel Search URL"),
            max_retries,
            clock: Arc::new(SystemClock),
        })
    }

    pub(crate) fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(test)]
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.endpoint = Url::parse(base_url).expect("valid mock search URL");
        self
    }

    pub(crate) async fn search(
        &self,
        query: &str,
        lang: Lang,
    ) -> Result<Vec<SearchResult>, ParallelError> {
        let mut payload = json!({ "mode": "fast", "search_queries": [query] });
        match lang {
            Lang::Ja => payload["objective"] = "Prefer sources written in Japanese.".into(),
            Lang::En => payload["objective"] = "Prefer sources written in English.".into(),
            Lang::Auto => {}
        }
        let body = payload.to_string();
        let response = retry_with_rate_limit(
            || self.send_request(&body),
            self.max_retries,
            ParallelError::classify,
        )
        .await?;
        Ok(response
            .results
            .into_iter()
            .filter(|result| is_search_url_line(&result.url))
            .map(|result| SearchResult {
                url: result.url,
                title: result.title.unwrap_or_default(),
                description: result.excerpts.join("\n\n"),
            })
            .collect())
    }

    async fn send_request(&self, body: &str) -> Result<SearchResponse, ParallelError> {
        let response = self
            .http
            .post(self.endpoint.clone())
            .header("x-api-key", self.api_key.expose())
            .header("Content-Type", "application/json")
            .body(body.to_owned())
            .timeout(Duration::from_secs(20))
            .send()
            .await?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(ParallelError::Unauthorized),
            429 => {
                return Err(ParallelError::RateLimited {
                    retry_after: parse_retry_after(response.headers(), self.clock.as_ref()),
                });
            }
            status => return Err(ParallelError::Http(status)),
        }
        let bytes = read_body_capped(
            response,
            MAX_API_RESPONSE_BYTES,
            || ParallelError::ResponseTooLarge,
            ParallelError::from,
        )
        .await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[cfg(test)]
mod tests;
