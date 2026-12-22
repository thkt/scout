use crate::classify::Classification;
use crate::parallel::ParallelError;

use tokio::time::Instant;

use super::*;
use crate::envelope::ErrorCode;
use crate::test_support::{test_client, with_dropped_body};

#[tokio::test(start_paused = true)]
async fn server_retry_hint_up_to_300_seconds_is_waited_and_a_longer_hint_fails_at_once() {
    for (hint, retry_window_ms) in [
        (None, Some((500, 1000))),
        (Some(0), Some((0, 5))),
        (Some(1), Some((1000, 1005))),
        (Some(299), Some((299_000, 299_005))),
        (Some(300), Some((300_000, 300_005))),
        (Some(301), None),
        (Some(500), None),
        (Some(u64::MAX), None),
    ] {
        let mut attempts = 0;
        let start = Instant::now();
        let result = RetryPolicy::new(2)
            .run(async || {
                attempts += 1;
                match attempts {
                    1 => Err(ParallelError::RateLimited { retry_after: hint }),
                    _ => Ok("success"),
                }
            })
            .await;
        let elapsed = start.elapsed();
        if let Some((min, max)) = retry_window_ms {
            assert_eq!(result.unwrap(), "success", "{hint:?}");
            assert_eq!(attempts, 2, "{hint:?}");
            let window = Duration::from_millis(min)..=Duration::from_millis(max);
            assert!(window.contains(&elapsed), "{hint:?}: {elapsed:?}");
        } else {
            assert!(
                matches!(result, Err(ParallelError::RateLimited { retry_after }) if retry_after == hint)
            );
            assert_eq!(attempts, 1, "{hint:?}");
            assert_eq!(elapsed, Duration::ZERO, "{hint:?}");
        }
    }
}

#[tracing_test::traced_test]
#[tokio::test(start_paused = true)]
async fn retry_budget_limits_attempts_and_backoff() {
    for (budget, expected_attempts, min_ms, max_ms) in [(0, 1, 0, 0), (2, 3, 1500, 3200)] {
        let start = Instant::now();
        let mut attempts = 0;
        let result: Result<(), _> = RetryPolicy::new(budget)
            .run(async || {
                attempts += 1;
                Err(ParallelError::Http(503))
            })
            .await;
        assert!(matches!(result, Err(ParallelError::Http(503))));
        assert_eq!(attempts, expected_attempts);
        let elapsed = start.elapsed();
        assert!(
            (Duration::from_millis(min_ms)..=Duration::from_millis(max_ms)).contains(&elapsed),
            "budget {budget}: {elapsed:?}"
        );
    }
    assert!(logs_contain("retrying after transient error"));
}

#[test]
fn jittered_backoff_adds_the_rng_sample_to_half_the_base() {
    for (attempt, upper_bound, sample, expected) in [
        (0, 500, 0, 500),
        (0, 500, 123, 623),
        (1, 1000, 123, 1123),
        (9, 256_000, 43_999, 299_999),
        (9, 256_000, 44_000, 300_000),
        (9, 256_000, 255_999, 300_000),
    ] {
        let delay = retry_delay_ms(true, None, attempt, |range| {
            assert_eq!(range.end, upper_bound);
            sample
        });
        assert_eq!(delay, Some(expected));
    }
}

#[test]
fn backoff_from_attempt_10_on_equals_the_retry_after_cap() {
    let cap = 300_000;
    for attempt in 0..=12 {
        let delay = retry_delay_ms(true, None, attempt, fastrand::u64).unwrap();
        assert!(delay <= cap, "attempt {attempt}: {delay:?}");
        if attempt >= 10 {
            assert_eq!(delay, cap);
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the decode failure is the fixture: the server drops the connection mid-body"
)]
#[tokio::test]
async fn body_dropped_mid_stream_is_a_transient_network_failure() {
    with_dropped_body(1, async |url| {
        let response = test_client().get(url).send().await.expect("send");
        let err = response.json::<serde_json::Value>().await.unwrap_err();
        assert_eq!(
            Classification::from_reqwest(&err).kind,
            ErrorCode::TempFailure,
            "body={}, decode={}, connect={}, timeout={}: {err}",
            err.is_body(),
            err.is_decode(),
            err.is_connect(),
            err.is_timeout()
        );
    })
    .await;
}

#[test]
fn retry_after_header_and_clock() {
    let date = "Wed, 21 Oct 2015 07:28:00 GMT";
    for (value, now, delay) in [
        (Some("120"), 0, Some(120)),
        (Some("18446744073709551615"), u64::MAX, Some(u64::MAX)),
        (Some(date), 1_445_412_480, Some(0)),
        (Some("120"), 1_445_412_180, Some(120)),
        (Some(date), 1_445_412_180, Some(300)),
        (Some(date), 2_000_000_000, Some(0)),
        (Some("definitely not a date"), 0, None),
        (None, 0, None),
    ] {
        let mut headers = HeaderMap::new();
        if let Some(value) = value {
            headers.insert(RETRY_AFTER, value.parse().unwrap());
        }
        assert_eq!(
            RetryPolicy::DEFAULT.at_time(now).retry_after(&headers),
            delay,
            "{value:?}"
        );
    }
}

#[test]
fn system_clock_returns_post_2020_epoch_seconds() {
    const JAN_1_2020_UNIX_SECS: u64 = 1_577_836_800;
    assert_eq!(
        RetryPolicy::DEFAULT.seconds_until(JAN_1_2020_UNIX_SECS + 1),
        0
    );
}
