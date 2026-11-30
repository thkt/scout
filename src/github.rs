pub(crate) mod encoding;
mod errors;
pub(crate) mod format;
mod helpers;
pub(crate) mod types;

use std::fmt;
use std::sync::Arc;

use reqwest::header::HeaderMap;
use reqwest::{Client, Url};
use serde::de::DeserializeOwned;
use tracing::{debug, info, warn};

use crate::body_limit::{read_body_capped, read_error_text};
use crate::clock::{Clock, SystemClock};
use crate::redacted::Redacted;
#[cfg(test)]
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::retry::{parse_retry_after, retry_with_rate_limit};

use helpers::encode_path;
pub(crate) use helpers::{
    GitRef, RepoPath, RepoRef, apply_line_range, decode_content, filter_tree_entries,
    parse_line_range, parse_repo,
};
use types::{
    BlobResponse, ContentsPayload, ContentsResponse, IssueInfo, PullInfo, ReleaseInfo, RepoInfo,
    TreeResponse,
};

pub(crate) use errors::GitHubError;

const API_BASE: &str = "https://api.github.com";

const MAX_GITHUB_RESPONSE_BYTES: usize = 10_000_000;
const ERROR_BODY_PREVIEW_CHARS: usize = 200;

pub(crate) struct GitHubClient {
    http: Client,
    token: Option<Redacted>,
    base_url: Url,
    max_retries: u32,
    clock: Arc<dyn Clock>,
}

