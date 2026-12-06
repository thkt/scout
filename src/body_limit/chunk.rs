pub(super) fn chunk_fits(cap: usize, used: usize, chunk: usize) -> bool {
    used.checked_add(chunk).is_some_and(|total| total <= cap)
}
