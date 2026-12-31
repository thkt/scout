use bytes::Bytes;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_json_capped};
use crate::classify::{Classification, Classify};
use crate::envelope::ErrorCode;
use crate::redacted::Redacted;
use crate::retry::RetryPolicy;
use crate::search::{Lang, REQUEST_TIMEOUT, SearchResult, is_search_url_line};

const SEARCH_URL: &str = "https://api.parallel.ai/v1/search";

#[derive(Debug, thiserror::Error)]
pub(crate) enum ParallelError {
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

crate::redacted::redact_request_url!(ParallelError);

impl Classify for ParallelError {
    fn classify(&self) -> Classification {
        match self {
            Self::ApiKeyNotSet => ErrorCode::UsageError.with_hint(
                "Set PARALLEL_API_KEY, or on macOS add it to the Keychain: security add-generic-password -s PARALLEL_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => ErrorCode::UsageError.with_hint(
                "Verify PARALLEL_API_KEY (environment variable or macOS Keychain item) at https://platform.parallel.ai/",
            ),
            Self::RateLimited { retry_after } => Classification::rate_limited(*retry_after),
            Self::Http(status) => Classification::from_http_status(*status),
            Self::Network(error) => Classification::from_reqwest(error),
            Self::ResponseTooLarge | Self::ParseJson(_) => ErrorCode::Internal.into(),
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

pub(crate) struct SearchRequest<'a> {
    pub(crate) queries: &'a [String],
    pub(crate) objective: Option<&'a str>,
    pub(crate) lang: Lang,
    pub(crate) include_descriptions: bool,
}

pub(crate) struct ParallelClient {
    http: Client,
    api_key: Redacted,
    endpoint: Url,
    retry: RetryPolicy,
}

impl ParallelClient {
    pub(crate) fn new(http: Client, api_key: Redacted, retry: RetryPolicy) -> Self {
        Self {
            http,
            api_key,
            endpoint: Url::parse(SEARCH_URL).expect("valid Parallel Search URL"),
            retry,
        }
    }

    #[cfg(test)]
    crate::test_support::fixture_endpoint!(endpoint, "valid mock search URL");

    pub(crate) async fn search(
        &self,
        request: &SearchRequest<'_>,
    ) -> Result<Vec<SearchResult>, ParallelError> {
        #[derive(Serialize)]
        #[serde(tag = "mode", rename = "fast")]
        struct Payload<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            objective: Option<String>,
            search_queries: &'a [String],
        }
        let language = match request.lang {
            Lang::Ja => Some("Prefer sources written in Japanese."),
            Lang::En => Some("Prefer sources written in English."),
            Lang::Auto => None,
        };
        let objective = match (request.objective, language) {
            (Some(objective), Some(language)) => Some(format!("{objective} {language}")),
            (objective, language) => objective.or(language).map(str::to_owned),
        };
        let payload = Payload {
            objective,
            search_queries: request.queries,
        };
        let body = Bytes::from(serde_json::to_vec(&payload).expect("strings serialize to JSON"));
        let response = self.retry.run(|| self.send_request(body.clone())).await?;
        let sources = response
            .results
            .into_iter()
            .filter(|result| is_search_url_line(&result.url))
            .map(|result| SearchResult {
                url: result.url,
                title: result.title.unwrap_or_default(),
                description: match result.excerpts.len() {
                    _ if !request.include_descriptions => String::new(),
                    0 => String::new(),
                    1 => result.excerpts.into_iter().next().unwrap_or_default(),
                    _ => result.excerpts.join("\n\n"),
                },
            })
            .collect();
        Ok(sources)
    }

    async fn send_request(&self, body: Bytes) -> Result<SearchResponse, ParallelError> {
        let response = self
            .http
            .post(self.endpoint.clone())
            .header("x-api-key", self.api_key.expose())
            .header("Content-Type", "application/json")
            .body(body)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(ParallelError::Unauthorized),
            429 => {
                return Err(ParallelError::RateLimited {
                    retry_after: self.retry.retry_after(response.headers()),
                });
            }
            status => return Err(ParallelError::Http(status)),
        }
        read_json_capped(
            response,
            MAX_API_RESPONSE_BYTES,
            || ParallelError::ResponseTooLarge,
            ParallelError::ParseJson,
        )
        .await
    }
}

#[cfg(test)]
mod tests;
