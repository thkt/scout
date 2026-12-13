use std::time::Duration;

use tokio::time::{Instant, timeout_at};
use tracing::{info, warn};

use crate::envelope::{CommandOutput, Degradation, DegradedReason};
use crate::fetch::converter::evidence::{fetched_at, sha256};
use crate::github::format::Overview;
use crate::github::types::IssueInfo;
use crate::github::{self, EncodingHint, GitHubClient, GitRef, RepoPath, RepoRef};
use url::Url;

use super::params::{FILE_PATH, RepoReadParams, RepoTreeParams, RepositoryArg};
use super::{Scout, ScoutError, input, typo};

fn parse_option<T, U>(
    value: Option<T>,
    parse: impl FnOnce(T) -> Result<U, github::GitHubError>,
) -> Result<Option<U>, github::GitHubError> {
    value.map(parse).transpose()
}

impl Scout {
    pub(super) async fn repo_tree(
        &self,
        params: RepoTreeParams,
    ) -> Result<CommandOutput, ScoutError> {
        let evidence = params.repo.evidence;
        let [repository] = input::resolve([params.repo.into_input()]).await?;

        let repo = github::parse_repo(&repository)?;

        info!(repository = %repository, "repo_tree");

        let path = parse_option(params.path.as_deref(), RepoPath::parse)?;
        let ref_ = parse_option(params.ref_, GitRef::parse)?;
        let matcher = parse_option(params.pattern.as_deref(), github::parse_pattern)?;

        let github = self.github().await;

        let requested = ref_.as_ref().map_or("HEAD", GitRef::as_str).to_owned();
        let ref_ = if evidence {
            Some(github.resolve_commit(repo, &requested).await?)
        } else {
            ref_
        };
        let (ref_, mut tree) = github.get_tree(repo, ref_).await.map_err(|(_, e)| e)?;

        tree.retain_files(path, matcher.as_ref());

        let markdown = self.format.markdown(|| tree.markdown(repo, &ref_));
        info!(files = tree.tree.len(), "repo_tree complete");
        let data = self.format.json(|| {
            let (owner, name) = repo.parts();
            let mut data = serde_json::json!({
                "owner": owner,
                "repo": name,
                "ref": ref_,
                "entries": tree.tree,
                "truncated": tree.truncated,
            });

            if evidence {
                data["evidence"] = serde_json::json!({
                    "requested_ref":requested, "commit_sha":ref_, "fetched_at":fetched_at(),
                    "permalink": format!("https://github.com/{repo}/tree/{ref_}"),
                });
            }
            data
        });
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn repo_read(
        &self,
        params: RepoReadParams,
    ) -> Result<CommandOutput, ScoutError> {
        let deadline = Instant::now() + self.config.github_timeout;
        let expired = |_| self.github_timeout_error("repo-read");
        let evidence = params.repo.evidence;
        let inputs = input::resolve([params.repo.into_input(), (params.path, "path", FILE_PATH)]);
        let [repository, path] = timeout_at(deadline, inputs).await.map_err(expired)??;

        let repo = github::parse_repo(&repository)?;

        info!(repository = %repository, path = %path, "repo_read");

        let path = RepoPath::parse(&path)?;
        let ref_ = parse_option(params.ref_, GitRef::parse)?;
        let line_range = parse_option(params.lines.as_deref(), github::parse_line_range)?;
        let hint = parse_option(params.encoding.as_deref(), EncodingHint::parse)?;

        let requested = ref_.as_ref().map_or("HEAD", GitRef::as_str).to_owned();
        let fetch = async {
            let github = self.github().await;
            let ref_ = if evidence {
                Some(github.resolve_commit(repo, &requested).await?)
            } else {
                ref_
            };
            let encoded = match github.get_contents(repo, path, ref_.as_ref()).await {
                Ok(contents) => Some(github.file_body(repo, contents).await?),
                Err(github::GitHubError::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            Ok((github, encoded, ref_))
        };
        let (github, encoded, ref_) = timeout_at(deadline, fetch).await.map_err(expired)??;
        let Some(encoded) = encoded else {
            let missing = ScoutError::from(github::GitHubError::NotFound(path.as_str().to_owned()));
            let hint_deadline = deadline.min(Instant::now() + CANDIDATE_FETCH_TIMEOUT);
            let lookup = collect_path_candidates(&github, repo, ref_, path.as_str());
            let candidates = timeout_at(hint_deadline, lookup).await.unwrap_or_default();
            return Err(missing.with_candidates(candidates));
        };

        let (encoding, text) = github::decode_content(encoded, hint)?;
        let label = encoding.map(|e| e.name().to_ascii_lowercase());
        let range = line_range.unwrap_or(1..=usize::MAX);
        let (total, content) = github::apply_line_range(&text, range.clone());

        let markdown = self.format.markdown(|| {
            github::format::format_file_content(path.as_str(), total, &content, label.as_deref())
        });
        info!(path = %path.as_str(), lines = total, "repo_read complete");
        let data = self.format.json(|| {
            let mut data = serde_json::Value::from_iter([
                ("path", path.as_str().into()),
                ("total_lines", total.into()),
                ("content", serde_json::Value::String(content)),
                ("encoding", label.into()),
            ]);

            if evidence {
                let sha = ref_.as_ref().expect("resolved before reading").as_str();
                let mut permalink = Url::parse("https://github.com/").expect("valid GitHub origin");
                let (owner, name) = repo.parts();
                permalink
                    .path_segments_mut()
                    .expect("base URL")
                    .extend([owner, name, "blob", sha])
                    .extend(path.as_str().split('/'));
                let (start, end) = range.into_inner();
                let end = end.min(total);
                let lines = (start <= end).then(|| {
                    permalink.set_fragment(Some(&format!("L{start}-L{end}")));
                    [start, end]
                });
                data["evidence"] = serde_json::json!({
                    "requested_ref": requested, "commit_sha": sha, "fetched_at": fetched_at(),
                    "permalink": permalink.as_str(), "lines": lines,
                    "decoded_file_sha256": sha256(text.as_bytes()),
                });
            }
            data
        });
        Ok(CommandOutput::ok(markdown, data))
    }

    pub(super) async fn repo_overview(
        &self,
        params: RepositoryArg,
    ) -> Result<CommandOutput, ScoutError> {
        use DegradedReason::{IssuesFetchFailed, PullsFetchFailed, ReleasesFetchFailed};

        let evidence = params.evidence;
        let [repository] = input::resolve([params.into_input()]).await?;

        let repo = github::parse_repo(&repository)?;

        info!(repository = %repository, "repo_overview");

        let github = self.github().await;
        let repository = github.get_repo(repo).await?;
        let commit = if evidence {
            Some(
                github
                    .resolve_commit(repo, &repository.default_branch)
                    .await?,
            )
        } else {
            None
        };
        let recent =
            |section: &str| format!("{section}?state=open&sort=updated&direction=desc&per_page=5");
        let mut degradation = Degradation::default();
        let (readme, issues, pulls, releases) = tokio::join!(
            fetch_readme(&github, repo, commit.as_ref(), &mut degradation),
            github.repo_resource(repo, recent("issues")),
            github.repo_resource(repo, recent("pulls")),
            github.repo_resource(repo, "releases?per_page=3"),
        );
        let mut issues = degradation.overview_list(issues, "issues", IssuesFetchFailed);
        issues.retain(IssueInfo::is_issue);
        let overview = Overview {
            repository,
            readme,
            issues,
            pulls: degradation.overview_list(pulls, "pull requests", PullsFetchFailed),
            releases: degradation.overview_list(releases, "releases", ReleasesFetchFailed),
            degradation,
        };
        let markdown = self.format.markdown(|| overview.markdown());
        let mut data = self.format.data(&overview, "repository overview")?;
        if let Some(commit) = commit {
            data["evidence"] = serde_json::json!({
                "fetched_at":fetched_at(),
                "readme":overview.readme.as_ref().map(|text|serde_json::json!({
                    "requested_ref":overview.repository.default_branch, "commit_sha":commit.as_str(),
                    "decoded_file_sha256":sha256(text.as_bytes()),"total_lines": text.lines().count(),
                }))
            });
        }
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

pub(super) const CANDIDATE_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

const CANDIDATE_MAX_DISTANCE: usize = 3;
const CANDIDATE_TOP_N: usize = 3;
const MAX_CANDIDATE_TREE_ENTRIES: usize = 4_096;

async fn collect_path_candidates(
    github: &GitHubClient,
    repo: RepoRef<'_>,
    ref_: Option<GitRef>,
    target: &str,
) -> Vec<String> {
    let ref_ =
        ref_.unwrap_or_else(|| GitRef::parse("HEAD".to_owned()).expect("HEAD is a valid ref"));
    let tree = match github.get_tree(repo, Some(ref_)).await {
        Ok((_, tree)) => tree,
        Err((operation, e)) => {
            warn!(%e, "candidate fetch: {operation} failed");
            return Vec::new();
        }
    };
    if tree.truncated || tree.tree.len() > MAX_CANDIDATE_TREE_ENTRIES {
        return Vec::new();
    }
    let entries = tree
        .tree
        .iter()
        .filter(|e| matches!(e.entry_type, github::types::EntryType::Blob))
        .map(|e| e.path.as_str())
        .filter(|path| RepoPath::accepts(path));
    typo::closest_matches(target, entries, CANDIDATE_MAX_DISTANCE, CANDIDATE_TOP_N).await
}

async fn fetch_readme(
    github: &GitHubClient,
    repo: RepoRef<'_>,
    commit: Option<&GitRef>,
    degradation: &mut Degradation,
) -> Option<String> {
    use DegradedReason::{ReadmeBlobFetchFailed, ReadmeDecodeFailed, ReadmeFetchFailed};

    let entry = github
        .repo_resource(
            repo,
            commit.map_or_else(
                || "readme".to_owned(),
                |sha| format!("readme?ref={}", sha.as_str()),
            ),
        )
        .await
        .inspect_err(|e| {
            if !matches!(e, github::GitHubError::NotFound(_)) {
                warn!(%e, "failed to fetch README");
                degradation.push("Could not fetch README", ReadmeFetchFailed);
            }
        })
        .ok()?;
    let encoded = github
        .file_body(repo, entry)
        .await
        .inspect_err(|e| {
            warn!(%e, "failed to fetch README blob");
            degradation.push("README could not be fetched", ReadmeBlobFetchFailed);
        })
        .ok()?;
    let (_, text) = github::decode_content(encoded, None)
        .inspect_err(|e| {
            warn!(%e, "failed to decode README");
            degradation.push("README could not be decoded", ReadmeDecodeFailed);
        })
        .ok()?;
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use crate::test_support::{checked_requests, json_ok, mock_server_or_skip};
    use crate::tools::test_helpers::{
        assert_missing_path, expect_repo_get, mount_overview, scout_with_github,
    };
    use serde_json::json;
    use std::array;
    use wiremock::{MockServer, ResponseTemplate};

    #[tokio::test]
    async fn repo_read_not_found_preserves_contract_with_bounded_candidates() {
        let server = mock_server_or_skip!("repo_read_bounded_candidates");
        let blob = |p: &str| serde_json::json!({"path": p, "type": "blob"});
        let small = vec![
            serde_json::json!({"path": "REDME.md", "type": "tree"}),
            blob("REDME.md\n"),
            blob("REDXX.md"),
            blob("README.md"),
            blob("REDAME.md"),
            blob("REDME.mx"),
            blob("totally-different.txt"),
        ];
        let long_path = "a".repeat(400);
        let long = vec![blob(&long_path); 100];
        let mut full = vec![blob("README.md")];
        full.extend(
            (1..4_096)
                .map(|i| serde_json::json!({"path": format!("directory-{i}"), "type": "tree"})),
        );
        let mut large = full.clone();
        large.push(serde_json::json!({"path": "last-directory", "type": "tree"}));

        let scout = scout_with_github(&server.uri());
        let tree_response =
            |tree, truncated| json_ok(json!({ "tree": tree, "truncated": truncated }));
        for (ref_, target, response, candidates) in [
            (
                "small",
                "REDME.md",
                tree_response(small.clone(), false),
                &["README.md", "REDAME.md", "REDME.mx"][..],
            ),
            ("long", long_path.as_str(), tree_response(long, false), &[]),
            (
                "full",
                "REDME.md",
                tree_response(full, false),
                &["README.md"],
            ),
            ("large", "REDME.md", tree_response(large, false), &[]),
            ("truncated", "REDME.md", tree_response(small, true), &[]),
        ] {
            expect_repo_get(
                &server,
                &format!("contents/{target}?ref={ref_}"),
                ResponseTemplate::new(404),
            )
            .await;
            expect_repo_get(&server, &format!("git/trees/{ref_}?recursive=1"), response).await;
            let err = scout
                .run_cli(["repo-read", "owner/repo", target, "--ref", ref_])
                .await
                .unwrap_err();
            assert_missing_path(&err, target, candidates);
        }
    }

    #[tokio::test]
    async fn repo_read_without_ref_reads_candidates_from_the_head_tree_in_one_request() {
        let server = mock_server_or_skip!("repo_read_head_candidates");
        expect_repo_get(&server, "contents/REDME.md", ResponseTemplate::new(404)).await;
        expect_repo_get(
            &server,
            "git/trees/HEAD?recursive=1",
            json_ok(json!({"tree": [{"path": "README.md", "type": "blob"}], "truncated": false})),
        )
        .await;
        let err = scout_with_github(&server.uri())
            .run_cli(["repo-read", "owner/repo", "REDME.md"])
            .await
            .unwrap_err();
        assert_missing_path(&err, "REDME.md", &["README.md"]);
        checked_requests(&server, 2).await;
    }

    async fn run_overview(
        server: &MockServer,
        readme: ResponseTemplate,
        blob: Option<ResponseTemplate>,
        lists: [ResponseTemplate; 3],
        text: Option<&str>,
        failures: impl IntoIterator<Item = (&'static str, &'static str)>,
    ) -> (String, serde_json::Value) {
        server.reset().await;
        let expected_requests = 5 + usize::from(blob.is_some());
        mount_overview(server, readme, blob, lists).await;
        let output = scout_with_github(&server.uri())
            .run_cli(["repo-overview", "owner/repo"])
            .await
            .unwrap();
        checked_requests(server, expected_requests).await;
        let mut wire = serde_json::to_value(&output).unwrap();
        let markdown = output.render(false);
        let (notes, reasons): (Vec<_>, Vec<_>) = failures.into_iter().unzip();
        let degraded = !notes.is_empty();
        assert_eq!(wire["degraded"], degraded);
        assert_eq!(wire["notes"], json!(notes));
        assert_eq!(
            wire.get("degraded_reasons"),
            degraded.then(|| json!(reasons)).as_ref()
        );
        assert_eq!(wire["data"].get("readme"), Some(&json!(text)));
        assert_eq!(markdown.contains("## README"), text.is_some());
        let readme = text.map_or_default(|text| format!("## README\n\n{text}\n\n"));
        let before = markdown.strip_suffix(&readme).unwrap();
        assert_eq!(before.contains("> Note:"), degraded, "{before}");
        if degraded {
            let note = format!("\n> Note: {}.\n", notes.join(". "));
            assert!(before.ends_with(&note), "{before}");
        }
        (markdown, wire["data"].take())
    }

    #[tokio::test]
    async fn repo_overview_sections_match_in_markdown_and_json() {
        let server = mock_server_or_skip!("tools::repo::overview");
        let real = json!({"number":1,"title":"Real issue","html_url":"https://github.com/owner/repo/issues/1","labels":[],"user":null});
        let mut issue = real.clone();
        issue["pull_request"] = json!(null);
        let pr = |number| {
            json!({
                "number": number,
                "title": "PR as issue",
                "html_url": format!("https://github.com/owner/repo/issues/{number}"),
                "labels": [], "user": null, "pull_request": {}
            })
        };
        let failure = ResponseTemplate::new(422)
            .set_body_json(json!({"message":"boom\n\n## Injected [x](http://evil.example)"}));
        let empty = json_ok(json!([]));
        let only_pulls = json_ok((1..=5).map(pr).collect::<Vec<_>>());
        let issues = json_ok(json!([issue, pr(2)]));
        let sections = [
            ("Could not fetch README", "README_FETCH_FAILED"),
            ("Could not fetch issues", "ISSUES_FETCH_FAILED"),
            ("Could not fetch pull requests", "PULLS_FETCH_FAILED"),
            ("Could not fetch releases", "RELEASES_FETCH_FAILED"),
        ];
        let present = json_ok(json!({"sha":"readme", "content":"UkVBRE1FIGJvZHk="}));
        for (entry, text, readme_failed) in [
            (ResponseTemplate::new(404), None, false),
            (ResponseTemplate::new(422), None, true),
            (present, Some("README body"), false),
        ] {
            for mask in 0..8 {
                let failed = [readme_failed, mask & 1 != 0, mask & 2 != 0, mask & 4 != 0];
                let lists = [&issues, &empty, &empty];
                let lists = array::from_fn(|i| {
                    if failed[i + 1] {
                        failure.clone()
                    } else {
                        lists[i].clone()
                    }
                });
                let expected = sections
                    .into_iter()
                    .zip(failed)
                    .filter_map(|(section, failed)| failed.then_some(section));
                let (markdown, data) =
                    run_overview(&server, entry.clone(), None, lists, text, expected).await;
                assert_eq!(
                    data["issues"],
                    if failed[1] { json!([]) } else { json!([real]) }
                );
                assert_eq!(data["pulls"], json!([]));
                assert_eq!(data["releases"], json!([]));
                assert_eq!(markdown.contains("Real issue"), !failed[1]);
                assert!(!markdown.contains("PR as issue") && !markdown.contains("Injected"));
            }
        }
        let lists = [only_pulls, empty.clone(), empty];
        let missing = ResponseTemplate::new(404);
        let (markdown, data) = run_overview(&server, missing, None, lists, None, []).await;
        assert_eq!(data["issues"], json!([]));
        assert!(!markdown.contains("## Recent Issues"));
    }

    #[tokio::test]
    async fn repo_overview_distinguishes_missing_empty_and_invalid_readme_bodies() {
        let server = mock_server_or_skip!("tools::repo::overview");
        let body = |content| json_ok(json!({"sha":"readme","content":content}));
        let decode_failure = Some(("README could not be decoded", "README_DECODE_FAILED"));
        let incomplete_utf16le_unit = "//7/";
        let utf8_bom_only = "77u/";
        let line_wrap_around_empty_body = "\n";
        for (content, blob, text, expected) in [
            (
                None,
                Some(ResponseTemplate::new(422)),
                None,
                Some(("README could not be fetched", "README_BLOB_FETCH_FAILED")),
            ),
            (Some("%%%"), None, None, decode_failure),
            (Some(incomplete_utf16le_unit), None, None, decode_failure),
            (Some(""), Some(body(Some(""))), None, None),
            (Some(utf8_bom_only), None, None, None),
            (Some(line_wrap_around_empty_body), None, None, None),
            (Some("IA=="), None, Some(" "), None),
        ] {
            let lists = array::from_fn(|_| json_ok(json!([])));
            run_overview(&server, body(content), blob, lists, text, expected).await;
        }
    }
}
