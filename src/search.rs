mod candidates;
pub(crate) use candidates::distinct_sources;
use std::fmt;
use std::time::Duration;

use url::{Url, form_urlencoded};

#[derive(Debug, Default, serde::Serialize)]
pub(crate) struct SearchResults<'q> {
    pub(crate) query: &'q str,
    pub(crate) queries: &'q [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) objective: Option<&'q str>,
    pub(crate) sources: Vec<SearchResult>,
}

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(clap::ValueEnum, Clone, Copy)]
#[cfg_attr(test, derive(Debug))]
pub(crate) enum Lang {
    Ja,
    En,
    Auto,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Parallel,
    Brave,
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Parallel => "Parallel",
            Self::Brave => "Brave",
        })
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub(crate) struct SearchResult {
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description: String,
}

pub(crate) fn is_search_url_line(url: &str) -> bool {
    !url.is_empty() && !url.contains(['\r', '\n'])
}

fn retain_query(url: &mut Url, keep_name: impl Fn(&str) -> bool) -> bool {
    let Some(raw) = url.query() else { return false };
    if raw.is_empty() {
        url.set_query(None);
        return false;
    }
    let keep = |pair: &str| {
        let name = pair.split_once('=').map_or(pair, |(name, _)| name);
        form_urlencoded::parse(name.as_bytes())
            .next()
            .is_none_or(|(decoded, _)| keep_name(&decoded))
    };
    if raw.split('&').all(&keep) {
        return false;
    }
    let kept = raw
        .split('&')
        .filter(|pair| keep(pair))
        .collect::<Vec<_>>()
        .join("&");
    url.set_query((!kept.is_empty()).then_some(&kept));
    true
}

pub(crate) fn normalize_sources(
    candidates: impl IntoIterator<Item = SearchResult>,
) -> Vec<SearchResult> {
    use std::collections::{HashMap, hash_map::Entry};

    let mut replaceable_japanese_ranks = HashMap::new();
    let mut sources = Vec::new();
    for mut source in candidates {
        let Ok(mut key) = Url::parse(&source.url) else {
            continue;
        };
        if key.scheme() == "http" {
            key.set_scheme("https").expect("HTTP can upgrade to HTTPS");
            source.url = key.as_str().to_owned();
        } else if key.scheme() != "https" {
            continue;
        }

        let anthropic = matches!(key.host_str(), Some("anthropic.com" | "www.anthropic.com"));
        let aws = key.host_str() == Some("aws.amazon.com");
        if retain_query(&mut key, |name| {
            let lowercase = name.to_ascii_lowercase();
            !(anthropic && name == "spm")
                && !(aws
                    && (matches!(lowercase.as_str(), "nc1" | "nc2" | "hp")
                        || lowercase.starts_with("sc_")))
                && !lowercase.starts_with("utm_")
                && !matches!(
                    lowercase.as_str(),
                    "gclid" | "fbclid" | "msclkid" | "sc_channel" | "trk"
                )
        }) {
            source.url = key.as_str().to_owned();
        }
        let mut english_variant = None;
        if matches!(
            key.host_str(),
            Some("cloud.google.com" | "docs.cloud.google.com")
        ) {
            let mut locales = key.query_pairs().filter(|(name, _)| name == "hl");
            english_variant = match (locales.next(), locales.next()) {
                (None, _) => Some(true),
                (Some((_, locale)), None) if locale == "en" || locale == "ja" => {
                    Some(locale == "en")
                }
                _ => None,
            };
            if english_variant.is_some() {
                retain_query(&mut key, |name| name != "hl");
            }
        }
        match replaceable_japanese_ranks.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert((english_variant == Some(false)).then_some(sources.len()));
                sources.push(source);
            }
            Entry::Occupied(mut slot) => {
                if english_variant == Some(true)
                    && let Some(rank) = slot.get_mut().take()
                {
                    sources[rank] = source;
                }
            }
        }
    }
    sources
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::search_result;

    fn urls(host: &str, queries: &[&str]) -> Vec<String> {
        let rows = queries
            .iter()
            .map(|query| search_result(format!("https://{host}/doc?{query}"), ""));
        normalize_sources(rows)
            .into_iter()
            .map(|row| row.url)
            .collect()
    }

    #[test]
    fn encoded_tracking_names_are_removed_without_changing_rank_or_reencoding_retained_pairs() {
        let spelling = "q=a+b&q=a%20b&path=%2f";
        for tracker in [
            "%75tm_source",
            "%67clid",
            "FB%43LID",
            "ms%63lkid",
            "sc%5fchannel",
            "tr%6B",
        ] {
            let tracked = format!("{spelling}&{tracker}=ignored");
            assert_eq!(
                urls("example.com", &[&tracked, spelling]),
                [format!("https://example.com/doc?{spelling}")]
            );
            assert_eq!(
                urls("example.com", &[&format!("{tracker}=only")]),
                ["https://example.com/doc"]
            );
        }
        assert_eq!(
            urls("anthropic.com", &[&format!("%73pm=x&{spelling}"), spelling]),
            [format!("https://anthropic.com/doc?{spelling}")]
        );
    }

    #[test]
    fn aws_site_tracking_names_are_removed_only_on_aws_amazon_com() {
        for tracker in [
            "nc1=h_ls",
            "nc2=h_prod_fs_ergo",
            "hp=rei-26-ln",
            "sc_icampaign=x",
            "NC2=a",
            "SC_ICAMPAIGN=x",
        ] {
            assert_eq!(
                urls("aws.amazon.com", &[tracker]),
                ["https://aws.amazon.com/doc"]
            );
        }
        assert_eq!(
            urls("aws.amazon.com", &["nc2=h_dsc_ex_s2", "hp=rei-26-ln"]),
            ["https://aws.amazon.com/doc"]
        );
        assert_eq!(
            urls("aws.amazon.com", &["id=1&nc2=a"]),
            ["https://aws.amazon.com/doc?id=1"]
        );
        for host in ["example.com", "docs.aws.amazon.com", "www.aws.amazon.com"] {
            assert_eq!(
                urls(host, &["hp=1", "nc2=a"]),
                [
                    format!("https://{host}/doc?hp=1"),
                    format!("https://{host}/doc?nc2=a")
                ]
            );
        }
    }

    #[test]
    fn aws_campaign_cleanup_preserves_similar_names_values_and_the_first_rank() {
        let kept = "q=nc2&q=a+b&q=a%20b&path=%2f&nc20=1&hpx=2&sc=x&%256ec2=y";
        let tracked = format!("http://aws.amazon.com/doc?{kept}&N%632=x&%53c_source=y");
        let clean = format!("https://aws.amazon.com/doc?{kept}");
        let sources = normalize_sources([
            search_result(tracked, "first"),
            search_result("https://example.com/other", "second"),
            search_result(&clean, "duplicate"),
        ]);
        assert_eq!(
            sources,
            [
                search_result(clean, "first"),
                search_result("https://example.com/other", "second")
            ]
        );
    }

    #[test]
    fn only_one_recognized_google_locale_is_eligible_for_replacement() {
        for query in [
            "hl=ja&%68l=en",
            "%68l=fr",
            "HL=ja",
            "%2568l=ja",
            "%68+l=ja",
            "%ZZhl=ja",
        ] {
            let pair = [query, "hl=en"];
            for host in ["cloud.google.com", "other.example"] {
                assert_eq!(
                    urls(host, &pair),
                    pair.map(|q| format!("https://{host}/doc?{q}"))
                );
            }
        }
    }
}
