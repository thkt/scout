use std::collections::BinaryHeap;

use tokio::task::yield_now;

const MAX_PATH_CHARS: usize = 512;
const MAX_DISTANCE_CELLS: usize = 1_000_000;
const DP_ROWS_PER_YIELD: usize = 16;

async fn osa_distance_chars(a: &[char], b: &[char]) -> usize {
    let m = a.len();
    let n = b.len();

    if m == 0 || n == 0 {
        return m.max(n);
    }

    let mut columns: Vec<_> = (0..=n).map(|j| [0, j, 0]).collect();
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
    let mut closest = BinaryHeap::new();
    for (index, path) in pool.into_iter().enumerate() {
        let candidate: Vec<char> = path.chars().take(MAX_PATH_CHARS + 1).collect();
        if candidate.len() > MAX_PATH_CHARS {
            return Vec::new();
        }
        if target.len().abs_diff(candidate.len()) <= max_distance {
            let cells = target.len() * candidate.len();
            let Some(remaining) = remaining_cells.checked_sub(cells) else {
                return Vec::new();
            };
            remaining_cells = remaining;
            let distance = osa_distance_chars(&target, &candidate).await;
            if distance <= max_distance {
                closest.push((distance, index, path));
                if closest.len() > top_n {
                    closest.pop();
                }
            }
        }
        yield_now().await;
    }
    closest
        .into_sorted_vec()
        .into_iter()
        .map(|(_, _, path)| path.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::iter::repeat_n;
    use std::task::Poll;
    use tokio::time::{advance, timeout};

    #[tokio::test]
    async fn scoring_yields_once_per_sixteen_nonempty_rows() {
        for rows in [0, 1, 15, 16, 17, 32, 33, MAX_PATH_CHARS] {
            for width in [0, 1, 3] {
                let a = vec!['猫'; rows];
                let b = vec!['猫'; width];
                let score = osa_distance_chars(&a, &b);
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
    async fn long_path_pool_stops_at_work_limit() {
        let target = "a".repeat(400);
        let mut visited = 0;
        let pool = repeat_n(target.as_str(), 100).inspect(|_| visited += 1);
        let matches = closest_matches(&target, pool, 3, 3).await;
        assert_eq!(visited, 7, "six distances fit; the seventh exceeds the cap");
        assert!(matches.is_empty());
    }

    #[tokio::test]
    async fn short_path_scores_match_non_overlapping_edit_scripts() {
        const ALPHABET: [char; 2] = ['a', '猫'];
        fn generate(input: &[char], prefix: &str, left: usize, outputs: &mut HashSet<String>) {
            if let Some((&first, rest)) = input.split_first() {
                generate(rest, &format!("{prefix}{first}"), left, outputs);
                if left > 0 {
                    generate(rest, prefix, left - 1, outputs);
                    for replacement in ALPHABET {
                        generate(rest, &format!("{prefix}{replacement}"), left - 1, outputs);
                    }
                    if let Some((&second, tail)) = rest.split_first() {
                        generate(tail, &format!("{prefix}{second}{first}"), left - 1, outputs);
                    }
                }
            } else {
                outputs.insert(prefix.to_owned());
            }
            if left > 0 {
                for inserted in ALPHABET {
                    generate(input, &format!("{prefix}{inserted}"), left - 1, outputs);
                }
            }
        }

        let mut words = vec![String::new()];
        let mut longest = words.clone();
        for _ in 0..4 {
            longest = longest
                .iter()
                .flat_map(|word| ALPHABET.map(|c| format!("{word}{c}")))
                .collect();
            words.extend(longest.iter().cloned());
        }
        for source in &words {
            let input: Vec<_> = source.chars().collect();
            for budget in 0..=3 {
                let mut reachable = HashSet::new();
                generate(&input, "", budget, &mut reachable);
                for target in &words {
                    let distance =
                        osa_distance_chars(&input, &target.chars().collect::<Vec<_>>()).await;
                    assert_eq!(
                        distance <= budget,
                        reachable.contains(target),
                        "{source:?} -> {target:?} within {budget}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn matches_use_the_exact_edit_distance_including_transpositions() {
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
            for limit in distance.saturating_sub(1)..=distance {
                let matches = closest_matches(target, [candidate], limit, 1).await;
                assert_eq!(
                    matches.first().map(String::as_str),
                    (limit == distance).then_some(candidate)
                );
            }
        }
    }

    #[tokio::test]
    async fn closest_matches_filters_by_distance() {
        let pool = ["ab", "abdc", "abcd", "a", "wxyz", "abce"];
        assert_eq!(
            closest_matches("abcd", pool, 3, 3).await,
            ["abcd", "abdc", "abce"]
        );
        assert_eq!(
            closest_matches("abcd", pool, 3, 6).await,
            ["abcd", "abdc", "abce", "ab", "a"]
        );
        assert_eq!(closest_matches("abcd", pool, 3, 2).await, ["abcd", "abdc"]);
    }

    #[tokio::test]
    async fn top_n_matches_a_stable_full_sort() {
        let options = [("cut", 1), ("cat", 0), ("bat", 1), ("dog", 3)];
        for first in options {
            for second in options {
                for third in options {
                    let pool = [first, second, third];
                    for threshold in [0, 1, 3] {
                        let mut sorted = pool;
                        sorted.sort_by_key(|&(_, distance)| distance);
                        for n in 0..=4 {
                            let expected: Vec<_> = sorted
                                .iter()
                                .filter(|&&(_, distance)| distance <= threshold)
                                .take(n)
                                .map(|&(path, _)| path)
                                .collect();
                            assert_eq!(
                                closest_matches("cat", pool.map(|(p, _)| p), threshold, n).await,
                                expected
                            );
                        }
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn no_qualifying_paths_returns_no_suggestions() {
        for pool in [
            &[][..],
            &["totally-different.txt", "completely-unrelated.json"],
        ] {
            assert!(
                closest_matches("REDAME.md", pool.iter().copied(), 3, 3)
                    .await
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn path_limit_omits_hints_only_above_boundary() {
        let path = "猫".repeat(512);
        assert_eq!(
            closest_matches(&path, [&*path], 3, 3).await,
            [path.as_str()]
        );
        let oversized = "猫".repeat(513);
        let mut visited = 0;
        assert!(
            closest_matches(
                &oversized,
                [&*path].into_iter().inspect(|_| visited += 1),
                3,
                3
            )
            .await
            .is_empty()
        );
        assert_eq!(visited, 0);
        assert!(
            closest_matches(&path, [&*path, &*oversized], 3, 3)
                .await
                .is_empty()
        );
        assert!(closest_matches("abcd", ["abcd"], 3, 0).await.is_empty());
    }

    #[tokio::test]
    async fn length_rejected_entries_still_yield_to_the_scheduler() {
        let matching = closest_matches("", repeat_n("long", 2), 3, 3);
        tokio::pin!(matching);
        assert_eq!(futures_util::poll!(matching.as_mut()), Poll::Pending);
        assert!(matching.await.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_interrupts_matching_in_progress() {
        use std::time::Duration;

        let target = "a".repeat(400);
        let mut visited = 0;
        {
            let pool = repeat_n(target.as_str(), 100).inspect(|_| visited += 1);
            let matching = closest_matches(&target, pool, 3, 3);
            let timed = timeout(Duration::from_secs(5), matching);
            tokio::pin!(timed);
            assert_eq!(futures_util::poll!(timed.as_mut()), Poll::Pending);
            advance(Duration::from_secs(6)).await;
            assert!(timed.await.is_err());
        }
        assert_eq!(visited, 1, "timeout must stop the in-flight pool scan");
    }
}
