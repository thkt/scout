use std::fmt;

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
    use std::collections::HashSet;
    use url::Url;

    let mut seen = HashSet::new();
    sources.retain_mut(|source| {
        let Ok(mut key) = Url::parse(&source.url) else {
            return false;
        };
        if key.scheme() == "http" {
            key.set_scheme("https").expect("HTTP can upgrade to HTTPS");
            source.url = key.as_str().to_owned();
        } else if key.scheme() != "https" {
            return false;
        }
        if let Some(query) = key.query() {
            let remaining: Vec<_> = query
                .split('&')
                .filter(|pair| {
                    let name = pair
                        .split_once('=')
                        .map_or(*pair, |(name, _)| name)
                        .to_ascii_lowercase();
                    !name.starts_with("utm_")
                        && !matches!(
                            name.as_str(),
                            "gclid" | "fbclid" | "msclkid" | "sc_channel" | "trk"
                        )
                })
                .collect();
            let query = remaining.join("&");
            key.set_query((!query.is_empty()).then_some(query.as_str()));
        }
        seen.insert(key)
    });
}
