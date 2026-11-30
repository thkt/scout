use std::error::Error as _;
use std::fmt;
use std::future::Future;
use std::io;
use std::ops::RangeTo;
use std::time::{Duration, UNIX_EPOCH};

use reqwest::Error;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use tokio::time::sleep;
use tracing::warn;

use crate::classify::Classification;
use crate::clock::Clock;

const INITIAL_BACKOFF_MS: u64 = 1000;
const MAX_RETRY_AFTER_SECS: u64 = 300;

pub(crate) const DEFAULT_MAX_RETRIES: u32 = 2;

fn jittered_backoff(attempt: u32, sample: impl FnOnce(RangeTo<u64>) -> u64) -> u64 {
    let base = INITIAL_BACKOFF_MS.saturating_mul(2u64.saturating_pow(attempt));
    let half = base / 2;
    half + sample(..half)
}

pub(crate) fn is_transient_network(e: &Error) -> bool {
    e.is_connect() || e.is_timeout() || is_transient_decode(e)
}

fn is_transient_decode(e: &Error) -> bool {
    if !e.is_decode() {
        return false;
    }
    let mut src = e.source();
    while let Some(cur) = src {
        if cur.downcast_ref::<io::Error>().is_some() {
            return true;
        }
        src = cur.source();
    }
    false
}

impl Classification {
    fn delay(&self, attempt: u32) -> Option<Duration> {
        if !self.kind.is_retryable() {
            return None;
        }
        if let Some(secs) = self.retry_after {
            return (secs <= MAX_RETRY_AFTER_SECS).then(|| Duration::from_secs(secs));
        }
        let backoff = Duration::from_millis(jittered_backoff(attempt, fastrand::u64));
        Some(backoff.min(Duration::from_secs(MAX_RETRY_AFTER_SECS)))
    }
}

pub(crate) async fn retry_with_rate_limit<T, E, F, Fut>(
    operation: F,
    max_retries: u32,
    classify: impl Fn(&E) -> Classification,
) -> Result<T, E>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: fmt::Display,
{
    for attempt in 0..max_retries {
        let error = match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let Some(delay) = classify(&error).delay(attempt) else {
            return Err(error);
        };
        warn!(
            attempt = attempt + 1,
            delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            error = %error,
            "retrying after transient error"
        );
        sleep(delay).await;
    }
    operation().await
}

// source: https://www.rfc-editor.org/rfc/rfc9110#section-10.2.3
pub(crate) fn parse_retry_after(headers: &HeaderMap, clock: &dyn Clock) -> Option<u64> {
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
