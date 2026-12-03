// Run with: kani verification/dial_budget.rs
#[path = "../src/fetch/cdp/proxy/transport/budget.rs"]
mod budget;

use std::time::Duration;

#[kani::proof]
fn dial_attempt_stays_within_remaining_time() {
    let count: usize = kani::any();
    let index: usize = kani::any();
    kani::assume(index < count);

    let secs: u64 = kani::any();
    let nanos: u32 = kani::any();
    kani::assume(nanos < 1_000_000_000);
    let remaining = Duration::new(secs, nanos);
    kani::assume(remaining <= budget::UPSTREAM_DIAL_TIMEOUT);
    let attempt = budget::dial_budget(count, index, remaining);
    assert!(attempt <= remaining);
    assert!(attempt >= remaining.min(Duration::from_secs(2)));
}
