use reqwest::{Client, Url};
use serde::de::DeserializeOwned;

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_json_capped};
use crate::retry::retry_hint;

#[derive(Debug, thiserror::Error)]
pub(crate) enum LookupError {
    #[error("HTTP {0}")]
    Http(u16, Option<u64>),
    #[error("request failed: {0}")]
    Network(reqwest::Error),
    #[error("response too large (>{MAX_API_RESPONSE_BYTES} bytes)")]
    TooLarge,
    #[error("unexpected JSON: {0}")]
    Json(serde_json::Error),
}

impl From<reqwest::Error> for LookupError {
    fn from(error: reqwest::Error) -> Self {
        Self::Network(error.without_url())
    }
}

pub(crate) async fn get<T: DeserializeOwned>(
    http: &Client,
    request: Url,
) -> Result<T, LookupError> {
    let response = http.get(request).send().await?;
    let status = response.status();
    if status.is_client_error() || status.is_server_error() {
        return Err(LookupError::Http(status.as_u16(), retry_hint(&response)));
    }
    read_json_capped(
        response,
        MAX_API_RESPONSE_BYTES,
        || LookupError::TooLarge,
        LookupError::Json,
    )
    .await
}
