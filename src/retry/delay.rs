use std::ops::RangeTo;

const MAX_RETRY_AFTER_SECS: u64 = 300;
const MAX_DELAY_MS: u64 = MAX_RETRY_AFTER_SECS * 1000;

pub(super) fn retry_delay_ms(
    eligible: bool,
    hint_secs: Option<u64>,
    attempt: u32,
    sample: impl FnOnce(RangeTo<u64>) -> u64,
) -> Option<u64> {
    if !eligible {
        return None;
    }
    if let Some(secs) = hint_secs {
        return (secs <= MAX_RETRY_AFTER_SECS).then(|| secs * 1000);
    }
    // From attempt 10 even the minimum delay (500 ms × 2^10) exceeds the cap.
    if attempt >= 10 {
        return Some(MAX_DELAY_MS);
    }
    let half = 500u64 << attempt;
    Some((half + sample(..half)).min(MAX_DELAY_MS))
}
