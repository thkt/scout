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
/// 5-min cap matches interactive CLI patience (a user waiting at a terminal
/// stops trusting the tool past this point). Server hints beyond the cap
/// fail fast rather than block.
const MAX_RETRY_AFTER_SECS: u64 = 300;

/// Default retry count used by every backend client when no override is
/// supplied. The helper performs `1 + DEFAULT_MAX_RETRIES` total attempts,
/// so `2` yields the 3-attempt budget that backends are tuned against.
pub(crate) const DEFAULT_MAX_RETRIES: u32 = 2;

fn jittered_backoff(attempt: u32, sample: impl FnOnce(RangeTo<u64>) -> u64) -> u64 {
    let base = INITIAL_BACKOFF_MS.saturating_mul(2u64.saturating_pow(attempt));
    let half = base / 2;
    half + sample(..half)
}

pub(crate) fn is_transient_network(e: &Error) -> bool {
    e.is_connect() || e.is_timeout() || is_transient_decode(e)
}

/// True when a `Decode`-classified reqwest error originates in a transport IO
/// failure (mid-stream body drop, connection reset). reqwest 0.13 surfaces an
/// `UnexpectedEof` from hyper as `is_decode() == true`, indistinguishable from
/// a serde schema mismatch by boolean alone. Walking the source chain for any
/// `io::Error` separates transport (retryable) from schema (terminal).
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
            // A shorter wait than the server requested would retry too soon.
            return (secs <= MAX_RETRY_AFTER_SECS).then(|| Duration::from_secs(secs));
        }
        let backoff = Duration::from_millis(jittered_backoff(attempt, fastrand::u64));
        Some(backoff.min(Duration::from_secs(MAX_RETRY_AFTER_SECS)))
    }
}

/// Run `operation` up to `max_retries + 1` times: one initial attempt
/// plus `max_retries` retries on retriable failures. Names follow the
/// user-facing contract — `SCOUT_MAX_RETRIES=N` means "N retries on top
/// of the original attempt", so `=0` runs once (no retry), `=2` runs at
/// most three times.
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
    // The last attempt returns its own error rather than stashing it, so there
    // is no path out of the loop that has to invent one.
    for attempt in 0..max_retries {
        let error = match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let Some(delay) = classify(&error).delay(attempt) else {
            return Err(error);
        };
        // Retries surface at the default log level with their cause.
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

/// Parse `Retry-After`. RFC 9110 §10.2.4 allows two forms: an integer delay
/// in seconds, or an HTTP-date. The HTTP-date branch converts to "seconds
/// from now" via `clock` so retry scheduling stays in the same units.
pub(crate) fn parse_retry_after(headers: &HeaderMap, clock: &dyn Clock) -> Option<u64> {
    let raw = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok())?;
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs);
    }
    match httpdate::parse_http_date(raw) {
        // `httpdate` builds every parsed date as `UNIX_EPOCH + Duration`, so it
        // is never before the epoch.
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
