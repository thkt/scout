use bytes::Bytes;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_json_capped};
use crate::classify::{Classification, Classify};
#[cfg(test)]
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::redacted::Redacted;
use crate::retry::{RetryPolicy, parse_retry_after};
use crate::search::{Lang, REQUEST_TIMEOUT, SearchResult, is_search_url_line};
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

crate::redacted::redact_request_url!(ParallelError);

impl Classify for ParallelError {
    fn classify(&self) -> Classification {
        match self {
            Self::CredentialLookup(_) => Classification::from(ErrorCode::IoError),
            Self::ApiKeyNotSet => Classification::from(ErrorCode::UsageError).with_hint(
                "Set PARALLEL_API_KEY, or on macOS add it to the Keychain: security add-generic-password -s PARALLEL_API_KEY -a \"$USER\" -U -w",
            ),
            Self::Unauthorized => Classification::from(ErrorCode::UsageError).with_hint(
                "Verify PARALLEL_API_KEY (environment variable or macOS Keychain item) at https://platform.parallel.ai/",
            ),
            Self::RateLimited { retry_after } => Classification::rate_limited(*retry_after),
            Self::Http(status) => Classification::from_http_status(*status),
            Self::Network(error) => Classification::from_reqwest(error),
            Self::ResponseTooLarge | Self::ParseJson(_) => Classification::from(ErrorCode::Internal),
        }
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    results: Vec<WebResult>,
    session_id: Option<String>,
}

#[derive(Deserialize)]
struct WebResult {
    url: String,
    title: Option<String>,
    excerpts: Vec<String>,
}

pub(crate) struct SearchRefill<'a> {
    pub(crate) previous: &'a [SearchResult],
    pub(crate) session_id: Option<&'a str>,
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
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.endpoint = Url::parse(base_url).expect("valid mock search URL");
        self
    }

    pub(crate) async fn search(
        &self,
        query: &str,
        lang: Lang,
        refill: Option<SearchRefill<'_>>,
    ) -> Result<(Vec<SearchResult>, Option<String>), ParallelError> {
        #[derive(Serialize)]
        #[serde(tag = "mode", rename = "fast")]
        struct Payload<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            objective: Option<&'a str>,
            search_queries: [&'a str; 1],
            #[serde(skip_serializing_if = "Option::is_none")]
            session_id: Option<&'a str>,
        }
        let language = match lang {
            Lang::Ja => Some("Prefer sources written in Japanese."),
            Lang::En => Some("Prefer sources written in English."),
            Lang::Auto => None,
        };
        let objective = refill.as_ref().map(|refill| {
            let mut objective =
                String::from("Find additional distinct pages relevant to the original search.");
            if let Some(language) = language {
                objective.push(' ');
                objective.push_str(language);
            }
            if !refill.previous.is_empty() {
                objective.push_str(" Prefer pages other than the following URLs:");
            }
            for source in refill.previous {
                // Bound the instructions even when result URLs are very long.
                if objective.len() + source.url.len() < 5000 {
                    objective.push('\n');
                    objective.push_str(&source.url);
                }
            }
            objective
        });
        let payload = Payload {
            objective: objective.as_deref().or(language),
            search_queries: [query],
            session_id: refill.as_ref().and_then(|r| r.session_id),
        };
        let body = Bytes::from(serde_json::to_vec(&payload).expect("strings serialize to JSON"));
        let response = if refill.is_some() {
            self.send_request(body).await?
        } else {
            self.retry.run(|| self.send_request(body.clone())).await?
        };
        let sources = response
            .results
            .into_iter()
            .filter(|result| is_search_url_line(&result.url))
            .map(|result| SearchResult {
                url: result.url,
                title: result.title.unwrap_or_default(),
                description: result.excerpts.join("\n\n"),
            })
            .collect();
        Ok((sources, response.session_id))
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
                    retry_after: parse_retry_after(response.headers(), self.retry.clock),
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
