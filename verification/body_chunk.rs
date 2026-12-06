#[path = "../src/body_limit/chunk.rs"]
mod chunk;

#[kani::proof]
fn chunk_fits_exactly_when_sum_is_within_cap() {
    let cap: usize = kani::any();
    let used: usize = kani::any();
    let incoming: usize = kani::any();
    let fits = chunk::chunk_fits(cap, used, incoming);
    assert_eq!(fits, used as u128 + incoming as u128 <= cap as u128);
}