impl GitHubClient {
    pub(crate) fn from_secret(http: Client, max_retries: u32, token: Option<Redacted>) -> Self {
        if token.is_some() {
            debug!("GitHub token configured");
        } else {
            info!(
                "No GitHub token found. Rate limit: 60 req/hour. Set GITHUB_TOKEN or run `gh auth login`."
            );
        }
        Self {
            http,
            token,
            base_url: api_base(),
            max_retries,
            clock: Arc::new(SystemClock),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_base_url(http: Client, base_url: &str) -> Self {
        Self {
            http,
            token: None,
            base_url: Url::parse(base_url).expect("test base URL must parse"),
            max_retries: DEFAULT_MAX_RETRIES,
            clock: Arc::new(SystemClock),
        }
    }

    #[cfg(test)]
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.base_url = Url::parse(base_url).expect("test base URL must parse");
        self
    }

    pub(crate) fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    fn request(&self, path: &str) -> reqwest::RequestBuilder {
        let mut req = self
            .http
            .get(request_url(&self.base_url, path))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(ref token) = self.token {
            req = req.header("Authorization", format!("Bearer {}", token.expose()));
        }
        req
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, GitHubError> {
        retry_with_rate_limit(
            || self.get_json_once(path),
            self.max_retries,
            GitHubError::classify,
        )
        .await
    }

    async fn get_json_once<T: DeserializeOwned>(&self, path: &str) -> Result<T, GitHubError> {
        debug!(path, "github API request");
        let response = self.request(path).send().await?;
        let status = response.status();
        debug!(path, status = %status, "github API response");

        if status.is_success() {
            let bytes = read_body_capped(
                response,
                MAX_GITHUB_RESPONSE_BYTES,
                || GitHubError::ResponseTooLarge,
                GitHubError::from,
            )
            .await?;
            return serde_json::from_slice(&bytes).map_err(|e| GitHubError::Decode(e.to_string()));
        }
        if status == 404 {
            return Err(GitHubError::NotFound(path.to_owned()));
        }
        if status == 403 || status == 429 {
            let headers = response.headers();
            let retry_after = parse_retry_after(headers, self.clock.as_ref());
            let quota_exhausted = header_number(headers, "x-ratelimit-remaining").unwrap_or(0) == 0;
            if status == 429 || retry_after.is_some() || quota_exhausted {
                let retry_after = retry_after
                    .or_else(|| secs_until_ratelimit_reset(headers, self.clock.as_ref()));
                if status == 429 {
                    warn!(retry_after_secs = retry_after, "GitHub API rate limited");
                } else {
                    warn!(
                        retry_after_secs = retry_after,
                        "GitHub 403 with Retry-After or without remaining quota, treating as RateLimited"
                    );
                }
                return Err(GitHubError::RateLimited { retry_after });
            }
        }

        let body = read_error_text(response).await.unwrap_or_else(|_| {
            if status == 403 {
                String::new()
            } else {
                format!("HTTP {status}")
            }
        });
        let message = extract_error_message(&body);
        Err(if status == 403 {
            GitHubError::Forbidden(message)
        } else {
            GitHubError::Api {
                code: status.as_u16(),
                message,
            }
        })
    }

    pub(crate) async fn get_repo(&self, repo: RepoRef<'_>) -> Result<RepoInfo, GitHubError> {
        self.get_json(&format!("/repos/{repo}")).await
    }

    pub(crate) async fn resolve_ref(
        &self,
        repo: RepoRef<'_>,
        ref_: Option<&GitRef>,
    ) -> Result<GitRef, GitHubError> {
        match ref_ {
            Some(r) => Ok(r.clone()),
            None => Ok(GitRef::from_api(self.get_repo(repo).await?.default_branch)),
        }
    }

    pub(crate) async fn get_tree(
        &self,
        repo: RepoRef<'_>,
        ref_: &GitRef,
    ) -> Result<TreeResponse, GitHubError> {
        let ref_ = encode_path(ref_.as_str());
        self.get_json(&format!("/repos/{repo}/git/trees/{ref_}?recursive=1"))
            .await
    }

    pub(crate) async fn get_contents(
        &self,
        repo: RepoRef<'_>,
        path: &RepoPath,
        ref_: Option<&GitRef>,
    ) -> Result<ContentsResponse, GitHubError> {
        let encoded = encode_path(path.as_str());
        let query = ref_.map_or_default(|r| format!("?ref={}", encode_path(r.as_str())));
        match self
            .get_json(&format!("/repos/{repo}/contents/{encoded}{query}"))
            .await?
        {
            ContentsPayload::File(contents) => Ok(contents),
            ContentsPayload::Directory(_) => {
                Err(GitHubError::PathIsDirectory(path.as_str().to_owned()))
            }
        }
    }

    pub(crate) async fn file_body(
        &self,
        repo: RepoRef<'_>,
        contents: &ContentsResponse,
    ) -> Result<String, GitHubError> {
        // source: https://docs.github.com/en/rest/repos/contents#get-repository-content
        match contents.content.as_ref().filter(|c| !c.is_empty()) {
            Some(encoded) => Ok(encoded.clone()),
            None => Ok(self.get_blob(repo, &contents.sha).await?.content),
        }
    }

    async fn get_blob(&self, repo: RepoRef<'_>, sha: &str) -> Result<BlobResponse, GitHubError> {
        self.get_json(&format!("/repos/{repo}/git/blobs/{sha}"))
            .await
    }

    pub(crate) async fn get_readme(
        &self,
        repo: RepoRef<'_>,
    ) -> Result<ContentsResponse, GitHubError> {
        self.get_json(&format!("/repos/{repo}/readme")).await
    }

    pub(crate) async fn get_issues(
        &self,
        repo: RepoRef<'_>,
        per_page: PerPage,
    ) -> Result<Vec<IssueInfo>, GitHubError> {
        // source: https://docs.github.com/en/rest/issues/issues#list-repository-issues
        let issues: Vec<IssueInfo> = self
            .get_json(&format!(
                "/repos/{repo}/issues?state=open&sort=updated&direction=desc&per_page={per_page}"
            ))
            .await?;
        Ok(issues
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .collect())
    }

    pub(crate) async fn get_pulls(
        &self,
        repo: RepoRef<'_>,
        per_page: PerPage,
    ) -> Result<Vec<PullInfo>, GitHubError> {
        self.get_json(&format!(
            "/repos/{repo}/pulls?state=open&sort=updated&direction=desc&per_page={per_page}"
        ))
        .await
    }

    pub(crate) async fn get_releases(
        &self,
        repo: RepoRef<'_>,
        per_page: PerPage,
    ) -> Result<Vec<ReleaseInfo>, GitHubError> {
        self.get_json(&format!("/repos/{repo}/releases?per_page={per_page}"))
            .await
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PerPage(u8);

impl PerPage {
    pub(crate) const fn new(value: u8) -> Self {
        assert!(
            value >= 1 && value <= 100,
            "PerPage must be 1..=100 (GitHub API limit)"
        );
        Self(value)
    }
}

impl fmt::Display for PerPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

fn api_base() -> Url {
    Url::parse(API_BASE).expect("API_BASE is a valid URL literal")
}

fn request_url(base_url: &Url, path_and_query: &str) -> Url {
    let (path, query) = path_and_query
        .split_once('?')
        .map_or((path_and_query, None), |(path, query)| (path, Some(query)));
    let mut url = base_url.clone();
    url.set_path(&format!("{}{path}", base_url.path().trim_end_matches('/')));
    url.set_query(query);
    url
}

fn extract_error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .inspect_err(
            |e| debug!(error = %e, "GitHub error body is not JSON, falling back to truncated text"),
        )
        .ok()
        .and_then(|v| v["message"].as_str().map(String::from))
        .unwrap_or_else(|| body.chars().take(ERROR_BODY_PREVIEW_CHARS).collect())
}

fn header_number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn secs_until_ratelimit_reset(headers: &HeaderMap, clock: &dyn Clock) -> Option<u64> {
    let reset_ts = header_number(headers, "x-ratelimit-reset")?;
    Some(reset_ts.saturating_sub(clock.now_secs()))
}

#[cfg(test)]
mod http_tests;
