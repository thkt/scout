use std::time::Duration;
use std::{fmt, mem};

use crate::redacted::Redacted;
use crate::retry::RetryPolicy;
use reqwest::{Client, Method, Url};
use url::form_urlencoded;

pub(crate) mod engine;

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

pub(crate) struct SearchClient {
    pub(crate) provider: Provider,
    http: Client,
    api_key: Redacted,
    url: Url,
    pub(crate) retry: RetryPolicy,
}

impl SearchClient {
    pub(crate) fn new(
        provider: Provider,
        http: Client,
        api_key: Redacted,
        retry: RetryPolicy,
        url: &str,
    ) -> Self {
        Self {
            provider,
            http,
            api_key,
            retry,
            url: Url::parse(url).expect("valid search endpoint"),
        }
    }

    pub(crate) fn request<'a>(
        &self,
        query: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> reqwest::RequestBuilder {
        let mut url = self.url.clone();
        for (name, value) in query {
            url.query_pairs_mut().append_pair(name, value);
        }
        let (method, key_header, json_header) = match self.provider {
            Provider::Brave => (Method::GET, "X-Subscription-Token", "Accept"),
            Provider::Parallel => (Method::POST, "x-api-key", "Content-Type"),
        };
        self.http
            .request(method, url)
            .header(key_header, self.api_key.expose())
            .header(json_header, "application/json")
            .timeout(REQUEST_TIMEOUT)
    }
}

impl fmt::Debug for SearchClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self.provider {
            Provider::Brave => "BraveClient",
            Provider::Parallel => "ParallelClient",
        };
        f.debug_struct(name)
            .field("base_url", &self.url.as_str())
            .field("max_retries", &self.retry.max_retries)
            .field("api_key", &"<redacted>")
            .finish_non_exhaustive()
    }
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

// Filtering raw pairs preserves the spelling and order of every retained parameter.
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

pub(crate) fn normalize_sources(sources: &mut Vec<SearchResult>) {
    use std::collections::{HashMap, hash_map::Entry};

    // Only a Japanese result can still be replaced at its original rank.
    let mut replaceable_ranks = HashMap::new();
    let candidates = mem::take(sources);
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

        if matches!(key.host_str(), Some("anthropic.com" | "www.anthropic.com"))
            && retain_query(&mut key, |name| name != "spm")
        {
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
        }
        retain_query(&mut key, |name| {
            let locale = english_variant.is_some() && name == "hl";
            let name = name.to_ascii_lowercase();
            !locale
                && !name.starts_with("utm_")
                && !matches!(
                    name.as_str(),
                    "gclid" | "fbclid" | "msclkid" | "sc_channel" | "trk"
                )
        });
        match replaceable_ranks.entry((key, english_variant.is_some())) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(host: &str, queries: &[&str]) -> Vec<String> {
        let mut rows = queries
            .iter()
            .map(|query| SearchResult {
                url: format!("https://{host}/doc?{query}"),
                title: String::new(),
                description: String::new(),
            })
            .collect();
        normalize_sources(&mut rows);
        rows.into_iter().map(|row| row.url).collect()
    }

    #[test]
    fn encoded_tracking_names_do_not_change_rank_or_reencode_retained_pairs() {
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
                [format!("https://example.com/doc?{tracked}")]
            );
        }
        assert_eq!(
            urls("anthropic.com", &[&format!("%73pm=x&{spelling}"), spelling]),
            [format!("https://anthropic.com/doc?{spelling}")]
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
