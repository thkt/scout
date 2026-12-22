use std::collections::{HashMap, HashSet};

use url::Url;

use crate::fetch::{Fetcher, PageIdentity};
use crate::search::SearchResult;
use futures_util::stream::{self, StreamExt};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};
use tracing::debug;

pub(crate) async fn distinct_sources(
    sources: Vec<SearchResult>,
    fetcher: &Fetcher,
    command_deadline: Instant,
) -> Vec<SearchResult> {
    let (memberships, mut groups) = comparison_groups(&sources);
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
    sources
        .into_iter()
        .zip(memberships)
        .zip(identities)
        .filter_map(|((source, membership), identity)| {
            if let Some(identity) = identity {
                let original = Url::parse(&source.url).expect("validated search URL");
                if is_duplicate(&mut groups, &membership, &original, &identity) {
                    return None;
                }
            }
            Some(source)
        })
        .collect()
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
    path_canonicals: Option<HashSet<Url>>,
    direct_hit_by_destination: HashMap<Url, bool>,
}

fn comparison_groups(sources: &[SearchResult]) -> (Vec<Vec<usize>>, Vec<ComparisonGroup>) {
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
            path_canonicals: matches!(key, Key::Path(_)).then(HashSet::new),
            ..Default::default()
        });
    }
    (memberships, groups)
}

fn is_duplicate(
    groups: &mut [ComparisonGroup],
    memberships: &[usize],
    original: &Url,
    identity: &PageIdentity,
) -> bool {
    let served_at_original = original == &identity.final_url;
    for &index in memberships {
        let group = &groups[index];
        let same_destination = group
            .direct_hit_by_destination
            .get(&identity.final_url)
            .is_some_and(|prior_at_destination| {
                !group.slug_only || served_at_original || *prior_at_destination
            });
        let same_canonical = group
            .path_canonicals
            .as_ref()
            .zip(identity.canonical.as_ref())
            .is_some_and(|(seen, url)| seen.contains(url));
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
        if let (Some(seen), Some(url)) = (&mut group.path_canonicals, &identity.canonical) {
            seen.insert(url.clone());
        }
    }
    false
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
        let retained: Vec<_> = sources
            .iter()
            .zip(&memberships)
            .filter_map(|(source, membership)| {
                let url = Url::parse(&source.url).unwrap();
                let identity = PageIdentity {
                    final_url: url.clone(),
                    canonical: Some(Url::parse(&sources[1].url).unwrap()),
                };
                (!is_duplicate(&mut groups, membership, &url, &identity)).then_some(&source.url)
            })
            .collect();
        assert_eq!(
            retained,
            [&sources[0].url, &sources[1].url, &sources[2].url]
        );
    }

    #[tokio::test]
    async fn only_query_variants_need_a_readable_body_to_be_compared() {
        let server = mock_server_or_skip!("engine::body_free_comparison");
        let unreadable = ok_after_secs(0).set_body_bytes(vec![b' '; 10_000_001]);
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
        for (other, expected) in [
            ("https://scout-test.example/moved", 1),
            ("https://scout-test.example/article?ref=feed", 2),
        ] {
            let sources = [article, other]
                .map(|url| search_result(url, "Same"))
                .into();
            let deadline = Instant::now() + Duration::from_secs(30);
            let retained = distinct_sources(sources, &fetcher, deadline).await;
            let kept: Vec<_> = retained.iter().map(|s| s.url.as_str()).collect();
            assert_eq!(kept, [article, other][..expected], "{other}");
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
