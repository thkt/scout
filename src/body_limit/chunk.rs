// The initial body and every preceding append have passed the cap check.
pub(super) fn chunk_fits(cap: usize, used: usize, chunk: usize) -> bool {
    chunk <= cap - used
}
