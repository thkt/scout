use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::time::Instant;
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use super::*;
use crate::clock::FixedClock;
use crate::test_support::test_client;
use crate::test_support::{
    join_server_thread, spawn_mid_stream_drop_server, try_spawn_mock_server,
};

/// [T-R001] A retry with a server hint waits the requested interval.
/// [T-R003] An excessive hint returns the original error without sleeping.
/// [T-R019] The 300-second limit is inclusive; a missing hint uses backoff.
#[tokio::test(start_paused = true)]
async fn retry_after_cap_includes_exact_boundary() {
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
        let result = retry_with_rate_limit(
            || async {
                match attempts.fetch_add(1, Ordering::SeqCst) {
                    0 => Err("rate limited"),
                    _ => Ok("success"),
                }
            },
            2,
            |_| Classification::transient_retry().with_retry_after(hint),
        )
        .await;
        let elapsed = start.elapsed();
        if should_retry {
            assert_eq!(result, Ok("success"), "{hint:?}");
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
            assert_eq!(result, Err("rate limited"), "{hint:?}");
            assert_eq!(attempts.load(Ordering::SeqCst), 1, "{hint:?}");
            assert_eq!(elapsed, Duration::ZERO, "{hint:?}");
        }
    }
}

/// [T-R002] Two retries add two sleeps: 500–1,000 ms and 1,000–2,000 ms.
/// [T-R006] A zero retry budget runs the operation once without sleeping.
#[tokio::test(start_paused = true)]
async fn retry_budget_limits_attempts_and_backoff() {
    for (budget, expected_attempts, min_ms, max_ms) in [(0, 1, 0, 0), (2, 3, 1500, 3200)] {
        let start = Instant::now();
        let attempts = AtomicUsize::new(0);
        let result: Result<(), _> = retry_with_rate_limit(
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err("transient")
            },
            budget,
            |_| Classification::transient_retry(),
        )
        .await;
        assert_eq!(result, Err("transient"));
        assert_eq!(attempts.load(Ordering::SeqCst), expected_attempts);
        let elapsed = start.elapsed();
        assert!(
            (Duration::from_millis(min_ms)..=Duration::from_millis(max_ms)).contains(&elapsed),
            "budget {budget}: {elapsed:?}"
        );
    }
}

/// [T-R007] The backoff is half the exponential base plus a random sample
/// below that half: attempt 0 gives 500 ms plus the jitter, attempt 1 gives
/// 1000 ms plus the jitter.
#[test]
fn jittered_backoff_adds_the_rng_sample_to_half_the_base() {
    for (attempt, upper_bound, sample, expected) in
        [(0, 500, 0, 500), (0, 500, 123, 623), (1, 1000, 123, 1123)]
    {
        let delay = jittered_backoff(attempt, |range| {
            assert_eq!(range.end, upper_bound);
            sample
        });
        assert_eq!(delay, expected);
    }
}

/// [T-R014] At attempt 10 even the minimum 512-second backoff exceeds the cap.
#[test]
fn backoff_is_capped_at_max_retry_after() {
    let cap = Duration::from_secs(MAX_RETRY_AFTER_SECS);
    for attempt in 0..=12 {
        let delay = Classification::transient_retry().delay(attempt).unwrap();
        assert!(delay <= cap, "attempt {attempt}: {delay:?}");
        if attempt >= 10 {
            assert_eq!(delay, cap);
        }
    }
}

/// [T-R004] reqwest 0.13 surfaces a mid-stream body drop as
/// `is_decode() == true` with an `io::Error` (UnexpectedEof) in the
/// source chain. This checks that `is_transient_network` recognizes the
/// transport failure as transient, not how a backend maps error variants.
#[expect(
    clippy::disallowed_methods,
    reason = "the decode failure is the fixture: the server drops the connection mid-body"
)]
#[tokio::test]
async fn is_transient_network_recognizes_mid_stream_body_drop() {
    let Some((url, _counter, handle)) = spawn_mid_stream_drop_server(1) else {
        return; // loopback bind unavailable — skip
    };
    let client = test_client();
    let resp = client.get(&url).send().await.expect("send");
    let result: Result<serde_json::Value, _> = resp.json().await;
    let err = result.expect_err("mid-stream drop must fail body decode");

    assert!(
        is_transient_network(&err),
        "mid-stream drop must classify as transient (is_body={}, is_decode={}, is_connect={}, is_timeout={}): {err}",
        err.is_body(),
        err.is_decode(),
        err.is_connect(),
        err.is_timeout()
    );

    join_server_thread(handle);
}

/// [T-R005] Unlike T-R004's truncated body, malformed JSON has a serde_json
/// source rather than an io::Error and must not be considered transient.
/// This checks `is_transient_network`, not backend error-variant mapping.
#[expect(
    clippy::disallowed_methods,
    reason = "the decode failure is the fixture, not a body this test wants; the mock serves 15 bytes"
)]
#[tokio::test]
async fn is_transient_network_rejects_schema_fail() {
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

    assert!(
        !is_transient_network(&err),
        "schema fail must not classify as transient (is_decode={}): {err}",
        err.is_decode()
    );
}

/// [T-R008][T-R009][T-R010][T-R011][T-R012]
#[test]
fn retry_after_header_and_clock() {
    let date = "Wed, 21 Oct 2015 07:28:00 GMT";
    for (value, now, delay) in [
        (Some("120"), 0, Some(120)),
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
            parse_retry_after(&headers, &FixedClock(now)),
            delay,
            "{value:?}"
        );
    }
}
