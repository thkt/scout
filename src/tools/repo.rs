//! `Scout` repository commands: tree listing, file read, and overview.

use std::time::Duration;

use tokio::time::timeout;
use tracing::{info, warn};

use crate::envelope::{CommandOutput, Degradation, DegradedReason};
use crate::github::format::Overview;
use crate::github::{self, GitHubClient, PerPage, RepoRef};

use super::errors::OverviewList;
use super::params::{RepoOverviewParams, RepoReadParams, RepoTreeParams};
use super::{Scout, ScoutError, input, typo};

const OVERVIEW_ITEMS: PerPage = PerPage::new(5);
const OVERVIEW_RELEASES: PerPage = PerPage::new(3);

impl Scout {
    pub(super) async fn repo_tree(
        &self,
        params: RepoTreeParams,
    ) -> Result<CommandOutput, ScoutError> {
        let [repository] =
            input::resolve([(params.repository, "repository", "<OWNER/REPO>")]).await?;

        let repo = github::parse_repo(&repository)?;

        info!(repository = %repository, "repo_tree");

        // Reject invalid paths and refs before token resolution or network requests.
        if let Some(ref p) = params.path {
            github::validate_path(p)?;
        }
        if let Some(ref r) = params.ref_ {
            github::validate_ref(r)?;
        }

        let github = self.github().await;

        let ref_ = match params.ref_ {
            Some(r) => r,
            None => github.get_repo(repo).await?.default_branch,
        };

        let tree = github.get_tree(repo, &ref_).await?;

        let filtered = github::filter_tree_entries(
            &tree.tree,
            params.path.as_deref(),
            params.pattern.as_deref(),
        )?;

        let markdown = github::format::format_tree(repo, &ref_, &filtered, tree.truncated);
        let data = serde_json::json!({
            "owner": repo.owner(),
            "repo": repo.name(),
            "ref": ref_,
            "entries": filtered,
            "truncated": tree.truncated,
        });

        info!(files = filtered.len(), "repo_tree complete");
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn repo_read(
        &self,
        params: RepoReadParams,
    ) -> Result<CommandOutput, ScoutError> {
        let [repository, path] = input::resolve([
            (params.repository, "repository", "<OWNER/REPO>"),
            (params.path, "path", "<FILE_PATH>"),
        ])
        .await?;

        let repo = github::parse_repo(&repository)?;

        info!(repository = %repository, path = %path, "repo_read");

        github::validate_path(&path)?;
        if let Some(ref r) = params.ref_ {
            github::validate_ref(r)?;
        }
        // Line-range syntax needs no file data; reject it before fetching content.
        let line_range = params
            .lines
            .as_deref()
            .map(github::parse_line_range)
            .transpose()?;

        let github = self.github().await;

        let contents = match github
            .get_contents(repo, &path, params.ref_.as_deref())
            .await
        {
            Ok(c) => c,
            Err(github::GitHubError::NotFound(_)) => {
                let mut err = ScoutError::from(github::GitHubError::NotFound(path.clone()));
                if self.not_found_candidates {
                    let candidates =
                        collect_path_candidates(github, repo, params.ref_.as_deref(), &path).await;
                    if !candidates.is_empty() {
                        err = err.with_candidates(candidates);
                    }
                }
                return Err(err);
            }
            Err(e) => return Err(ScoutError::from(e)),
        };

        let hint = params.encoding.as_deref();
        let decode_result =
            if let Some(encoded) = contents.content.as_ref().filter(|c| !c.is_empty()) {
                github::decode_content(encoded, hint)?
            } else {
                let blob = github.get_blob(repo, &contents.sha).await?;
                github::decode_content(&blob.content, hint)?
            };
        let encoding_label = match decode_result.source {
            github::encoding::DetectionSource::Detected if decode_result.encoding == "utf-8" => {
                None
            }
            _ => Some(decode_result.encoding.clone()),
        };
        let raw = decode_result.text;

        let (start, end) = line_range.unwrap_or((1, None));
        let (total, content) = github::apply_line_range(&raw, start, end);

        let markdown =
            github::format::format_file_content(&path, total, &content, encoding_label.as_deref());
        let data = serde_json::json!({
            "path": path,
            "total_lines": total,
            "content": content,
            "encoding": encoding_label,
        });

        info!(path = %path, lines = total, "repo_read complete");
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn repo_overview(
        &self,
        params: RepoOverviewParams,
    ) -> Result<CommandOutput, ScoutError> {
        let [repository] =
            input::resolve([(params.repository, "repository", "<OWNER/REPO>")]).await?;

        let repo = github::parse_repo(&repository)?;

        info!(repository = %repository, "repo_overview");

        let github = self.github().await;

        // Verify repo exists first: a 404 here avoids 4 wasted parallel API calls.
        let repository = github.get_repo(repo).await?;

        let mut degradation = Degradation::default();
        let (readme, issues, pulls, releases) = tokio::join!(
            fetch_readme(github, repo, &mut degradation),
            github.get_issues(repo, OVERVIEW_ITEMS),
            github.get_pulls(repo, OVERVIEW_ITEMS),
            github.get_releases(repo, OVERVIEW_RELEASES),
        );
        let overview = Overview {
            repository,
            readme,
            issues: OverviewList::Issues.items(issues, &mut degradation),
            pulls: OverviewList::Pulls.items(pulls, &mut degradation),
            releases: OverviewList::Releases.items(releases, &mut degradation),
            degradation,
        };
        let markdown = overview.markdown();
        let data = super::query::to_data_value(&overview, "repository overview")?;
        info!(
            issues = overview.issues.len(),
            pulls = overview.pulls.len(),
            releases = overview.releases.len(),
            has_readme = overview.readme.is_some(),
            "repo_overview complete"
        );
        Ok(CommandOutput::with_degradation(
            markdown,
            data,
            overview.degradation,
        ))
    }
}

/// Budget for best-effort not-found hints, including tree lookup and matching.
/// Visible to the config test that checks the outer GitHub timeout exceeds it.
pub(super) const CANDIDATE_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

const CANDIDATE_MAX_DISTANCE: usize = 3;
const CANDIDATE_TOP_N: usize = 3;

/// Omit hints on API failure, timeout, a truncated tree, or tree/matching
/// work-cap exhaustion.
async fn collect_path_candidates(
    github: &GitHubClient,
    repo: RepoRef<'_>,
    ref_: Option<&str>,
    target: &str,
) -> Vec<String> {
    let fut = async {
        let resolved_ref = match ref_ {
            Some(r) => r.to_owned(),
            None => match github.get_repo(repo).await {
                Ok(info) => info.default_branch,
                Err(e) => {
                    warn!(%e, "candidate fetch: get_repo failed");
                    return Vec::new();
                }
            },
        };
        let tree = match github.get_tree(repo, &resolved_ref).await {
            Ok(t) => t,
            Err(e) => {
                warn!(%e, "candidate fetch: get_tree failed");
                return Vec::new();
            }
        };
        if tree.truncated {
            return Vec::new();
        }
        // Count all entries, including directories, before the lazy blob filter:
        // otherwise an arbitrarily large directory-only tree is one sync scan.
        if tree.tree.len() > typo::MAX_POOL_ENTRIES {
            return Vec::new();
        }
        let entries = tree
            .tree
            .iter()
            .filter(|e| matches!(e.entry_type, github::types::EntryType::Blob))
            .map(|e| e.path.as_str());
        typo::closest_matches(target, entries, CANDIDATE_MAX_DISTANCE, CANDIDATE_TOP_N).await
    };
    timeout(CANDIDATE_FETCH_TIMEOUT, fut)
        .await
        .unwrap_or_default()
}

/// Fetch, recover the blob body and decode in one branch of the overview join.
async fn fetch_readme(
    github: &GitHubClient,
    repo: RepoRef<'_>,
    degradation: &mut Degradation,
) -> Option<String> {
    let mut failed = |note: &str, reason| {
        degradation.push(note.to_owned(), reason);
        None
    };
    let entry = match github.get_readme(repo).await {
        Ok(entry) => entry,
        Err(github::GitHubError::NotFound(_)) => return None,
        Err(e) => {
            warn!(%e, "failed to fetch README");
            return failed("Could not fetch README", DegradedReason::ReadmeFetchFailed);
        }
    };
    let encoded = match entry.content.filter(|body| !body.is_empty()) {
        Some(content) => content,
        None => match github.get_blob(repo, &entry.sha).await {
            Ok(blob) if blob.content.is_empty() => return None,
            Ok(blob) => blob.content,
            Err(e) => {
                warn!(%e, "failed to fetch README blob");
                return failed(
                    "README could not be fetched",
                    DegradedReason::ReadmeBlobFetchFailed,
                );
            }
        },
    };
    match github::decode_content(&encoded, None) {
        Ok(result) => Some(result.text),
        Err(e) => {
            warn!(%e, "failed to decode README");
            failed(
                "README could not be decoded",
                DegradedReason::ReadmeDecodeFailed,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::try_spawn_mock_server;
    use crate::tools::test_helpers::{mount_repo_info, scout_with_github};
    use crate::tools::{Command, ScoutBuilder};
    use std::array;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, ResponseTemplate};

    /// [T-TS040] Repo-read preserves ranked small-tree hints and not-found output;
    /// long-path work, raw tree limits (including directories) and a truncated
    /// tree omit hints.
    #[tokio::test]
    async fn repo_read_not_found_preserves_contract_with_bounded_candidates() {
        let Some(server) = try_spawn_mock_server("repo_read_bounded_candidates").await else {
            return;
        };
        Mock::given(method("GET"))
            .and(path_regex(r"^/repos/owner/repo/contents/"))
            .respond_with(ResponseTemplate::new(404))
            .expect(4)
            .mount(&server)
            .await;

        let blob = |p: &str| serde_json::json!({"path": p, "type": "blob"});
        let small = vec![
            serde_json::json!({"path": "REDME.md", "type": "tree"}),
            blob("REDXX.md"),
            blob("README.md"),
            blob("REDAME.md"),
            blob("REDME.mx"),
            blob("totally-different.txt"),
        ];
        let long_path = "a".repeat(400);
        let long = vec![blob(&long_path); 100];
        let mut large = vec![blob("README.md")];
        large.extend(
            (0..4_096)
                .map(|i| serde_json::json!({"path": format!("directory-{i}"), "type": "tree"})),
        );

        let scout = scout_with_github("http://localhost:0", &server.uri());
        for (ref_, target, tree, truncated, candidates) in [
            (
                "small",
                "REDME.md",
                small.clone(),
                false,
                Some(vec!["README.md", "REDAME.md", "REDME.mx"]),
            ),
            ("long", long_path.as_str(), long, false, None),
            ("large", "REDME.md", large, false, None),
            ("truncated", "REDME.md", small, true, None),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/repos/owner/repo/git/trees/{ref_}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "tree": tree,
                    "truncated": truncated
                })))
                .expect(1)
                .mount(&server)
                .await;
            let err = scout
                .run(super::super::Command::RepoRead(RepoReadParams {
                    repository: Some("owner/repo".into()),
                    path: Some(target.into()),
                    ref_: Some(ref_.into()),
                    lines: None,
                    encoding: None,
                }))
                .await
                .unwrap_err();
            assert_eq!(err.exit_code(), 66, "{ref_}");
            let mut expected = serde_json::json!({
                "error": {
                    "code": "NOT_FOUND",
                    "message": format!("Not found: {target}"),
                    "next_step": "Check that the repository or path exists, and that you have access",
                    "retryable": false
                }
            });
            if let Some(candidates) = candidates {
                expected["error"]["candidates"] = serde_json::json!(candidates);
            }
            let actual: serde_json::Value =
                serde_json::from_str(&crate::render_json_error(&err)).unwrap();
            assert_eq!(actual, expected, "{ref_}");
            assert_eq!(
                err.to_string(),
                format!(
                    "Not found: {target} — Check that the repository or path exists, and that you have access"
                )
            );
        }
    }

