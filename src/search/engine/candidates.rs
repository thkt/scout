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
    let mut titles = HashMap::<_, Vec<usize>>::new();
    let mut paths = HashMap::<_, (bool, Vec<usize>)>::new();
    let mut slugs = HashMap::<_, Vec<usize>>::new();
    for (rank, source) in sources.iter().enumerate() {
        let Ok(url) = Url::parse(&source.url) else {
            continue;
        };
        let title = source.title.trim();
        if !title.is_empty() {
            titles.entry((url.origin(), title)).or_default().push(rank);
        }
        let (has_query, ranks) = paths
            .entry((url.origin(), url.path().to_owned()))
            .or_default();
        *has_query |= url.query().is_some();
        ranks.push(rank);
        let last = slug(&url);
        if !last.is_empty() {
            slugs
                .entry((url.origin(), last.to_owned()))
                .or_default()
                .push(rank);
        }
    }

    let mut memberships = vec![Vec::new(); sources.len()];
    let mut groups = Vec::new();
    let title_or_path = titles.into_values().chain(
        paths
            .into_values()
            .filter_map(|(has_query, ranks)| has_query.then_some(ranks)),
    );
    for (ranks, slug_only) in title_or_path
        .map(|ranks| (ranks, false))
        .chain(slugs.into_values().map(|ranks| (ranks, true)))
    {
        if ranks.len() < 2 {
            continue;
        }
        for rank in ranks {
            memberships[rank].push(groups.len());
        }
        groups.push(ComparisonGroup {
            slug_only,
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
    let canonical_keeps_slug = identity
        .canonical
        .as_ref()
        .is_some_and(|url| url.origin() == original.origin() && slug(url) == slug(original));
    for &index in memberships {
        let group = &groups[index];
        let same_destination =
            group
                .destinations
                .get(&identity.final_url)
                .is_some_and(|prior_at_destination| {
                    !group.slug_only || served_at_original || *prior_at_destination
                });
        let same_canonical = (!group.slug_only || canonical_keeps_slug)
            && identity
                .canonical
                .as_ref()
                .is_some_and(|url| group.canonicals.contains(url));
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
        if (!group.slug_only || canonical_keeps_slug)
            && let Some(url) = &identity.canonical
        {
            group.canonicals.insert(url.clone());
        }
    }
    false
}
