use percent_encoding::percent_decode_str;
use reqwest::{Client, Url};
use serde::Deserialize;
use tracing::warn;

use crate::lookup::{self, LookupError};

const WORKS_URL: &str = "https://api.openalex.org/works/";
const WORK_FIELDS: &str = "doi,best_oa_location,locations";
const DOI_URL_PREFIX: &str = "https://doi.org/";
const MAX_CANDIDATES: usize = 3;

#[derive(Deserialize)]
struct Work {
    doi: Option<String>,
    best_oa_location: Option<Location>,
    locations: Option<Vec<Location>>,
}

#[derive(Deserialize)]
struct Location {
    version: Option<String>,
    is_oa: Option<bool>,
    pdf_url: Option<String>,
    landing_page_url: Option<String>,
}

pub(crate) fn doi_of(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let doi_host = matches!(
        (url.scheme(), url.host_str()?),
        ("https" | "http", "doi.org") | ("https", "dx.doi.org")
    );
    let doi = percent_decode_str(url.path().strip_prefix('/')?)
        .decode_utf8()
        .ok()?;
    (doi_host && doi.starts_with("10.")).then(|| doi.into_owned())
}

fn same_doi(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok()?.host_str().map(str::to_owned)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) url: String,
    pub(crate) pdf: bool,
    pub(crate) version: Option<String>,
}

fn candidates(work: Work, doi: &str, blocked_hosts: &[String]) -> Vec<Candidate> {
    let matches = work
        .doi
        .as_deref()
        .and_then(|found| found.strip_prefix(DOI_URL_PREFIX))
        .is_some_and(|found| same_doi(found, doi));
    if !matches {
        return Vec::new();
    }
    let mut found: Vec<Candidate> = Vec::new();
    let locations = work
        .best_oa_location
        .into_iter()
        .chain(work.locations.unwrap_or_default())
        .filter(|location| location.is_oa == Some(true));
    for location in locations {
        let landing = location
            .landing_page_url
            .filter(|landing| !host_of(landing).is_some_and(|host| blocked_hosts.contains(&host)));
        let pdf = location.pdf_url.map(|url| Candidate {
            url,
            pdf: true,
            version: location.version.clone(),
        });
        let landing = landing.map(|url| Candidate {
            url,
            pdf: false,
            version: location.version,
        });
        for candidate in pdf.into_iter().chain(landing) {
            if !found.iter().any(|known| known.url == candidate.url) {
                found.push(candidate);
            }
        }
    }
    found.truncate(MAX_CANDIDATES);
    found
}

pub(crate) struct OpenAlexClient {
    http: Client,
    endpoint: Url,
}

impl OpenAlexClient {
    pub(crate) fn new(http: Client) -> Self {
        Self {
            http,
            endpoint: Url::parse(WORKS_URL).expect("valid OpenAlex works URL"),
        }
    }

    #[cfg(test)]
    crate::test_support::fixture_endpoint!(endpoint, "valid mock OpenAlex works URL");

    pub(crate) async fn open_access_urls(
        &self,
        doi: &str,
        seen: &[&str],
    ) -> Result<Option<Vec<Candidate>>, LookupError> {
        let blocked_hosts: Vec<String> = seen.iter().filter_map(|url| host_of(url)).collect();
        match self.lookup(doi).await {
            Ok(work) => {
                let found = candidates(work, doi, &blocked_hosts);
                Ok((!found.is_empty()).then_some(found))
            }
            Err(error) => {
                warn!(doi, %error, "OpenAlex lookup failed");
                Err(error)
            }
        }
    }

    async fn lookup(&self, doi: &str) -> Result<Work, LookupError> {
        let mut request = self.endpoint.clone();
        let path = format!("{}doi:{doi}", request.path());
        request.set_path(&path);
        request.query_pairs_mut().append_pair("select", WORK_FIELDS);
        lookup::get(&self.http, request).await
    }
}

#[cfg(test)]
mod tests;
