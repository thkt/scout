// Run with: kani verification/retry_delay.rs
#[path = "../src/retry/delay.rs"]
mod delay;

#[kani::proof]
#[kani::unwind(33)]
fn backoff_matches_previous_delay() {
    let attempt: u32 = kani::any();
    let sample: u64 = kani::any();
    let base = 1000u64.saturating_mul(2u64.saturating_pow(attempt));
    let half = base / 2;
    kani::assume(sample < half);

    let delay = delay::retry_delay_ms(true, None, attempt, |range| {
        assert_eq!(range.end, half);
        sample
    });
    assert_eq!(delay, Some((half + sample).min(300_000)));
}

#[kani::proof]
fn retry_wait_bounded() {
    let eligible: bool = kani::any();
    let hint: Option<u64> = kani::any();
    let attempt: u32 = kani::any();
    let mut sampled = false;
    let delay = delay::retry_delay_ms(eligible, hint, attempt, |range| {
        sampled = true;
        let sample: u64 = kani::any();
        assert!(range.end > 0);
        kani::assume(sample < range.end);
        sample
    });
    assert_eq!(sampled, eligible && hint.is_none() && attempt < 10);
    assert!(delay.is_none_or(|ms| ms <= 300_000));
    match (eligible, hint) {
        (false, _) => assert_eq!(delay, None),
        (true, Some(s)) if s <= 300 => assert_eq!(delay, Some(s * 1000)),
        (true, Some(_)) => assert_eq!(delay, None),
        (true, None) => {
            assert!(delay.is_some());
        }
    }
}
