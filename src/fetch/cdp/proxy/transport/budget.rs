use std::convert::TryFrom;
use std::time::Duration;

pub(super) const UPSTREAM_DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_DIAL_ATTEMPT: Duration = Duration::from_secs(2);

// why-not: checked_sub is unneeded because the caller enumerates the addresses, so index stays below count
pub(super) fn dial_budget(count: usize, index: usize, remaining: Duration) -> Duration {
    let addresses_left = u32::try_from(count - index).unwrap_or(u32::MAX);
    (remaining / addresses_left)
        .max(MIN_DIAL_ATTEMPT)
        .min(remaining)
}
