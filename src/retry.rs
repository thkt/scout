use std::future::Future;
use std::time::{Duration, UNIX_EPOCH};

use reqwest::header::{HeaderMap, RETRY_AFTER};
use tokio::time::sleep;
use tracing::warn;

use crate::classify::Classify;
use crate::clock::Clock;

mod delay;
use delay::retry_delay_ms;

pub(crate) const DEFAULT_MAX_RETRIES: u32 = 2;

#[derive(Debug, Clone, Copy)]
pub(crate) struct RetryPolicy {
    pub(crate) max_retries: u32,
    pub(crate) clock: Clock,
}

impl RetryPolicy {
    pub(crate) fn new(max_retries: u32, clock: Clock) -> Self {
        Self { max_retries, clock }
    }

    pub(crate) async fn run<T, E, F, Fut>(self, operation: F) -> Result<T, E>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: Classify,
    {
        for attempt in 0..self.max_retries {
            let error = match operation().await {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            let classification = error.classify();
            let Some(delay_ms) = retry_delay_ms(
                classification.kind.is_retryable(),
                classification.retry_after,
                attempt,
                fastrand::u64,
            ) else {
                return Err(error);
            };
            warn!(
                attempt = attempt + 1,
                delay_ms,
                error = %error,
                "retrying after transient error"
            );
            sleep(Duration::from_millis(delay_ms)).await;
        }
        operation().await
    }
}

// source: https://www.rfc-editor.org/rfc/rfc9110#section-10.2.3
pub(crate) fn parse_retry_after(headers: &HeaderMap, clock: Clock) -> Option<u64> {
    let raw = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok())?;
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs);
    }
    match httpdate::parse_http_date(raw) {
        Ok(target) => Some(
            target
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .saturating_sub(clock.now_secs()),
        ),
        Err(e) => {
            warn!(value = %raw, error = %e, "unparseable Retry-After header");
            None
        }
    }
}

#[cfg(test)]
mod tests;
