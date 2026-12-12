use serde::Serialize;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use super::FetchResult;

#[derive(Debug, Serialize)]
pub(super) struct Overlap {
    pages: [usize; 2],
    basis: &'static str,
}

fn shingles(body: &str) -> HashSet<u64> {
    if !(200..=262_144).contains(&body.len()) {
        return HashSet::new();
    }
    let chars: Vec<_> = body
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    chars
        .windows(12)
        .map(|window| {
            let mut hash = DefaultHasher::new();
            window.hash(&mut hash);
            hash.finish()
        })
        .filter(|hash| hash % 8 == 0)
        .collect()
}

fn similar(a: &HashSet<u64>, b: &HashSet<u64>) -> bool {
    if a.len().min(b.len()) < 24 {
        return false;
    }
    let shared = a.intersection(b).count();
    shared * 10 >= 9 * (a.len() + b.len() - shared)
}

pub(super) fn find(pages: &[FetchResult]) -> Vec<Overlap> {
    if pages.len() < 2 {
        return vec![];
    }
    let mut matches = Vec::new();
    let mut previous = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let Some(e) = &page.evidence else { continue };
        if page.needs_open_access_copy() || page.external_body().trim().is_empty() {
            continue;
        }
        let sketch = shingles(page.external_body());
        for (other, hash, doi, prior) in &previous {
            let basis = if *hash == e.body_sha256.as_str() {
                "identical_body"
            } else if e
                .provenance
                .doi
                .as_deref()
                .is_some_and(|d| Some(d.to_lowercase()) == *doi)
            {
                "same_doi"
            } else if similar(&sketch, prior) {
                "similar_body"
            } else {
                continue;
            };
            matches.push(Overlap {
                pages: [*other, index],
                basis,
            });
        }
        previous.push((
            index,
            e.body_sha256.as_str(),
            e.provenance.doi.as_deref().map(str::to_lowercase),
            sketch,
        ));
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn near_copies_need_substantial_distinct_shared_content() {
        let text: String = (0..200)
            .map(|n| format!("第{n}章の本文とデータ {n}\n"))
            .collect();
        let other: String = (0..200).map(|n| format!("Other content {n}\n")).collect();
        let a = shingles(&text);
        assert!(similar(&a, &shingles(&format!("署名 {text} updated"))));
        assert!(!similar(&a, &shingles(&other)));
        assert!(!similar(&shingles("short"), &shingles("short")));
    }
}
