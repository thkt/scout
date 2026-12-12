use reqwest::{Client, Url};
use serde::Deserialize;
use tracing::warn;

use crate::body_limit::{MAX_API_RESPONSE_BYTES, read_json_capped};
use crate::fetch::RedactedLogUrl;

const AVAILABILITY_URL: &str = "https://archive.org/wayback/available";
const SNAPSHOT_PREFIX: &str = "https://web.archive.org/web/";
const TIMESTAMP_DIGITS: usize = 14;

#[derive(Debug, thiserror::Error)]
enum LookupError {
    #[error("Wayback availability request failed: {0}")]
    Network(reqwest::Error),
    #[error("Wayback availability response too large (>{MAX_API_RESPONSE_BYTES} bytes)")]
    TooLarge,
    #[error("Wayback availability response is not the expected JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<reqwest::Error> for LookupError {
    fn from(error: reqwest::Error) -> Self {
        Self::Network(error.without_url())
    }
}

#[derive(Deserialize)]
struct Availability {
    archived_snapshots: ArchivedSnapshots,
}

#[derive(Deserialize)]
struct ArchivedSnapshots {
    closest: Option<Closest>,
}

#[derive(Deserialize)]
struct Closest {
    available: Option<bool>,
    status: Option<String>,
    timestamp: Option<String>,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(crate) struct Snapshot {
    pub(crate) url: String,
}

impl Snapshot {
    pub(crate) fn capture_time(url: &str) -> Option<&str> {
        let (segment, _) = url.strip_prefix(SNAPSHOT_PREFIX)?.split_once('/')?;
        let stamp = segment.strip_suffix("id_").unwrap_or(segment);
        (stamp.len() == TIMESTAMP_DIGITS && stamp.bytes().all(|c| c.is_ascii_digit()))
            .then_some(stamp)
    }

    fn of(original: &str, closest: Closest) -> Option<Self> {
        let timestamp = closest.timestamp?;
        let usable = closest.available == Some(true)
            && closest.status.as_deref() == Some("200")
            && timestamp.len() == TIMESTAMP_DIGITS
            && timestamp.bytes().all(|byte| byte.is_ascii_digit());
        usable.then(|| Self {
            url: format!("{SNAPSHOT_PREFIX}{timestamp}id_/{original}"),
        })
    }
}

pub(crate) struct WaybackClient {
    http: Client,
    endpoint: Url,
}

impl WaybackClient {
    pub(crate) fn new(http: Client) -> Self {
        Self {
            http,
            endpoint: Url::parse(AVAILABILITY_URL).expect("valid Wayback availability URL"),
        }
    }

    #[cfg(test)]
    crate::test_support::fixture_endpoint!(endpoint, "valid mock availability URL");

    pub(crate) async fn closest(&self, original: &str) -> Option<Snapshot> {
        match self.lookup(original).await {
            Ok(closest) => closest.and_then(|closest| Snapshot::of(original, closest)),
            Err(error) => {
                warn!(url = %RedactedLogUrl(original), %error, "Wayback availability lookup failed");
                None
            }
        }
    }

    async fn lookup(&self, original: &str) -> Result<Option<Closest>, LookupError> {
        let mut request = self.endpoint.clone();
        request.query_pairs_mut().append_pair("url", original);
        let response = self
            .http
            .get(request)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)?;
        let availability: Availability = read_json_capped(
            response,
            MAX_API_RESPONSE_BYTES,
            || LookupError::TooLarge,
            LookupError::Json,
        )
        .await?;
        Ok(availability.archived_snapshots.closest)
    }
}

#[cfg(test)]
mod tests;
