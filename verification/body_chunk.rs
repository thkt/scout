// Run with: kani verification/body_chunk.rs
#[path = "../src/body_limit/chunk.rs"]
mod chunk;

#[kani::proof]
fn chunk_fits_exactly_when_sum_is_within_cap() {
    let cap: usize = kani::any();
    let used: usize = kani::any();
    let incoming: usize = kani::any();
    kani::assume(used <= cap);

    let fits = chunk::chunk_fits(cap, used, incoming);
    assert_eq!(fits, used.checked_add(incoming).is_some_and(|n| n <= cap));
    if fits {
        assert!(used + incoming <= cap);
    }
}
