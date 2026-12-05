#[path = "../src/retry/delay.rs"]
mod delay;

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
            let half = if attempt < 10 { 500u64 << attempt } else { 300_000 };
            let ms = delay.unwrap();
            assert!(half.min(300_000) <= ms && ms <= (2 * half - 1).min(300_000));
        }
    }
}
