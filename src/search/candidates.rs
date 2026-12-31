use std::collections::HashMap;

use url::Url;

use crate::fetch::{Fetcher, PageIdentity};
use crate::search::{Lang, LocalePreference, SearchResult, normalize_sources};
use futures_util::stream::{self, StreamExt};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};
use tracing::debug;

pub(crate) async fn distinct_sources(
    sources: Vec<SearchResult>,
    lang: Lang,
    fetcher: &Fetcher,
    command_deadline: Instant,
) -> Vec<SearchResult> {
    let (sources, mut preferences) = normalize_sources(sources, lang);
    if sources.len() < 2 {
        return sources;
    }
    let (memberships, mut groups) = comparison_groups(&sources);
    if groups.is_empty() {
        return sources;
    }
    let deadline = command_deadline.min(Instant::now() + Duration::from_secs(3));
    let mut identities = vec![None; sources.len()];
    let compares_canonicals = |membership: &[usize]| {
        membership
            .iter()
            .any(|&index| groups[index].path_canonicals.is_some())
    };
    stream::iter(sources.iter().zip(&memberships).zip(&mut identities))
        .for_each_concurrent(5, |((source, membership), identity)| async move {
            if membership.is_empty() {
                return;
            }
            let url = &source.url;
            if Instant::now() >= deadline {
                debug!(%url, "duplicate check skipped: comparison deadline passed");
                return;
            }
            let lookup = fetcher.page_identity(url, compares_canonicals(membership));
            match timeout_at(deadline, lookup).await {
                Ok(Ok(page)) => *identity = Some(page),
                Ok(Err(error)) => debug!(%url, %error, "duplicate check failed"),
                Err(_) => debug!(%url, "duplicate check timed out"),
            }
        })
        .await;
    let mut ranks = duplicate_ranks(&sources, &identities, &memberships, &mut groups);
    let mut retained: Vec<Option<SearchResult>> = (0..sources.len()).map(|_| None).collect();
    for (rank, source) in sources.into_iter().enumerate() {
        let first = root(&mut ranks, rank);
        if retained[first].is_none()
            || (preferences[rank] == LocalePreference::Preferred
                && preferences[first] != LocalePreference::Preferred)
        {
            retained[first] = Some(source);
            preferences[first] = preferences[rank];
        }
    }
    retained.into_iter().flatten().collect()
}

