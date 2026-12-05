// why-not: checked_sub is unneeded because the initial body and every earlier append passed the cap check
pub(super) fn chunk_fits(cap: usize, used: usize, chunk: usize) -> bool {
    chunk <= cap - used
}
