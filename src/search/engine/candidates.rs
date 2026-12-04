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
    // True when a retained source was itself served at this final URL.
    destinations: HashMap<Url, bool>,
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
    let mut candidates = HashMap::new();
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
            let (enabled, ranks) = candidates
                .entry((url.origin(), key))
                .or_insert_with(|| (false, Vec::new()));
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

// Evidence belongs to the specific pair's shared group. A title match with a
// third result must not relax the requirements for two slug-only candidates.
pub(super) fn is_duplicate(
    groups: &mut [ComparisonGroup],
    memberships: &[usize],
    original: &Url,
    identity: &PageIdentity,
) -> bool {
    let served_at_original = original == &identity.final_url;
    let canonical = identity.canonical.as_ref();
    let slug_canonical =
        canonical.filter(|url| url.origin() == original.origin() && slug(url) == slug(original));
    let canonical_for = |group: &ComparisonGroup| {
        if group.slug_only {
            slug_canonical
        } else {
            canonical
        }
    };
    for &index in memberships {
        let group = &groups[index];
        let same_destination =
            group
                .destinations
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
        *group
            .destinations
            .entry(identity.final_url.clone())
            .or_default() |= served_at_original;
        if let Some(url) = canonical_for(group) {
            group.canonicals.insert(url.clone());
        }
    }
    false
}
