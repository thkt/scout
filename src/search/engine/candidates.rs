use std::collections::{HashMap, HashSet};

use url::Url;

use crate::fetch::PageIdentity;
use crate::search::SearchResult;

fn slug(url: &Url) -> &str {
    url.path()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

#[derive(Default)]
pub(super) struct ComparisonGroup {
    slug_only: bool,
    canonicals: HashSet<Url>,
    direct_hit_by_destination: HashMap<Url, bool>,
}

pub(super) fn comparison_groups(
    sources: &[SearchResult],
) -> (Vec<Vec<usize>>, Vec<ComparisonGroup>) {
    #[derive(PartialEq, Eq, Hash)]
    enum Key<'a> {
        Title(&'a str),
        Path(String),
        Slug(String),
    }
    let mut candidates: HashMap<_, (bool, Vec<usize>)> = HashMap::new();
    for (rank, source) in sources.iter().enumerate() {
        let Ok(url) = Url::parse(&source.url) else {
            continue;
        };
        let title = source.title.trim();
        let last = slug(&url);
        let keys = [
            (!title.is_empty()).then_some((Key::Title(title), true)),
            Some((Key::Path(url.path().into()), url.query().is_some())),
            (!last.is_empty()).then(|| (Key::Slug(last.into()), true)),
        ];
        for (key, eligible) in keys.into_iter().flatten() {
            let (enabled, ranks) = candidates.entry((url.origin(), key)).or_default();
            *enabled |= eligible;
            ranks.push(rank);
        }
    }

    let mut memberships = vec![Vec::new(); sources.len()];
    let mut groups = Vec::new();
    for ((_, key), (enabled, ranks)) in candidates {
        if !enabled || ranks.len() < 2 {
            continue;
        }
        for rank in ranks {
            memberships[rank].push(groups.len());
        }
        groups.push(ComparisonGroup {
            slug_only: matches!(key, Key::Slug(_)),
            ..Default::default()
        });
    }
    (memberships, groups)
}

// why-not: pooling evidence across groups lets a title match with a third result merge two slug-only candidates
pub(super) fn is_duplicate(
    groups: &mut [ComparisonGroup],
    memberships: &[usize],
    original: &Url,
    identity: &PageIdentity,
) -> bool {
    let served_at_original = original == &identity.final_url;
    let canonical = identity.canonical.as_ref();
    let same_slug = canonical
        .is_some_and(|url| url.origin() == original.origin() && slug(url) == slug(original));
    let canonical_for =
        |group: &ComparisonGroup| canonical.filter(|_| !group.slug_only || same_slug);
    for &index in memberships {
        let group = &groups[index];
        let same_destination = group
            .direct_hit_by_destination
            .get(&identity.final_url)
            .is_some_and(|prior_at_destination| {
                !group.slug_only || served_at_original || *prior_at_destination
            });
        let same_canonical = canonical_for(group).is_some_and(|url| group.canonicals.contains(url));
        if same_destination || same_canonical {
            return true;
        }
    }
    for &index in memberships {
        let group = &mut groups[index];
        group
            .direct_hit_by_destination
            .entry(identity.final_url.clone())
            .or_insert(served_at_original);
        if let Some(url) = canonical_for(group) {
            group.canonicals.insert(url.clone());
        }
    }
    false
}
