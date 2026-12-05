// why-not: the caller checks the initial body and each append, so used never exceeds cap
pub(super) fn chunk_fits(cap: usize, used: usize, chunk: usize) -> bool {
    chunk <= cap - used
}