    /// [T-TS041] Only the JSON envelope renders not-found candidates (DR-0010),
    /// so a run that cannot show them must not spend the repo and tree requests.
    #[tokio::test]
    async fn repo_read_not_found_skips_candidate_lookup_when_candidates_are_not_rendered() {
        let Some(server) = try_spawn_mock_server("repo_read_skips_candidates").await else {
            return;
        };
        Mock::given(method("GET"))
            .and(path_regex(r"^/repos/owner/repo/contents/"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/owner/repo"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"default_branch": "main"})),
            )
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/repos/owner/repo/git/trees/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tree": [{"path": "README.md", "type": "blob"}],
                "truncated": false
            })))
            .expect(0)
            .mount(&server)
            .await;

        let scout = ScoutBuilder::for_test()
            .with_github_endpoint(&server.uri())
            .with_not_found_candidates(false)
            .build();
        let err = scout
            .run(super::super::Command::RepoRead(RepoReadParams {
                repository: Some("owner/repo".into()),
                path: Some("REDME.md".into()),
                ref_: None,
                lines: None,
                encoding: None,
            }))
            .await
            .unwrap_err();
        assert_eq!(err.exit_code(), 66);
        assert!(err.candidates().is_empty(), "{:?}", err.candidates());
    }

    /// Exercise the public command with fixed GitHub responses. Match every
    /// query and count every request, including any unexpected blob lookup.
    async fn run_overview(
        readme: ResponseTemplate,
        blob: Option<ResponseTemplate>,
        lists: [ResponseTemplate; 3],
    ) -> Option<CommandOutput> {
        let server = try_spawn_mock_server("tools::repo::overview").await?;
        mount_repo_info(&server).await;
        let [issues, pulls, releases] = lists;
        let expected_requests = 5 + usize::from(blob.is_some());
        for (endpoint, response) in [
            ("readme", Some(readme)),
            ("git/blobs/readme", blob),
            (
                "issues?state=open&sort=updated&direction=desc&per_page=5",
                Some(issues),
            ),
            (
                "pulls?state=open&sort=updated&direction=desc&per_page=5",
                Some(pulls),
            ),
            ("releases?per_page=3", Some(releases)),
        ] {
            if let Some(response) = response {
                let (section, query) = endpoint
                    .split_once('?')
                    .map_or((endpoint, None), |(section, q)| (section, Some(q)));
                Mock::given(method("GET"))
                    .and(path(format!("/repos/owner/repo/{section}")))
                    .and(move |req: &wiremock::Request| req.url.query() == query)
                    .respond_with(response)
                    .expect(1)
                    .mount(&server)
                    .await;
            }
        }
        let output = scout_with_github(&server.uri(), &server.uri())
            .run(Command::RepoOverview(RepoOverviewParams {
                repository: Some("owner/repo".into()),
            }))
            .await
            .unwrap();
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            expected_requests
        );
        Some(output)
    }

    /// [T-TS032] [T-TS037] [T-TS038] The command returns the same filtered
    /// issues and fixed failure notes in both output modes.
    #[tokio::test]
    async fn repo_overview_sections_match_in_markdown_and_json() {
        use serde_json::json;
        let real = json!({"number":1,"title":"Real issue","html_url":"https://github.com/owner/repo/issues/1","labels":[],"user":null});
        let mut issue = real.clone();
        issue["pull_request"] = json!(null);
        let pr = json!({"number":2,"title":"PR as issue","html_url":"https://github.com/owner/repo/issues/2","labels":[],"user":null,"pull_request":{}});
        let failure = ResponseTemplate::new(422)
            .set_body_json(json!({"message":"boom\n\n## Injected [x](http://evil.example)"}));
        let empty = ResponseTemplate::new(200).set_body_json(json!([]));
        let issues = ResponseTemplate::new(200).set_body_json(json!([issue, pr]));
        let cases = [
            (404, [issues, empty.clone(), empty.clone()], &[][..]),
            (
                404,
                [failure.clone(), empty.clone(), empty],
                &[("Could not fetch issues", "ISSUES_FETCH_FAILED")],
            ),
            (
                422,
                [failure.clone(), failure.clone(), failure],
                &[
                    ("Could not fetch README", "README_FETCH_FAILED"),
                    ("Could not fetch issues", "ISSUES_FETCH_FAILED"),
                    ("Could not fetch pull requests", "PULLS_FETCH_FAILED"),
                    ("Could not fetch releases", "RELEASES_FETCH_FAILED"),
                ],
            ),
        ];
        for (status, lists, expected) in cases {
            let Some(output) = run_overview(ResponseTemplate::new(status), None, lists).await
            else {
                return;
            };
            let markdown = output.markdown().to_owned();
            let wire = serde_json::to_value(output.into_envelope()).unwrap();
            let (notes, reasons): (Vec<_>, Vec<_>) = expected.iter().copied().unzip();
            let healthy = notes.is_empty();
            assert_eq!(wire["degraded"], !healthy);
            assert_eq!(wire["notes"], json!(notes));
            assert_eq!(
                wire.get("degraded_reasons").cloned(),
                (!healthy).then(|| json!(reasons))
            );
            assert_eq!(
                wire["data"]["issues"],
                if healthy { json!([real]) } else { json!([]) }
            );
            assert_eq!(wire["data"]["pulls"], json!([]));
            assert_eq!(wire["data"]["releases"], json!([]));
            assert_eq!(wire["data"].get("readme"), Some(&serde_json::Value::Null));
            assert_eq!(markdown.contains("Real issue"), healthy);
            assert!(!markdown.contains("PR as issue") && !markdown.contains("Injected"));
            if healthy {
                assert!(!markdown.contains("> Note:"));
            } else {
                assert!(
                    markdown.ends_with(&format!("\n> Note: {}.\n", notes.join(". "))),
                    "{markdown}"
                );
            }
        }
    }

    #[tokio::test]
    async fn repo_overview_distinguishes_missing_empty_and_invalid_readme_bodies() {
        use serde_json::json;
        let body = |content| {
            ResponseTemplate::new(200).set_body_json(json!({"sha":"readme","content":content}))
        };
        for (entry, blob, expected) in [
            (
                body(None),
                Some(ResponseTemplate::new(422)),
                Some(("README could not be fetched", "README_BLOB_FETCH_FAILED")),
            ),
            (
                body(Some("%%%")),
                None,
                Some(("README could not be decoded", "README_DECODE_FAILED")),
            ),
            (body(Some("")), Some(body(Some(""))), None),
        ] {
            let lists = array::from_fn(|_| ResponseTemplate::new(200).set_body_json(json!([])));
            let Some(output) = run_overview(entry, blob, lists).await else {
                return;
            };
            assert!(!output.markdown().contains("## README"));
            let wire = serde_json::to_value(output.into_envelope()).unwrap();
            assert_eq!(wire["data"].get("readme"), Some(&serde_json::Value::Null));
            assert_eq!(wire["degraded"], expected.is_some());
            if let Some((note, reason)) = expected {
                assert_eq!(wire["notes"], json!([note]));
                assert_eq!(wire["degraded_reasons"], json!([reason]));
            } else {
                assert_eq!(wire["notes"], json!([]));
                assert!(wire.get("degraded_reasons").is_none());
            }
        }
    }
}
