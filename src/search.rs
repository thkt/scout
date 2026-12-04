use std::{fmt, mem};

pub(crate) mod engine;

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

pub(crate) fn normalize_sources(sources: &mut Vec<SearchResult>) {
    use std::collections::{HashMap, hash_map::Entry};
    use url::Url;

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

        if matches!(key.host_str(), Some("anthropic.com" | "www.anthropic.com")) {
            const ARTICLE: &str = "/research/demystifying-evals-for-ai-agents";
            if key.path() == "/engineering/demystifying-evals-for-ai-agents" {
                key.set_path(ARTICLE);
                source.url = key.as_str().to_owned();
            }
            if let Some(query) = key.query() {
                let clean = query
                    .split('&')
                    .filter(|pair| {
                        pair.split('=').next() != Some("spm")
                            && !(key.path() == ARTICLE
                                && matches!(*pair, "curius=2107" | "a=1" | "format=txt"))
                    })
                    .collect::<Vec<_>>()
                    .join("&");
                if query != clean {
                    key.set_query((!clean.is_empty()).then_some(&clean));
                    source.url = key.as_str().to_owned();
                }
            }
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
        if let Some(query) = key.query() {
            let remaining: Vec<_> = query
                .split('&')
                .filter(|pair| {
                    let name = pair
                        .split_once('=')
                        .map_or(*pair, |(name, _)| name)
                        .to_ascii_lowercase();
                    !(english_variant.is_some() && pair.starts_with("hl="))
                        && !name.starts_with("utm_")
                        && !matches!(
                            name.as_str(),
                            "gclid" | "fbclid" | "msclkid" | "sc_channel" | "trk"
                        )
                })
                .collect();
            let query = remaining.join("&");
            key.set_query((!query.is_empty()).then_some(query.as_str()));
        }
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
