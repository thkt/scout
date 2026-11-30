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

/// Upper bound on JSON response body bytes accepted from the GitHub backend.
///
/// GitHub's payloads are an order of magnitude larger than Brave/Slack:
/// `git/trees?recursive=1` is served up to GitHub's own ~7 MB
/// truncation ceiling, and `git/blobs` returns base64-inflated file content.
/// 10 MB matches `fetch.rs`'s `MAX_RESPONSE_BYTES` (the largest content scout
/// already returns) so legitimate large-repo trees and files are not rejected,
/// while still bounding the memory a hostile or runaway response can consume.
/// The match with `fetch.rs` is not enforced in code (no `github` → `fetch`
/// dependency edge is worth adding for a single shared constant); this
/// comment is the only record of the two values moving together.
const MAX_GITHUB_RESPONSE_BYTES: usize = 10_000_000;

/// HTTP client for the GitHub REST API v3.
///
/// Auth resolution order: `GITHUB_TOKEN` env → `GH_TOKEN` env → `gh auth token` CLI → unauthenticated.
/// Every `get_*` takes a [`RepoRef`], whose `owner/repo` is safe for direct URL
/// interpolation because `parse_repo` restricts both halves to `[a-zA-Z0-9._-]`.
pub(crate) struct GitHubClient {
    http: Client,
    token: Option<Redacted>,
    /// Parsed once when the client is built; every request starts from a
    /// clone of it.
    base_url: Url,
    max_retries: u32,
    /// Wall-clock source for `secs_until_ratelimit_reset`. Set at construction
    /// and read on every retry; defaults to `SystemClock`.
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

    /// Point a client built by `from_secret` at a test server and keep
    /// its token, so a test can see what the request carries.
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
            // A 403 with quota left and no Retry-After is a permission failure.
            if status == 429
                || retry_after.is_some()
                || header_number(headers, "x-ratelimit-remaining").unwrap_or(0) == 0
            {
                let retry_after = retry_after
                    .or_else(|| secs_until_ratelimit_reset(headers, self.clock.as_ref()));
                if status == 429 {
                    warn!(retry_after_secs = retry_after, "GitHub API rate limited");
                } else {
                    warn!(
                        retry_after_secs = retry_after,
                        "GitHub 403 with Retry-After or without remaining quota, treating as RateLimited (ADR-0004)"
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

    /// The ref a command reads: `ref_` when the caller gave one, otherwise the
    /// repository's default branch from `get_repo`.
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

    /// The contents endpoint answers with an object for a file and an array for
    /// a directory, so the response shape carries the answer to "was this path a
    /// file?". Deserializing into the file struct alone turns a directory into a
    /// `Decode` error, which classifies as a scout-side bug (70) — wrong for what
    /// is ordinary caller input, `repo-tree` being the step that hands directory
    /// paths to the user in the first place.
    pub(crate) async fn get_contents(
        &self,
        repo: RepoRef<'_>,
        path: &RepoPath,
        ref_: Option<&GitRef>,
    ) -> Result<ContentsResponse, GitHubError> {
        let encoded = encode_path(path.as_str());
        let query = ref_
            .map(|r| format!("?ref={}", encode_path(r.as_str())))
            .unwrap_or_default();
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

    /// The still-encoded body of a file. The contents endpoint leaves `content`
    /// empty or absent for large files, so the body then comes from the blob
    /// endpoint by `sha`; an error can only come from that blob request.
    pub(crate) async fn file_body(
        &self,
        repo: RepoRef<'_>,
        contents: &ContentsResponse,
    ) -> Result<String, GitHubError> {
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

    /// Open issues, most recently updated first. GitHub's issues endpoint also
    /// returns pull requests; they are dropped here, so the result may hold
    /// fewer than `per_page` entries.
    pub(crate) async fn get_issues(
        &self,
        repo: RepoRef<'_>,
        per_page: PerPage,
    ) -> Result<Vec<IssueInfo>, GitHubError> {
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

/// ADR-0004 Rule 2: per_page is constrained to 1..=100 at the type level rather
/// than silently clamped. 0 — which the GitHub
/// API treats as implementation-defined — is rejected for the same reason as
/// values over 100.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PerPage(u8);

impl PerPage {
    /// Compile-time validated constructor. The `assert!` panics at compile
    /// time when called from a `const` context with an out-of-range literal,
    /// and at runtime for non-`const` callers.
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

/// `API_BASE` parsed. The literal is an `https` URL, which T-GHH032 pins.
fn api_base() -> Url {
    Url::parse(API_BASE).expect("API_BASE is a valid URL literal")
}

/// Appends `path_and_query` to the path of `base_url`, splitting at the first
/// `?`. [`encode_path`] escapes `?` and `#` inside segments, so the first `?`
/// is always the one the `get_*` format string wrote.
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
        .unwrap_or_else(|| body.chars().take(200).collect())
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
