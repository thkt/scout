use tokio::task::yield_now;

const MAX_PATH_CHARS: usize = 512;
const MAX_DISTANCE_CELLS: usize = 1_000_000;
const DP_ROWS_PER_YIELD: usize = 16;

async fn osa_distance_chars(a: &[char], b: &[char], columns: &mut Vec<[usize; 3]>) -> usize {
    let m = a.len();
    let n = b.len();

    if m == 0 || n == 0 {
        return m.max(n);
    }

    columns.resize(n + 1, [0; 3]);
    for (j, column) in columns.iter_mut().enumerate() {
        column[1] = j;
    }
    let mut rows = [0, 1, 2];
    for i in 1..=m {
        if i % DP_ROWS_PER_YIELD == 0 {
            yield_now().await;
        }
        let [older, previous, current] = rows;
        columns[0][current] = i;
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            columns[j][current] = (columns[j][previous] + 1)
                .min(columns[j - 1][current] + 1)
                .min(columns[j - 1][previous] + cost);

            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                columns[j][current] = columns[j][current].min(columns[j - 2][older] + 1);
            }
        }
        rows.rotate_left(1);
    }

    columns[n][rows[1]]
}

pub(super) async fn closest_matches<'a>(
    target: &str,
    pool: impl IntoIterator<Item = &'a str>,
    max_distance: usize,
    top_n: usize,
) -> Vec<String> {
    let target: Vec<char> = target.chars().take(MAX_PATH_CHARS + 1).collect();
    if target.len() > MAX_PATH_CHARS || top_n == 0 {
        return Vec::new();
    }
    let mut remaining_cells = MAX_DISTANCE_CELLS;
    let mut closest = Vec::new();
    let mut candidate = Vec::new();
    let mut columns = Vec::new();
    for path in pool {
        candidate.clear();
        candidate.extend(path.chars().take(MAX_PATH_CHARS + 1));
        if candidate.len() > MAX_PATH_CHARS {
            return Vec::new();
        }
        if target.len().abs_diff(candidate.len()) <= max_distance {
            let cells = target.len() * candidate.len();
            let Some(remaining) = remaining_cells.checked_sub(cells) else {
                return Vec::new();
            };
            remaining_cells = remaining;
            let distance = osa_distance_chars(&target, &candidate, &mut columns).await;
            if distance <= max_distance {
                let position = closest.partition_point(|&(prior, _)| prior <= distance);
                if position < top_n {
                    closest.insert(position, (distance, path));
                    closest.truncate(top_n);
                }
            }
        }
        yield_now().await;
    }
    closest
        .into_iter()
        .map(|(_, path)| path.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::words_over;
    use std::iter::repeat_n;
    use std::task::Poll;
    use tokio::time::{advance, timeout};

    #[tokio::test]
    async fn scoring_yields_once_per_sixteen_nonempty_rows() {
        for rows in [0, 1, 15, 16, 17, 32, 33, MAX_PATH_CHARS] {
            for width in [0, 1, 3] {
                let a = vec!['猫'; rows];
                let b = vec!['猫'; width];
                let mut columns = vec![[usize::MAX; 3]; width + 1];
                let score = osa_distance_chars(&a, &b, &mut columns);
                tokio::pin!(score);
                let mut pending = 0;
                loop {
                    if let Poll::Ready(distance) = futures_util::poll!(score.as_mut()) {
                        assert_eq!(distance, rows.abs_diff(width));
                        break;
                    }
                    pending += 1;
                }
                assert_eq!(pending, if width == 0 { 0 } else { rows / 16 });
            }
        }
    }

    #[tokio::test]
    async fn short_path_scores_match_non_overlapping_edit_scripts() {
        fn can_spell(input: &[char], output: &[char], edits: usize) -> bool {
            if edits == 0 {
                return input == output;
            }
            let ([a, rest_a @ ..], [b, rest_b @ ..]) = (input, output) else {
                return input.len().max(output.len()) <= edits;
            };
            let remaining = edits - 1;
            (a == b && can_spell(rest_a, rest_b, edits))
                || can_spell(rest_a, output, remaining)
                || can_spell(input, rest_b, remaining)
                || can_spell(rest_a, rest_b, remaining)
                || matches!((rest_a, rest_b), ([x, tail_a @ ..], [y, tail_b @ ..])
                    if a == y && b == x && can_spell(tail_a, tail_b, remaining))
        }

        let words: Vec<Vec<char>> = words_over(['a', '猫'], 4)
            .iter()
            .map(|word| word.chars().collect())
            .collect();
        let mut columns = Vec::new();
        for input in &words {
            for output in &words {
                let distance = osa_distance_chars(input, output, &mut columns).await;
                for budget in 0..=3 {
                    assert_eq!(
                        distance <= budget,
                        can_spell(input, output, budget),
                        "{input:?} -> {output:?} within {budget}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn top_n_matches_a_stable_full_sort() {
        async fn check(target: &str, pool: &[(&str, usize)]) {
            let mut sorted = pool.to_vec();
            sorted.sort_by_key(|&(_, distance)| distance);
            let largest = sorted.last().map_or(0, |&(_, d)| d);
            for threshold in 0..=largest.max(3) {
                for n in 0..=pool.len().max(3) + 1 {
                    let expected: Vec<_> = sorted
                        .iter()
                        .filter(|&&(_, d)| d <= threshold)
                        .take(n)
                        .map(|&(path, _)| path)
                        .collect();
                    let paths = pool.iter().map(|&(path, _)| path);
                    assert_eq!(
                        closest_matches(target, paths, threshold, n).await,
                        expected,
                        "{target:?}, {pool:?}, distance {threshold}, limit {n}"
                    );
                }
            }
        }
        for (target, candidate, distance) in [
            ("README.md", "README.md", 0usize),
            ("", "", 0),
            ("", "hello", 5),
            ("hello", "", 5),
            ("REDAME", "README", 1),
            ("ab", "ba", 1),
            ("ab猫犬cd", "ba犬猫dc", 3),
            ("CA", "ABC", 3),
            ("kitten", "sitten", 1),
            ("kitten", "sitting", 3),
        ] {
            check(target, &[(candidate, distance)]).await;
        }
        let options = [("cut", 1), ("cat", 0), ("bat", 1), ("dog", 3)];
        for first in options {
            for second in options {
                for third in options {
                    check("cat", &[first, second, third]).await;
                }
            }
        }
        check(
            "abcd",
            &[
                ("ab", 2),
                ("abdc", 1),
                ("abcd", 0),
                ("a", 3),
                ("wxyz", 4),
                ("abce", 1),
            ],
        )
        .await;
        check("abcd", &[("abcd", 0)]).await;
        check("REDAME.md", &[]).await;
        check(
            "REDAME.md",
            &[
                ("totally-different.txt", 20),
                ("completely-unrelated.json", 24),
            ],
        )
        .await;
    }

    #[tokio::test]
    async fn path_limit_omits_hints_only_above_boundary() {
        let path = "猫".repeat(512);
        let oversized = "猫".repeat(513);
        for (target, pool, expected, visited) in [
            (&path, vec![&*path], vec![&*path], 1),
            (&oversized, vec![&*path], vec![], 0),
            (&path, vec![&*path, &*oversized], vec![], 2),
        ] {
            let mut seen = 0;
            let candidates = pool.into_iter().inspect(|_| seen += 1);
            assert_eq!(closest_matches(target, candidates, 3, 3).await, expected);
            assert_eq!(seen, visited);
        }
    }

    #[tokio::test]
    async fn length_rejected_entries_still_yield_to_the_scheduler() {
        let matching = closest_matches("", repeat_n("long", 2), 3, 3);
        tokio::pin!(matching);
        assert_eq!(futures_util::poll!(matching.as_mut()), Poll::Pending);
        assert!(matching.await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn budget_exhaustion_discards_partial_hints_and_deadlines_interrupt_scoring() {
        use std::time::Duration;

        for (width, count, expire, visited, kept) in [
            (400, 100, false, 7, 0),
            (400, 100, true, 1, 0),
            (500, 4, false, 4, 3),
            (500, 5, false, 5, 0),
        ] {
            let target = "a".repeat(width);
            let mut seen = 0;
            let pool = repeat_n(target.as_str(), count).inspect(|_| seen += 1);
            let matching = closest_matches(&target, pool, 3, 3);
            if expire {
                let timed = timeout(Duration::from_secs(5), matching);
                tokio::pin!(timed);
                assert_eq!(futures_util::poll!(timed.as_mut()), Poll::Pending);
                advance(Duration::from_secs(6)).await;
                assert!(timed.await.is_err());
            } else {
                assert_eq!(matching.await, vec![target.as_str(); kept]);
            }
            assert_eq!(seen, visited);
        }
    }
}
