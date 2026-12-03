use crate::classify::Classification;
use crate::parallel::ParallelError;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::time::Instant;
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use super::*;
use crate::clock::Clock;
use crate::envelope::ErrorCode;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, spawn_mid_stream_drop_server, try_spawn_mock_server,
};

#[tokio::test(start_paused = true)]
async fn server_retry_hint_up_to_300_seconds_is_waited_and_a_longer_hint_fails_at_once() {
    for (hint, should_retry) in [
        (None, true),
        (Some(0), true),
        (Some(1), true),
        (Some(299), true),
        (Some(300), true),
        (Some(301), false),
        (Some(500), false),
        (Some(u64::MAX), false),
    ] {
        let attempts = AtomicUsize::new(0);
        let start = Instant::now();
        let result = RetryPolicy::new(2, Clock::System)
            .run(|| async {
                match attempts.fetch_add(1, Ordering::SeqCst) {
                    0 => Err(ParallelError::RateLimited { retry_after: hint }),
                    _ => Ok("success"),
                }
            })
            .await;
        let elapsed = start.elapsed();
        if should_retry {
            assert_eq!(result.unwrap(), "success", "{hint:?}");
            assert_eq!(attempts.load(Ordering::SeqCst), 2, "{hint:?}");
            if let Some(secs) = hint {
                let wait = Duration::from_secs(secs);
                assert!(
                    (wait..=wait + Duration::from_millis(5)).contains(&elapsed),
                    "{hint:?}: {elapsed:?}"
                );
            } else {
                assert!(
                    (Duration::from_millis(500)..=Duration::from_millis(1000)).contains(&elapsed),
                    "{elapsed:?}"
                );
            }
        } else {
            assert!(
                matches!(result, Err(ParallelError::RateLimited { retry_after }) if retry_after == hint)
            );
            assert_eq!(attempts.load(Ordering::SeqCst), 1, "{hint:?}");
            assert_eq!(elapsed, Duration::ZERO, "{hint:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn retry_budget_limits_attempts_and_backoff() {
    for (budget, expected_attempts, min_ms, max_ms) in [(0, 1, 0, 0), (2, 3, 1500, 3200)] {
        let start = Instant::now();
        let attempts = AtomicUsize::new(0);
        let result: Result<(), _> = RetryPolicy::new(budget, Clock::System)
            .run(|| async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err(ParallelError::Http(503))
            })
            .await;
        assert!(matches!(result, Err(ParallelError::Http(503))));
        assert_eq!(attempts.load(Ordering::SeqCst), expected_attempts);
        let elapsed = start.elapsed();
        assert!(
            (Duration::from_millis(min_ms)..=Duration::from_millis(max_ms)).contains(&elapsed),
            "budget {budget}: {elapsed:?}"
        );
    }
}

#[test]
fn jittered_backoff_adds_the_rng_sample_to_half_the_base() {
    for (attempt, upper_bound, sample, expected) in
        [(0, 500, 0, 500), (0, 500, 123, 623), (1, 1000, 123, 1123)]
    {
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
    let Some((url, _counter, handle)) = spawn_mid_stream_drop_server(1) else {
        return;
    };
    let client = test_client();
    let resp = client.get(&url).send().await.expect("send");
    let result: Result<serde_json::Value, _> = resp.json().await;
    let err = result.expect_err("mid-stream drop must fail body decode");

    assert_eq!(
        Classification::from_reqwest(&err).kind,
        ErrorCode::TempFailure,
        "mid-stream drop must classify as transient (is_body={}, is_decode={}, is_connect={}, is_timeout={}): {err}",
        err.is_body(),
        err.is_decode(),
        err.is_connect(),
        err.is_timeout()
    );

    join_server_thread(handle);
}

#[expect(
    clippy::disallowed_methods,
    reason = "the decode failure is the fixture, not a body this test wants; the mock serves 15 bytes"
)]
#[tokio::test]
async fn malformed_json_body_is_not_a_transient_network_failure() {
    let Some(server) = try_spawn_mock_server("retry::is_transient_network_schema").await else {
        return;
    };
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{not valid json"))
        .mount(&server)
        .await;

    let client = test_client();
    let resp = client.get(server.uri()).send().await.expect("send");
    let result: Result<serde_json::Value, _> = resp.json().await;
    let err = result.expect_err("malformed JSON must fail body decode");

    assert_eq!(
        Classification::from_reqwest(&err).kind,
        ErrorCode::Unknown,
        "schema fail must not classify as transient (is_decode={}): {err}",
        err.is_decode()
    );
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
            parse_retry_after(&headers, Clock::Fixed(now)),
            delay,
            "{value:?}"
        );
    }
}