fn slug(url: &Url) -> &str {
    url.path()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

#[derive(Default)]
struct ComparisonGroup {
    slug_only: bool,
    path_canonicals: Option<HashMap<Url, usize>>,
    destinations: HashMap<Url, usize>,
}

fn comparison_groups(sources: &[SearchResult]) -> (Vec<Vec<usize>>, Vec<ComparisonGroup>) {
    #[derive(PartialEq, Eq, Hash)]
    enum Key<'a> {
        Title(&'a str),
        Path(&'a str),
        Slug(&'a str),
    }
    let mut urls = Vec::with_capacity(sources.len());
    for (rank, source) in sources.iter().enumerate() {
        if let Ok(url) = Url::parse(&source.url) {
            urls.push((rank, url.origin(), url));
        }
    }
    let mut candidates = HashMap::with_capacity(urls.len() * 3);
    for &(rank, ref origin, ref url) in &urls {
        let title = sources[rank].title.trim();
        let last = slug(url);
        let keys = [
            (!title.is_empty()).then_some((Key::Title(title), true)),
            Some((Key::Path(url.path()), url.query().is_some())),
            (!last.is_empty()).then_some((Key::Slug(last), true)),
        ];
        for (key, eligible) in keys.into_iter().flatten() {
            let (enabled, first, others) =
                candidates
                    .entry((origin, key))
                    .or_insert((false, rank, Vec::new()));
            *enabled |= eligible;
            if *first != rank {
                others.push(rank);
            }
        }
    }

    let mut memberships = vec![Vec::new(); sources.len()];
    let mut groups = Vec::new();
    for ((_, key), (enabled, first, others)) in candidates {
        if !enabled || others.is_empty() {
            continue;
        }
        memberships[first].push(groups.len());
        for rank in others {
            memberships[rank].push(groups.len());
        }
        groups.push(ComparisonGroup {
            slug_only: matches!(key, Key::Slug(_)),
            path_canonicals: matches!(key, Key::Path(_)).then(HashMap::new),
            ..Default::default()
        });
    }
    (memberships, groups)
}

fn root(parents: &mut [usize], mut rank: usize) -> usize {
    while parents[rank] != rank {
        parents[rank] = parents[parents[rank]];
        rank = parents[rank];
    }
    rank
}

fn duplicate_ranks(
    sources: &[SearchResult],
    identities: &[Option<PageIdentity>],
    memberships: &[Vec<usize>],
    groups: &mut [ComparisonGroup],
) -> Vec<usize> {
    let pages = identities
        .iter()
        .enumerate()
        .filter_map(|(rank, page)| Some((rank, page.as_ref()?)));
    // why-not: redirects sharing only a slug need a direct hit, even when it ranks last.
    for (rank, page) in pages.clone() {
        if Url::parse(&sources[rank].url).is_ok_and(|url| url == page.final_url) {
            for &index in &memberships[rank] {
                groups[index]
                    .destinations
                    .insert(page.final_url.clone(), rank);
            }
        }
    }
    let mut parents: Vec<_> = (0..sources.len()).collect();
    for (rank, page) in pages {
        let mut merge = |prior| {
            let a = root(&mut parents, rank);
            let b = root(&mut parents, prior);
            parents[a.max(b)] = a.min(b);
        };
        for &index in &memberships[rank] {
            let group = &mut groups[index];
            if let Some(&prior) = group.destinations.get(&page.final_url) {
                merge(prior);
            } else if !group.slug_only {
                group.destinations.insert(page.final_url.clone(), rank);
            }
            if let (Some(seen), Some(url)) = (&mut group.path_canonicals, &page.canonical)
                && let Some(prior) = seen.insert(url.clone(), rank)
            {
                merge(prior);
            }
        }
    }
    parents
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{EgressMode, StaticDnsResolver};
    use crate::test_support::{
        https_fixture_client, mock_server_or_skip, mount_get, ok_after_secs, search_result,
    };
    use std::sync::Arc;
    #[test]
    fn slug_candidates_require_a_nonempty_case_sensitive_segment_on_the_same_origin() {
        let urls = [
            "https://site.example/engineering/article",
            "https://site.example/research/article/?read=full",
            "https://other.example/research/article",
            "https://site.example:8443/research/article",
            "https://site.example/notes/Article",
            "https://site.example/#first",
            "https://site.example/#second",
        ];
        let sources = urls.map(|url| search_result(url, ""));
        let (memberships, groups) = comparison_groups(&sources);
        assert_eq!(groups.len(), 1);
        assert_eq!(memberships[0], memberships[1]);
        assert_eq!(memberships[0].len(), 1);
        assert!(memberships[2..].iter().all(Vec::is_empty));
    }

    #[test]
    fn shared_canonical_keeps_distinct_versions_but_merges_query_variants() {
        let sources = [
            ("https://docs.example/dev/library/path.html", "Upcoming"),
            ("https://docs.example/3/library/path.html", "Reference"),
            ("https://docs.example/3.13/library/path.html", "Reference"),
            ("https://docs.example/3/library/path.html?full", "Full"),
        ]
        .map(|(url, title)| search_result(url, title));
        let (memberships, mut groups) = comparison_groups(&sources);
        let identities = sources.each_ref().map(|source| {
            Some(PageIdentity {
                final_url: Url::parse(&source.url).unwrap(),
                canonical: Some(Url::parse(&sources[1].url).unwrap()),
            })
        });
        let ranks = duplicate_ranks(&sources, &identities, &memberships, &mut groups);
        let retained: Vec<_> = sources
            .iter()
            .enumerate()
            .filter(|(rank, _)| ranks[*rank] == *rank)
            .map(|(_, source)| &source.url)
            .collect();
        assert_eq!(
            retained,
            [&sources[0].url, &sources[1].url, &sources[2].url]
        );
    }

    #[tokio::test]
    async fn only_query_variants_need_a_readable_body_to_be_compared() {
        let server = mock_server_or_skip!("engine::body_free_comparison");
        let unreadable = ok_after_secs(0).set_body_raw(vec![b' '; 10_000_001], "text/html");
        mount_get(&server, "/article", unreadable).await;
        let redirect = wiremock::ResponseTemplate::new(302).insert_header("Location", "/article");
        mount_get(&server, "/moved", redirect).await;
        let http = https_fixture_client(&server, &["scout-test.example"]).await;
        let fetcher = Fetcher::new(
            http,
            Arc::new(StaticDnsResolver::public()),
            EgressMode::Direct,
        );
        let article = "https://scout-test.example/article";
        let moved = "https://scout-test.example/moved";
        for (urls, expected) in [
            ([article, moved], 1),
            ([moved, "https://scout-test.example/moved?ref=feed"], 2),
        ] {
            let sources = urls.map(|url| search_result(url, "Same")).into();
            let deadline = Instant::now() + Duration::from_secs(30);
            let retained = distinct_sources(sources, Lang::Auto, &fetcher, deadline).await;
            let kept: Vec<_> = retained.iter().map(|s| s.url.as_str()).collect();
            assert_eq!(kept, urls[..expected], "{urls:?}");
        }
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    async fn unconfirmed_duplicate_checks_log_why_each_candidate_stayed() {
        let server = mock_server_or_skip!("engine::unconfirmed_duplicates");
        mount_get(&server, "/slow", ok_after_secs(2).set_body_string("late")).await;
        mount_get(&server, "/missing", wiremock::ResponseTemplate::new(404)).await;
        let http = https_fixture_client(&server, &["scout-test.example"]).await;
        let fetcher = Fetcher::new(
            http,
            Arc::new(StaticDnsResolver::public()),
            EgressMode::Direct,
        );
        let urls = [
            "https://scout-test.example/slow",
            "https://scout-test.example/missing",
        ];
        for (budget, events) in [
            (
                Duration::from_millis(500),
                &["duplicate check timed out", "duplicate check failed"][..],
            ),
            (
                Duration::ZERO,
                &["duplicate check skipped: comparison deadline passed"],
            ),
        ] {
            let retained = distinct_sources(
                urls.map(|url| search_result(url, "Same")).into(),
                Lang::Auto,
                &fetcher,
                Instant::now() + budget,
            )
            .await;
            let kept: Vec<_> = retained.iter().map(|s| s.url.as_str()).collect();
            assert_eq!(kept, urls);
            for event in events {
                assert!(logs_contain(event), "{event}");
            }
        }
    }
}
