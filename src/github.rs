mod encoding;
mod errors;
pub(crate) mod format;
mod helpers;
pub(crate) mod types;

use std::fmt::Write;

use reqwest::header::HeaderMap;
use reqwest::{Client, Url};
use serde::de::DeserializeOwned;
use tracing::{debug, info, warn};

use crate::body_limit::{read_body_capped, read_error_text};
use crate::clock::Clock;
use crate::envelope::DegradedReason;
use crate::redacted::Redacted;
#[cfg(test)]
use crate::retry::DEFAULT_MAX_RETRIES;
use crate::retry::{RetryPolicy, parse_retry_after};

pub(crate) use encoding::{EncodingHint, decode_content};
use helpers::encode_path;
pub(crate) use helpers::{
    GitRef, RepoPath, RepoRef, apply_line_range, parse_line_range, parse_pattern, parse_repo,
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
    retry: RetryPolicy,
}

impl GitHubClient {
    pub(crate) fn from_secret(http: Client, token: Option<Redacted>, retry: RetryPolicy) -> Self {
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
            retry,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_base_url(http: Client, base_url: &str, clock: Clock) -> Self {
        Self::from_secret(http, None, RetryPolicy::new(DEFAULT_MAX_RETRIES, clock))
            .at_base_url(base_url)
    }

    #[cfg(test)]
    pub(crate) fn at_base_url(mut self, base_url: &str) -> Self {
        self.base_url = Url::parse(base_url).expect("test base URL must parse");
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
        self.retry.run(|| self.get_json_once(path)).await
    }

    async fn get_json_once<T: DeserializeOwned>(&self, path: &str) -> Result<T, GitHubError> {
        debug!(path, "github API request");
        let response = self.request(path).send().await?;
        let status = response.status();
        debug!(path, status = %status, "github API response");

        if status.is_success() {
            let bytes = read_body_capped(response, MAX_GITHUB_RESPONSE_BYTES, || {
                GitHubError::ResponseTooLarge
            })
            .await?;
            return serde_json::from_slice(&bytes).map_err(|e| GitHubError::Decode(e.to_string()));
        }
        if status == 404 {
            return Err(GitHubError::NotFound(path.to_owned()));
        }
        if status == 403 || status == 429 {
            let headers = response.headers();
            let retry_after = parse_retry_after(headers, self.retry.clock);
            let quota_exhausted = header_number(headers, "x-ratelimit-remaining").unwrap_or(0) == 0;
            if status == 429 || retry_after.is_some() || quota_exhausted {
                let retry_after =
                    retry_after.or_else(|| secs_until_ratelimit_reset(headers, self.retry.clock));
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

    pub(crate) async fn get_tree(
        &self,
        repo: RepoRef<'_>,
        ref_: Option<GitRef>,
    ) -> Result<(GitRef, TreeResponse), (&'static str, GitHubError)> {
        let resolved = match ref_ {
            Some(r) => r,
            None => {
                let info = self.get_repo(repo).await.map_err(|e| ("get_repo", e))?;
                GitRef::from_api(info.default_branch)
            }
        };
        let encoded = encode_path(resolved.as_str());
        let tree = self
            .get_json(&format!("/repos/{repo}/git/trees/{encoded}?recursive=1"))
            .await
            .map_err(|e| ("get_tree", e))?;
        Ok((resolved, tree))
    }

    pub(crate) async fn get_contents(
        &self,
        repo: RepoRef<'_>,
        path: RepoPath<'_>,
        ref_: Option<&GitRef>,
    ) -> Result<ContentsResponse, GitHubError> {
        let encoded = encode_path(path.as_str());
        let mut endpoint = format!("/repos/{repo}/contents/{encoded}");
        if let Some(r) = ref_ {
            let _ = write!(endpoint, "?ref={}", encode_path(r.as_str()));
        }
        match self.get_json(&endpoint).await? {
            ContentsPayload::File(contents) => Ok(contents),
            ContentsPayload::Directory(_) => {
                Err(GitHubError::PathIsDirectory(path.as_str().to_owned()))
            }
        }
    }

    pub(crate) async fn file_body(
        &self,
        repo: RepoRef<'_>,
        contents: ContentsResponse,
    ) -> Result<String, GitHubError> {
        // source: https://docs.github.com/en/rest/repos/contents#get-repository-content
        if let Some(encoded) = contents.content.filter(|c| !c.is_empty()) {
            return Ok(encoded);
        }
        let path = format!("/repos/{repo}/git/blobs/{}", contents.sha);
        Ok(self.get_json::<BlobResponse>(&path).await?.content)
    }

    pub(crate) async fn get_readme(
        &self,
        repo: RepoRef<'_>,
    ) -> Result<ContentsResponse, GitHubError> {
        self.get_json(&format!("/repos/{repo}/readme")).await
    }

    pub(crate) async fn overview_list<T: OverviewItem>(
        &self,
        repo: RepoRef<'_>,
    ) -> Result<Vec<T>, GitHubError> {
        let mut items: Vec<T> = self.get_json(&format!("/repos/{repo}/{}", T::PATH)).await?;
        T::filter(&mut items);
        Ok(items)
    }
}

pub(crate) trait OverviewItem: DeserializeOwned {
    const PATH: &'static str;
    const LABEL: &'static str;
    const FAILURE: DegradedReason;
    fn filter(_items: &mut Vec<Self>) {}
}

impl OverviewItem for IssueInfo {
    const PATH: &'static str = "issues?state=open&sort=updated&direction=desc&per_page=5";
    const LABEL: &'static str = "issues";
    const FAILURE: DegradedReason = DegradedReason::IssuesFetchFailed;
    fn filter(items: &mut Vec<Self>) {
        items.retain(|issue| issue.pull_request.is_none());
    }
}

impl OverviewItem for PullInfo {
    const PATH: &'static str = "pulls?state=open&sort=updated&direction=desc&per_page=5";
    const LABEL: &'static str = "pull requests";
    const FAILURE: DegradedReason = DegradedReason::PullsFetchFailed;
}

impl OverviewItem for ReleaseInfo {
    const PATH: &'static str = "releases?per_page=3";
    const LABEL: &'static str = "releases";
    const FAILURE: DegradedReason = DegradedReason::ReleasesFetchFailed;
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
    use serde_json::Value;
    let parsed = serde_json::from_str::<Value>(body).inspect_err(
        |e| debug!(error = %e, "GitHub error body is not JSON, falling back to truncated text"),
    );
    if let Ok(Value::Object(mut fields)) = parsed
        && let Some(Value::String(message)) = fields.remove("message")
    {
        return message;
    }
    body.chars().take(ERROR_BODY_PREVIEW_CHARS).collect()
}

fn header_number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn secs_until_ratelimit_reset(headers: &HeaderMap, clock: Clock) -> Option<u64> {
    let reset_ts = header_number(headers, "x-ratelimit-reset")?;
    Some(reset_ts.saturating_sub(clock.now_secs()))
}

#[cfg(test)]
mod http_tests;
