use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, RETRY_AFTER};
use tokio::time::sleep;
use tracing::warn;

use crate::classify::Classify;

mod delay;
use delay::retry_delay_ms;

#[derive(Debug, Clone, Copy)]
pub(crate) struct RetryPolicy {
    pub(crate) max_retries: u32,
    #[cfg(test)]
    fixed_time: Option<u64>,
    #[cfg(test)]
    pub(crate) skip_backoff: bool,
}

pub(crate) fn retry_hint(response: &reqwest::Response) -> Option<u64> {
    if matches!(response.status().as_u16(), 429 | 503) {
        RetryPolicy::DEFAULT.retry_after(response.headers())
    } else {
        None
    }
}

impl RetryPolicy {
    pub(crate) const DEFAULT: Self = Self::new(2);

    pub(crate) const fn new(max_retries: u32) -> Self {
        Self {
            max_retries,
            #[cfg(test)]
            fixed_time: None,
            #[cfg(test)]
            skip_backoff: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn at_time(mut self, now: u64) -> Self {
        self.fixed_time = Some(now);
        self
    }

    pub(crate) fn seconds_until(self, timestamp: u64) -> u64 {
        #[cfg(test)]
        if let Some(now) = self.fixed_time {
            return timestamp.saturating_sub(now);
        }
        timestamp.saturating_sub(epoch_seconds(SystemTime::now()))
    }

    // source: https://www.rfc-editor.org/rfc/rfc9110#section-10.2.3
    pub(crate) fn retry_after(self, headers: &HeaderMap) -> Option<u64> {
        let raw = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok())?;
        if let Ok(secs) = raw.parse::<u64>() {
            return Some(secs);
        }
        let target = httpdate::parse_http_date(raw)
            .inspect_err(|e| warn!(error = %e, "unparseable Retry-After header"))
            .ok()?;
        Some(self.seconds_until(epoch_seconds(target)))
    }

    pub(crate) async fn run<T, E: Classify>(
        self,
        mut operation: impl AsyncFnMut() -> Result<T, E>,
    ) -> Result<T, E> {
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
            #[cfg(test)]
            if self.skip_backoff {
                continue;
            }
            sleep(Duration::from_millis(delay_ms)).await;
        }
        operation().await
    }
}

fn epoch_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or_default(|d| d.as_secs())
}

#[cfg(test)]
mod tests;
